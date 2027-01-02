//! Nonblocking UI adapter for the isolated Linux video helper.
use crate::{linux_video_helper::{Backend, SessionState}, linux_video_protocol::{Request, Response, VideoError}, video_backend::{Frame, Playback}};
use std::{cell::Cell, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, SyncSender, TrySendError}}, time::Duration};

#[derive(Default, Clone, Copy)]
struct State { ready: bool, duration: f64, position: f64, playing: bool, ended: bool, sound: Option<bool>, error: Option<VideoError> }
enum Command { Play, Pause, Seek(f64), Loop(bool), Mute(bool), Volume(u8) }

/// The pictures of a short clip, ten a second, for a GIF that is a video (`matrix_engine::clip`): the helper plays it
/// once through. Blocking.
// shortcut: takes as long as the clip (at most 10 s); a «pictures at these times» request in the helper if that is felt.
pub fn clip_pictures(bytes: &[u8]) -> Vec<Frame> {
    let player = LinuxPlayback::open_pictures(Backend::shared(), bytes.into());
    player.set_looping(false);
    player.play();
    let (started, mut taken, mut out) = (std::time::Instant::now(), None::<std::time::Instant>, Vec::new());
    while !player.failed() && !player.ended() && out.len() < 100 && started.elapsed() < Duration::from_secs(15) {
        if !player.playing() { player.play(); }
        if let Some(frame) = player.frame() && taken.is_none_or(|t| t.elapsed() >= Duration::from_millis(95)) {
            taken = Some(std::time::Instant::now());
            out.push(frame);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    out
}

pub struct LinuxPlayback {
    commands: SyncSender<Command>,
    frames: Arc<Mutex<Receiver<Frame>>>,
    state: Arc<Mutex<State>>,
    last_state: Cell<State>,
    stop: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
}

impl LinuxPlayback {
    pub fn open(backend: Backend, bytes: Arc<[u8]>) -> Self {
        Self::open_with(backend, bytes, true, |work| std::thread::Builder::new().spawn(work))
    }
    /// For a player that stays muted: the helper neither decodes the sound nor reaches the sound server.
    pub fn open_pictures(backend: Backend, bytes: Arc<[u8]>) -> Self {
        Self::open_with(backend, bytes, false, |work| std::thread::Builder::new().spawn(work))
    }
    fn open_with(backend: Backend, bytes: Arc<[u8]>, sound: bool, spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>>) -> Self {
        let (commands, rx) = mpsc::sync_channel(32);
        let (tx, frames) = mpsc::sync_channel(1);
        let frames = Arc::new(Mutex::new(frames));
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let (worker_frames, worker_state, worker_stop, worker_stopped) = (frames.clone(), state.clone(), stop.clone(), stopped.clone());
        if spawn(Box::new(move || {
            let run = || -> Result<(), VideoError> {
                let mut session = backend.start()?;
                session.send(if sound { Request::Open(&bytes) } else { Request::OpenPictures(&bytes) })?;
                drop(bytes);
                session.start_playback_reader()?;
                let mut looping = false;
                let mut muted = true;
                let mut volume = 100;
                loop {
                    if worker_stop.load(Ordering::Acquire) { break; }
                    while let Ok(command) = rx.try_recv() {
                        match command {
                            Command::Loop(on) => {
                                looping = on;
                                if matches!(session.state(), SessionState::Paused | SessionState::Playing | SessionState::Ended) { session.send(Request::Loop(on))?; }
                            }
                            Command::Mute(on) => {
                                muted = on;
                                if matches!(session.state(), SessionState::Paused | SessionState::Playing | SessionState::Ended) { session.send(Request::Mute(on))?; }
                            }
                            Command::Volume(percent) => {
                                volume = percent;
                                if matches!(session.state(), SessionState::Paused | SessionState::Playing | SessionState::Ended) { session.send(Request::Volume(percent))?; }
                            }
                            Command::Play if matches!(session.state(), SessionState::Paused | SessionState::Ended) => {
                                session.send(Request::Play)?;
                                let mut s = worker_state.lock().map_err(|_| VideoError::BackendFault)?; s.playing = true; s.ended = false;
                            }
                            Command::Pause if session.state() == SessionState::Playing => {
                                session.send(Request::Pause)?;
                                worker_state.lock().map_err(|_| VideoError::BackendFault)?.playing = false;
                            }
                            Command::Seek(seconds) if matches!(session.state(), SessionState::Paused | SessionState::Playing | SessionState::Ended) => {
                                let duration = worker_state.lock().map_err(|_| VideoError::BackendFault)?.duration;
                                if !seconds.is_finite() || seconds < 0. || seconds >= (u64::MAX / 1_000_000) as f64 / 1000. { return Err(VideoError::InvalidMedia); }
                                if duration == 0. { continue; }
                                let ms = (seconds * 1000.).round() as u64;
                                if ms > (duration * 1000.).round() as u64 { return Err(VideoError::InvalidMedia); }
                                session.send(Request::Seek(ms))?;
                                worker_state.lock().map_err(|_| VideoError::BackendFault)?.ended = false;
                            }
                            _ => {}
                        }
                    }
                    if session.state() == SessionState::Ended {
                        std::thread::park_timeout(Duration::from_millis(20));
                        continue;
                    }
                    match session.receive_for(Duration::from_millis(20))? {
                        Some(Response::Ready(ms)) => {
                            session.send(Request::Loop(looping))?;
                            session.send(Request::Volume(volume))?;
                            session.send(Request::Mute(muted))?;
                            let mut s = worker_state.lock().map_err(|_| VideoError::BackendFault)?; s.ready = true; s.duration = ms as f64 / 1000.;
                        }
                        Some(Response::Frame { pts_ms, width, height, rgba }) => {
                            worker_state.lock().map_err(|_| VideoError::BackendFault)?.position = pts_ms as f64 / 1000.;
                            let frame = Frame { width: width as usize, height: height as usize, rgba };
                            if let Err(TrySendError::Full(frame)) = tx.try_send(frame) {
                                if let Ok(receiver) = worker_frames.try_lock() { let _ = receiver.try_recv(); }
                                let _ = tx.try_send(frame);
                            }
                        }
                        Some(Response::Ended) => { let mut s = worker_state.lock().map_err(|_| VideoError::BackendFault)?; s.playing = false; s.ended = true; }
                        Some(Response::Sound(on)) => worker_state.lock().map_err(|_| VideoError::BackendFault)?.sound = Some(on),
                        Some(_) => return Err(VideoError::BackendFault),
                        None => {}
                    }
                }
                Ok(())
            };
            if let Err(error) = run() {
                // For the error log: the kind of failure only, never which video.
                tracing::warn!("video player: {error:?}");
                worker_state.lock().unwrap_or_else(|e| e.into_inner()).error = Some(error);
            }
            worker_stopped.store(true, Ordering::Release);
        })).is_err() {
            state.lock().unwrap_or_else(|e| e.into_inner()).error = Some(VideoError::BackendFault);
            stopped.store(true, Ordering::Release);
        }
        Self { commands, frames, state, last_state: Cell::new(State::default()), stop, stopped }
    }
    pub fn stop(&self) { self.stop.store(true, Ordering::Release); }
    pub fn stopped(&self) -> bool { self.stopped.load(Ordering::Acquire) }
    pub fn error(&self) -> Option<VideoError> { self.snapshot().error }
    fn snapshot(&self) -> State {
        if let Ok(state) = self.state.try_lock() { self.last_state.set(*state); }
        self.last_state.get()
    }
    fn command(&self, command: Command) {
        if matches!(self.commands.try_send(command), Err(TrySendError::Full(_))) {
            if let Ok(mut state) = self.state.try_lock() { state.error = Some(VideoError::BackendFault); }
            self.stop();
        }
    }
}
#[cfg(test)]
mod thread_failure_tests {
    use super::*;

    #[test]
    fn playback_thread_failure_is_reported_without_retry() {
        let mut attempts = 0;
        let player = LinuxPlayback::open_with(Backend::Unavailable, Arc::from(&b"video"[..]), true, |_| {
            attempts += 1;
            Err(std::io::Error::other("injected"))
        });
        assert_eq!(attempts, 1);
        assert!(player.stopped());
        assert_eq!(player.error(), Some(VideoError::BackendFault));
        player.play();
        assert!(player.stopped());
        assert_eq!(player.error(), Some(VideoError::BackendFault));
    }
}

impl Drop for LinuxPlayback { fn drop(&mut self) { self.stop(); } }
impl Playback for LinuxPlayback {
    fn play(&self) { self.command(Command::Play); }
    fn pause(&self) { self.command(Command::Pause); }
    fn mute(&self, muted: bool) { self.command(Command::Mute(muted)); }
    fn volume(&self, percent: u8) { self.command(Command::Volume(percent)); }
    fn has_sound(&self) -> bool { self.snapshot().sound == Some(true) }
    fn silent(&self) -> bool { self.snapshot().sound == Some(false) }
    fn set_looping(&self, on: bool) { self.command(Command::Loop(on)); }
    fn seek(&self, seconds: f64) { self.command(Command::Seek(seconds)); }
    fn position(&self) -> f64 { self.snapshot().position }
    fn duration(&self) -> f64 { self.snapshot().duration }
    fn ready(&self) -> bool { self.snapshot().ready }
    fn poll_while_paused(&self) -> bool { true }
    fn playing(&self) -> bool { self.snapshot().playing }
    fn failed(&self) -> bool { self.error().is_some() }
    fn ended(&self) -> bool { self.snapshot().ended }
    fn frame(&self) -> Option<Frame> { self.frames.try_lock().ok()?.try_recv().ok() }
}
