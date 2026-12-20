//! Nonblocking UI adapter for the isolated Linux video helper.
use crate::{linux_video_helper::{Backend, SessionState}, linux_video_protocol::{Request, Response, VideoError}, video_backend::{Frame, Playback}};
use std::{cell::Cell, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, SyncSender, TrySendError}}, time::Duration};

#[derive(Default, Clone, Copy)]
struct State { ready: bool, duration: f64, position: f64, playing: bool, ended: bool, error: Option<VideoError> }
enum Command { Play, Pause, Seek(u64), Loop(bool) }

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
        let (commands, rx) = mpsc::sync_channel(32);
        let (tx, frames) = mpsc::sync_channel(1);
        let frames = Arc::new(Mutex::new(frames));
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let (worker_frames, worker_state, worker_stop, worker_stopped) = (frames.clone(), state.clone(), stop.clone(), stopped.clone());
        std::thread::spawn(move || {
            let run = || -> Result<(), VideoError> {
                let mut session = backend.start()?;
                session.send(Request::Open(&bytes))?;
                drop(bytes);
                session.start_playback_reader()?;
                let mut looping = false;
                loop {
                    if worker_stop.load(Ordering::Acquire) { break; }
                    while let Ok(command) = rx.try_recv() {
                        match command {
                            Command::Loop(on) => {
                                looping = on;
                                if matches!(session.state(), SessionState::Paused | SessionState::Playing | SessionState::Ended) { session.send(Request::Loop(on))?; }
                            }
                            Command::Play if matches!(session.state(), SessionState::Paused | SessionState::Ended) => {
                                session.send(Request::Play)?;
                                let mut s = worker_state.lock().unwrap(); s.playing = true; s.ended = false;
                            }
                            Command::Pause if session.state() == SessionState::Playing => {
                                session.send(Request::Pause)?;
                                worker_state.lock().unwrap().playing = false;
                            }
                            Command::Seek(ms) if matches!(session.state(), SessionState::Paused | SessionState::Playing) && worker_state.lock().unwrap().duration > 0. => {
                                session.send(Request::Seek(ms))?;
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
                            let mut s = worker_state.lock().unwrap(); s.ready = true; s.duration = ms as f64 / 1000.;
                        }
                        Some(Response::Frame { pts_ms, width, height, rgba }) => {
                            worker_state.lock().unwrap().position = pts_ms as f64 / 1000.;
                            let frame = Frame { width: width as usize, height: height as usize, rgba };
                            if let Err(TrySendError::Full(frame)) = tx.try_send(frame) {
                                if let Ok(receiver) = worker_frames.try_lock() { let _ = receiver.try_recv(); }
                                let _ = tx.try_send(frame);
                            }
                        }
                        Some(Response::Ended) => { let mut s = worker_state.lock().unwrap(); s.playing = false; s.ended = true; }
                        Some(_) => return Err(VideoError::BackendFault),
                        None => {}
                    }
                }
                Ok(())
            };
            if let Err(error) = run() { worker_state.lock().unwrap().error = Some(error); }
            worker_stopped.store(true, Ordering::Release);
        });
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
impl Drop for LinuxPlayback { fn drop(&mut self) { self.stop(); } }
impl Playback for LinuxPlayback {
    fn play(&self) { self.command(Command::Play); }
    fn pause(&self) { self.command(Command::Pause); }
    fn mute(&self, _: bool) {}
    fn set_looping(&self, on: bool) { self.command(Command::Loop(on)); }
    fn seek(&self, seconds: f64) { if seconds.is_finite() && seconds >= 0. { self.command(Command::Seek((seconds * 1000.) as u64)); } }
    fn position(&self) -> f64 { self.snapshot().position }
    fn duration(&self) -> f64 { self.snapshot().duration }
    fn ready(&self) -> bool { self.snapshot().ready }
    fn poll_while_paused(&self) -> bool { true }
    fn playing(&self) -> bool { self.snapshot().playing }
    fn failed(&self) -> bool { self.error().is_some() }
    fn ended(&self) -> bool { self.snapshot().ended }
    fn frame(&self) -> Option<Frame> { self.frames.try_lock().ok()?.try_recv().ok() }
}
