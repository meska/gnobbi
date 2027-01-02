//! The video player of the chat wired to egui: the logic (`video_player`) and the backend (`video_backend`) run once per frame on the
//! videos the bubbles drew, and every picture the backend hands over becomes a texture. The bytes of a video live in memory only,
//! for as long as it is on screen or in the viewer; the engine's auto cache holds the rest.
use eframe::egui;
use matrix_desktop::video_backend::{Backend, Open};
#[cfg(not(target_os = "linux"))]
use matrix_desktop::video_backend::apple_open;
use matrix_desktop::video_player::{Action, FullscreenView, Players, Surface, Tap, Visible, audio_session};
use std::{cell::RefCell, collections::{BTreeMap, HashMap}, rc::Rc, sync::Arc};

/// The decrypted videos the players may open, by event id.
pub type Bytes = Rc<RefCell<HashMap<String, Arc<[u8]>>>>;

#[cfg(test)]
thread_local! { static SESSIONS: RefCell<Vec<matrix_desktop::video_player::AudioSession>> = const { RefCell::new(Vec::new()) }; }

/// The audio session follows the sound of the viewer's video (iOS).
fn apply_audio_session(muted: bool) {
    let session = audio_session(muted);
    #[cfg(target_os = "ios")]
    matrix_desktop::audio_session::set_video(session);
    #[cfg(test)]
    SESSIONS.with_borrow_mut(|s| s.push(session));
    #[cfg(not(any(target_os = "ios", test)))]
    let _ = session;
}

/// Seconds the list stays still before the videos go on.
const SETTLE: f64 = 0.2;

/// The line of a player that plays the sound of a video it cannot show.
pub const BLIND: &str = "Video not supported";

pub struct VideoUi {
    logic: Players,
    backend: Backend,
    bytes: Bytes,
    textures: BTreeMap<(Surface, String), egui::TextureHandle>,
    keep: Option<String>,
    /// egui time of the last move of the list.
    scrolled_at: Option<f64>,
    /// The system can play from memory here (Apple); elsewhere nothing is asked for and the bubbles keep their thumbnail.
    supported: bool,
    /// Linux preference «System player»: no in-app player and no probe, a Play goes straight to the system's.
    system: bool,
    #[cfg(target_os = "linux")]
    probe: Option<LinuxProbe>,
}

#[cfg(target_os = "linux")]
struct LinuxProbe {
    result: Arc<std::sync::Mutex<Option<Result<matrix_desktop::linux_video_helper::Backend, matrix_desktop::linux_video_protocol::VideoError>>>>,
    started: bool,
    settled: bool,
}

impl VideoUi {
    pub fn with(supported: bool, open: impl FnOnce(Bytes) -> Open) -> Self {
        let bytes = Bytes::default();
        Self { keep: None, scrolled_at: None, logic: Players::new(), backend: Backend::new(open(bytes.clone())), bytes, textures: BTreeMap::new(), supported, system: false, #[cfg(target_os = "linux")] probe: None }
    }

    pub fn system() -> Self {
        if matrix_desktop::hooks::var_os("GNOBBI_EGUI_FAKE_VIDEO").is_some() {
            return Self::with(true, |_| Box::new(|_, _| Some(Box::new(qa::Pattern::new()) as Box<dyn matrix_desktop::video_backend::Playback>)));
        }
        #[cfg(target_os = "linux")]
        {
            let result = Arc::new(std::sync::Mutex::new(None::<Result<matrix_desktop::linux_video_helper::Backend, matrix_desktop::linux_video_protocol::VideoError>>));
            let shared = result.clone();
            let mut ui = Self::with(false, move |bytes| Box::new(move |surface, key| {
                let backend = shared.try_lock().ok()?.as_ref()?.as_ref().ok()?.clone();
                let data = bytes.borrow().get(key).cloned()?;
                use matrix_desktop::linux_video_playback::LinuxPlayback;
                // A bubble is always muted: only the viewer asks for the sound.
                Some(Box::new(if surface == Surface::Fullscreen { LinuxPlayback::open(backend, data) } else { LinuxPlayback::open_pictures(backend, data) }))
            }));
            ui.logic.remember_errors(true);
            ui.probe = Some(LinuxProbe { result, started: false, settled: false });
            return ui;
        }
        #[cfg(not(target_os = "linux"))]
        Self::with(cfg!(any(target_os = "ios", target_os = "macos", windows)), |bytes| apple_open(move |key| bytes.borrow().get(key).cloned()))
    }

    pub fn set_system(&mut self, on: bool) {
        self.system = on && cfg!(target_os = "linux");
    }

    /// A Play on a bubble goes to the system's player without the viewer: only because the preference says so.
    /// (Linux only: `set_system` is off elsewhere.)
    pub fn external(&self) -> bool {
        self.system
    }

    /// Linux: the app's player should be there and is not, so the viewer says so. (Elsewhere without one, Play goes to the system.)
    pub fn missing(&self) -> bool {
        cfg!(target_os = "linux") && !self.system && !self.probe_pending() && !self.supported
    }

    pub fn request_probe(&mut self) {
        #[cfg(target_os = "linux")]
        if !self.system {
            self.request_probe_with(|work| std::thread::Builder::new().spawn(work));
        }
    }

    #[cfg(target_os = "linux")]
    fn request_probe_with(&mut self, spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<std::thread::JoinHandle<()>>) {
        if let Some(probe) = &mut self.probe && !probe.started {
            probe.started = true;
            let result = probe.result.clone();
            if spawn(Box::new(move || {
                let backend = matrix_desktop::linux_video_helper::Backend::shared();
                *result.lock().unwrap_or_else(|e| e.into_inner()) = Some(Ok(backend));
            })).is_err() {
                *probe.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err(matrix_desktop::linux_video_protocol::VideoError::BackendFault));
                probe.settled = true;
            }
        }
    }

    /// Test hook: the probe has run and found no helper.
    #[cfg(all(test, target_os = "linux"))]
    pub fn settle_probe_unavailable(&mut self) {
        let result = Arc::new(std::sync::Mutex::new(Some(Ok(matrix_desktop::linux_video_helper::Backend::Unavailable))));
        self.probe = Some(LinuxProbe { result, started: true, settled: false });
    }

    pub fn probe_pending(&self) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(probe) = &self.probe {
            return probe.started && !probe.settled;
        }
        false
    }

    pub fn poll_probe(&mut self, ctx: &egui::Context) {
        #[cfg(target_os = "linux")]
        if let Some(probe) = &mut self.probe && probe.started && !probe.settled {
            match probe.result.try_lock() {
                Ok(result) => match result.as_ref() {
                    Some(Ok(backend)) => { self.supported = backend.available(); probe.settled = true; },
                    Some(Err(_)) => { self.supported = false; probe.settled = true; },
                    None => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                },
                Err(std::sync::TryLockError::WouldBlock) => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                Err(std::sync::TryLockError::Poisoned(_)) => probe.settled = true,
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = ctx;
    }

    pub fn supported(&self) -> bool {
        self.supported && !self.system
    }

    pub fn has(&self, key: &str) -> bool {
        self.bytes.borrow().contains_key(key)
    }

    /// Bytes held although nothing shows them: the video read ahead by autoplay.
    pub fn keep(&mut self, key: Option<&str>) {
        self.keep = key.map(str::to_owned);
    }

    pub fn put(&mut self, key: &str, bytes: Arc<[u8]>) {
        self.bytes.borrow_mut().insert(key.to_owned(), bytes);
    }

    /// The list the bubbles are in moved.
    pub fn scrolled(&mut self, ctx: &egui::Context) {
        self.scrolled_at = Some(ctx.input(|i| i.time));
    }

    #[cfg(test)]
    pub fn held(&self) -> bool {
        self.scrolled_at.is_some()
    }

    /// One frame: `seen` are the downloaded video bubbles drawn on screen (nothing while the app is suspended).
    /// Once, when the viewer's video turns out to play without its sound or without its pictures: the line that says so (an `i18n` key).
    pub fn frame(&mut self, ctx: &egui::Context, seen: &[String]) -> Option<&'static str> {
        // The preference switched on: nothing is on screen for the in-app player, so what plays is released.
        let seen = if self.system { &[] } else { seen };
        if !self.supported && !self.system {
            return None;
        }
        self.logic.set_reduce_motion(crate::mobile::reduce_motion());
        let settling = self.scrolled_at.map(|at| SETTLE - (ctx.input(|i| i.time) - at)).filter(|left| *left > 0.);
        self.logic.set_scrolling(settling.is_some());
        // Nothing else repaints a still list: ask for the frame that starts the videos again.
        if let Some(left) = settling { ctx.request_repaint_after(std::time::Duration::from_secs_f64(left)); }
        self.backend.inline_side = (crate::timeline::PIC_COLUMN * ctx.pixels_per_point()).ceil() as u32;
        let visible: Vec<Visible> = seen.iter().map(|key| Visible { key: key.clone(), downloaded: self.has(key) }).collect();
        let cmds = self.logic.sync(&visible);
        self.backend.run(&mut self.logic, cmds);
        let polled = self.backend.poll(&mut self.logic);
        for (surface, key, frame) in polled.frames {
            let image = egui::ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
            match self.textures.get_mut(&(surface, key.clone())) {
                Some(texture) => texture.set(image, Default::default()),
                None => {
                    let texture = ctx.load_texture(format!("video-{key}"), image, Default::default());
                    self.textures.insert((surface, key), texture);
                }
            }
        }
        if let Some(after) = polled.repaint_after {
            ctx.request_repaint_after(after);
        }
        // Memory and textures follow what is shown.
        let full = self.logic.fullscreen_key().map(str::to_owned);
        self.bytes.borrow_mut().retain(|key, _| seen.contains(key) || full.as_deref() == Some(key) || self.keep.as_deref() == Some(key));
        self.textures.retain(|(surface, key), _| match surface {
            Surface::Inline => seen.contains(key),
            Surface::Fullscreen => full.as_deref() == Some(key),
        });
        if polled.blind { Some(BLIND) } else { polled.silent.then_some("Sound not supported") }
    }

    /// The picture of a bubble's video once it plays; until then the thumbnail stays.
    pub fn inline(&self, key: &str) -> Option<&egui::TextureHandle> {
        self.textures.get(&(Surface::Inline, key.to_owned())).filter(|_| !self.logic.thumbnail_visible(key))
    }

    /// Every playing bubble's picture, by event.
    pub fn inline_frames(&self) -> HashMap<matrix_domain::EventId, egui::TextureHandle> {
        self.textures.iter()
            .filter(|((surface, key), _)| *surface == Surface::Inline && !self.logic.thumbnail_visible(key))
            .map(|((_, key), texture)| (matrix_domain::EventId::new(key), texture.clone()))
            .collect()
    }

    /// What a tap on a video bubble or on its fullscreen icon does: it opens the viewer, never the share sheet.
    pub fn tap(&self, tap: Tap, key: &str) -> Option<Action> {
        self.logic.tap(tap, key)
    }

    /// `muted`: the sound autoplay carries on with, or the user's remembered choice; `None` starts muted.
    pub fn open_fullscreen(&mut self, key: &str, muted: Option<bool>) {
        self.logic.set_start_muted(muted.unwrap_or(true));
        let cmds = self.logic.open_fullscreen(key);
        // Before the player starts: a muted video must not stop the music of another app.
        if let Some(view) = self.logic.fullscreen_view() { apply_audio_session(view.muted); }
        self.backend.run(&mut self.logic, cmds);
    }

    pub fn close_fullscreen(&mut self) {
        let cmds = self.logic.close_fullscreen();
        // The bubbles go back to playing muted: they mix with other apps again.
        if !cmds.is_empty() { apply_audio_session(true); }
        self.backend.run(&mut self.logic, cmds);
    }

    pub fn fullscreen(&self) -> Option<(&str, FullscreenView)> {
        Some((self.logic.fullscreen_key()?, self.logic.fullscreen_view()?))
    }

    /// The viewer's video `key` has played to its end: `Some(muted)`.
    pub fn ended(&self, key: &str) -> Option<bool> {
        self.logic.fullscreen_ended().filter(|_| self.logic.fullscreen_key() == Some(key))
    }

    /// Whether the viewer's video has sound to mute.
    pub fn has_sound(&self) -> bool {
        self.logic.fullscreen_key().is_none_or(|key| self.backend.has_sound(key))
    }

    pub fn fullscreen_texture(&self) -> Option<&egui::TextureHandle> {
        self.textures.get(&(Surface::Fullscreen, self.logic.fullscreen_key()?.to_owned()))
    }

    /// The AVPlayer of the open fullscreen video, for the native controller.
    #[cfg(target_os = "ios")]
    pub fn native_player(&self) -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
        self.backend.native_player(self.logic.fullscreen_key()?)
    }

    /// Where the player is now (the view's position is the last poll's).
    #[cfg(target_os = "ios")]
    pub fn live_position(&self) -> Option<f64> {
        self.backend.position(self.logic.fullscreen_key()?)
    }

    /// Pauses the player and the view with it, even if the native controller started it behind the view's back.
    #[cfg(target_os = "ios")]
    pub fn pause_fullscreen(&mut self) {
        if self.fullscreen().is_some_and(|(_, view)| view.state == matrix_desktop::video_player::PlayerState::Playing) { self.toggle_play(); }
        if let Some(key) = self.logic.fullscreen_key() { self.backend.pause_live(key); }
    }

    pub fn toggle_play(&mut self) {
        let cmds = self.logic.fullscreen_toggle_play();
        self.backend.run(&mut self.logic, cmds);
    }

    pub fn toggle_mute(&mut self) {
        let cmds = self.logic.fullscreen_toggle_mute();
        if let Some(view) = self.logic.fullscreen_view() { apply_audio_session(view.muted); }
        self.backend.run(&mut self.logic, cmds);
    }

    pub fn set_start_volume(&mut self, percent: u8) {
        self.logic.set_start_volume(percent);
    }

    pub fn set_volume(&mut self, percent: u8) {
        let cmds = self.logic.fullscreen_set_volume(percent);
        if let Some(view) = self.logic.fullscreen_view() { apply_audio_session(view.muted); }
        self.backend.run(&mut self.logic, cmds);
    }

    /// The system controller shows the same player and has its own sound button: the view and the session follow it.
    #[cfg(any(target_os = "ios", test))]
    pub fn sync_muted(&mut self) {
        let Some((muted, was)) = self.fullscreen().and_then(|(key, view)| Some((self.backend.muted(key)?, view.muted))) else { return };
        if muted == was { return; }
        self.logic.fullscreen_set_muted(muted);
        apply_audio_session(muted);
    }

    /// The system controller has its own Play on the same player: unless the view follows, the end of what it plays is never seen.
    #[cfg(any(target_os = "ios", test))]
    pub fn sync_playing(&mut self) {
        if self.fullscreen().is_some_and(|(key, _)| self.backend.playing(key)) { self.logic.fullscreen_set_playing(); }
    }

    pub fn seek(&mut self, secs: f32) {
        let cmds = self.logic.fullscreen_seek(secs);
        self.backend.run(&mut self.logic, cmds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_desktop::video_backend::{Frame, Playback};
    use matrix_desktop::video_player::PlayerState;

    #[derive(Default)]
    struct State {
        muted: Option<bool>,
        log: Vec<String>,
        dropped: bool,
        silent: bool,
        no_sound: bool,
        blind: bool,
        limit: Option<u32>,
        opened: usize,
        pictures: usize,
        asked: usize,
    }

    struct Fake(Rc<RefCell<State>>);

    impl Playback for Fake {
        fn play(&self) { self.0.borrow_mut().log.push("play".into()) }
        fn pause(&self) { self.0.borrow_mut().log.push("pause".into()) }
        fn mute(&self, m: bool) { let mut s = self.0.borrow_mut(); s.muted = Some(m); s.log.push(format!("mute {m}")) }
        fn muted(&self) -> Option<bool> { self.0.borrow().muted }
        fn silent(&self) -> bool { self.0.borrow().silent }
        fn has_sound(&self) -> bool { !self.0.borrow().no_sound }
        fn blind(&self) -> bool { self.0.borrow().blind }
        fn limit(&self, side: u32) { self.0.borrow_mut().limit = Some(side) }
        fn set_looping(&self, on: bool) { self.0.borrow_mut().log.push(format!("loop {on}")) }
        fn seek(&self, t: f64) { self.0.borrow_mut().log.push(format!("seek {t}")) }
        fn position(&self) -> f64 { 1. }
        fn duration(&self) -> f64 { 5. }
        fn playing(&self) -> bool { self.0.borrow_mut().asked += 1; true }
        fn failed(&self) -> bool { false }
        fn ended(&self) -> bool { self.0.borrow_mut().asked += 1; false }
        fn frame(&self) -> Option<Frame> { self.0.borrow_mut().pictures += 1; Some(Frame { width: 2, height: 2, rgba: vec![200; 16] }) }
    }

    impl Drop for Fake {
        fn drop(&mut self) { self.0.borrow_mut().dropped = true }
    }

    /// A player over the bytes in memory, like the real opener: no bytes, no player.
    fn rig() -> (VideoUi, Rc<RefCell<State>>) {
        let state = Rc::new(RefCell::new(State::default()));
        let shared = state.clone();
        let ui = VideoUi::with(true, move |bytes| Box::new(move |_, key| bytes.borrow().contains_key(key).then(|| { shared.borrow_mut().opened += 1; Box::new(Fake(shared.clone())) as Box<dyn Playback> })));
        (ui, state)
    }

    fn frames(ui: &mut VideoUi, ctx: &egui::Context, seen: &[&str], n: usize) {
        let seen: Vec<String> = seen.iter().map(|s| (*s).to_owned()).collect();
        for _ in 0..n {
            ui.frame(ctx, &seen);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn probe_thread_failure_is_terminal_and_does_not_retry() {
        use matrix_desktop::linux_video_protocol::VideoError;
        let mut ui = VideoUi::system();
        let mut attempts = 0;
        ui.request_probe_with(|_| { attempts += 1; Err(std::io::Error::other("injected")) });
        assert_eq!(attempts, 1);
        assert!(!ui.probe_pending());
        assert!(!ui.supported());
        assert!(matches!(*ui.probe.as_ref().unwrap().result.lock().unwrap(), Some(Err(VideoError::BackendFault))));
        ui.request_probe_with(|_| panic!("probe must not restart"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unavailable_probe_keeps_the_video_backend_disabled() {
        let ctx = crate::icons::test_context();
        let mut ui = VideoUi::with(false, |_| Box::new(|_, _| panic!("unavailable backend opened")));
        ui.probe = Some(LinuxProbe {
            result: Arc::new(std::sync::Mutex::new(Some(Ok(matrix_desktop::linux_video_helper::Backend::Unavailable)))),
            started: true,
            settled: false,
        });
        assert!(ui.probe_pending());
        ui.poll_probe(&ctx);
        assert!(!ui.probe_pending() && !ui.supported());
        ui.put("a", vec![1u8].into());
        frames(&mut ui, &ctx, &["a"], 2);
        assert!(ui.inline("a").is_none());
    }

    #[test]
    fn a_downloaded_video_on_screen_plays_muted_in_a_loop_and_stops_when_it_leaves() {
        let ctx = crate::icons::test_context();
        let (mut ui, state) = rig();
        frames(&mut ui, &ctx, &["a"], 2);
        assert!(state.borrow().log.is_empty() && ui.inline("a").is_none(), "no bytes yet: the thumbnail stays and no player starts");
        ui.put("a", vec![1u8].into());
        frames(&mut ui, &ctx, &["a"], 3);
        assert_eq!(state.borrow().log, ["mute true", "loop true", "play"]);
        assert!(ui.inline("a").is_some(), "the playing picture replaces the thumbnail");
        frames(&mut ui, &ctx, &[], 1);
        assert!(state.borrow().dropped, "off screen the player is released");
        assert!(ui.inline("a").is_none() && !ui.has("a"), "and its picture and bytes are dropped");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_system_player_preference_releases_the_app_player_and_asks_for_no_probe() {
        let ctx = crate::icons::test_context();
        let (mut ui, state) = rig();
        ui.put("a", vec![1u8].into());
        frames(&mut ui, &ctx, &["a"], 3);
        assert!(ui.inline("a").is_some() && ui.supported() && !ui.external());
        ui.set_system(true);
        frames(&mut ui, &ctx, &["a"], 1);
        assert!(state.borrow().dropped && ui.inline("a").is_none() && !ui.has("a"), "what played is released");
        assert!(!ui.supported() && ui.external());
        ui.set_system(false);
        assert!(ui.supported() && !ui.external(), "back to the app player");
        let mut silent = VideoUi::system();
        silent.set_system(true);
        silent.request_probe();
        assert!(!silent.probe.as_ref().unwrap().started && silent.external(), "the preference needs no probe");
    }

    fn at(ctx: &egui::Context, time: f64) {
        let mut out = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |_| {});
        out.textures_delta.clear();
    }

    #[test]
    fn while_the_list_scrolls_the_bubbles_hold_their_last_picture_and_resume_after_it_stops() {
        let ctx = crate::icons::test_context();
        let (mut ui, state) = rig();
        ui.put("a", vec![1u8].into());
        at(&ctx, 1.);
        frames(&mut ui, &ctx, &["a"], 3);
        state.borrow_mut().log.clear();
        let taken = state.borrow().pictures;
        ui.scrolled(&ctx);
        ui.put("b", vec![1u8].into());
        // "b" comes into view during the scroll: it waits.
        frames(&mut ui, &ctx, &["a", "b"], 3);
        assert_eq!((state.borrow().log.clone(), state.borrow().pictures, state.borrow().opened), (vec!["pause".to_owned()], taken, 1), "paused, no picture taken, nothing opened");
        assert!(ui.inline("a").is_some(), "the last picture stays up, not the thumbnail");
        // AVPlayer answers these only once the pause is done: asking would stall the frame (measured 100 ms).
        let asked = state.borrow().asked;
        frames(&mut ui, &ctx, &["a", "b"], 1);
        assert_eq!(state.borrow().asked, asked, "a held player is not asked where it is");
        at(&ctx, 1.1);
        frames(&mut ui, &ctx, &["a", "b"], 1);
        assert_eq!(state.borrow().opened, 1, "still settling");
        state.borrow_mut().log.clear();
        at(&ctx, 1.3);
        frames(&mut ui, &ctx, &["a"], 1);
        assert_eq!(state.borrow().log, ["play"], "the held player itself starts again");
        state.borrow_mut().log.clear();
        // Its bytes went with it while it was not on the list.
        ui.put("b", vec![1u8].into());
        frames(&mut ui, &ctx, &["a", "b"], 3);
        let log = state.borrow().log.clone();
        assert!(!log.iter().any(|l| l.starts_with("seek")), "goes on from where it was: {log:?}");
        assert!(state.borrow().opened == 2 && !state.borrow().dropped, "the player is the same one, the new video opens now");
        // Out of view while paused: released all the same.
        ui.scrolled(&ctx);
        frames(&mut ui, &ctx, &["a", "b"], 1);
        frames(&mut ui, &ctx, &[], 1);
        assert!(state.borrow().dropped && ui.inline("a").is_none() && !ui.has("a"));
    }

    #[test]
    fn a_still_list_asks_for_the_frame_that_starts_the_videos_again() {
        let ctx = crate::icons::test_context();
        let (mut ui, _state) = rig();
        ui.put("a", vec![1u8].into());
        let seen = ["a".to_owned()];
        let mut pass = |ui: &mut VideoUi, time: f64| {
            let mut out = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |root| { ui.frame(root.ctx(), &seen); });
            out.textures_delta.clear();
            out.viewport_output[&egui::ViewportId::ROOT].repaint_delay.as_secs_f64()
        };
        for i in 0..4 { pass(&mut ui, 1. + f64::from(i) * 0.02); }
        ui.scrolled(&ctx);
        for i in 0..3 { pass(&mut ui, 1.07 + f64::from(i) * 0.001); }
        let wait = pass(&mut ui, 1.08);
        assert!(wait > 0. && wait <= SETTLE, "a frame is due when the list has settled, not at {wait} s");
    }

    #[test]
    fn a_bubble_asks_for_pictures_of_its_own_size_and_the_viewer_for_the_original() {
        let ctx = crate::icons::test_context();
        let (mut ui, state) = rig();
        ui.put("a", vec![1u8].into());
        frames(&mut ui, &ctx, &["a"], 3);
        assert_eq!(state.borrow_mut().limit.take(), Some((crate::timeline::PIC_COLUMN * ctx.pixels_per_point()).ceil() as u32));
        ui.open_fullscreen("a", None);
        frames(&mut ui, &ctx, &["a"], 3);
        assert_eq!(state.borrow().limit, None);
    }

    #[test]
    fn a_viewer_video_without_its_sound_says_so_once() {
        let ctx = crate::icons::test_context();
        let (mut ui, state) = rig();
        state.borrow_mut().silent = true;
        ui.put("a", vec![1u8].into());
        assert!(!(0..3).any(|_| ui.frame(&ctx, &["a".into()]).is_some()), "a bubble plays muted anyway");
        ui.open_fullscreen("a", None);
        let said: Vec<_> = (0..4).filter_map(|_| ui.frame(&ctx, &[])).collect();
        assert_eq!(said, ["Sound not supported"]);
        assert!(ui.fullscreen().is_some(), "the video still plays");
    }

    #[test]
    fn a_viewer_video_that_loses_its_sound_says_so_and_has_nothing_to_mute() {
        let ctx = crate::icons::test_context();
        let (mut ui, state) = rig();
        ui.put("a", vec![1u8].into());
        ui.open_fullscreen("a", None);
        assert!((0..3).all(|_| ui.frame(&ctx, &[]).is_none()) && ui.has_sound());
        state.borrow_mut().silent = true;
        state.borrow_mut().no_sound = true;
        let said: Vec<_> = (0..4).filter_map(|_| ui.frame(&ctx, &[])).collect();
        assert_eq!(said, ["Sound not supported"]);
        assert!(!ui.has_sound());
    }

    #[test]
    fn a_viewer_video_without_its_pictures_says_so_once() {
        let ctx = crate::icons::test_context();
        let (mut ui, state) = rig();
        state.borrow_mut().blind = true;
        ui.put("a", vec![1u8].into());
        ui.open_fullscreen("a", None);
        let said: Vec<_> = (0..4).filter_map(|_| ui.frame(&ctx, &[])).collect();
        assert_eq!(said, ["Video not supported"]);
        assert!(ui.fullscreen().is_some(), "the sound plays");
    }

    #[test]
    fn a_video_not_supported_here_keeps_its_thumbnail() {
        let ctx = crate::icons::test_context();
        let mut ui = VideoUi::with(false, |_| Box::new(|_, _| panic!("no player is ever opened")));
        ui.put("a", vec![1u8].into());
        frames(&mut ui, &ctx, &["a"], 3);
        assert!(ui.inline("a").is_none());
    }

    #[test]
    fn the_viewer_plays_muted_until_asked_and_closing_it_releases_the_player() {
        let ctx = crate::icons::test_context();
        let (mut ui, state) = rig();
        ui.put("a", vec![1u8].into());
        frames(&mut ui, &ctx, &["a"], 3);
        state.borrow_mut().log.clear();
        ui.open_fullscreen("a", None);
        assert!(state.borrow().dropped, "the bubble's player makes way for the viewer's");
        frames(&mut ui, &ctx, &["a"], 3);
        assert_eq!(state.borrow().log, ["mute true", "loop false", "play"]);
        assert!(ui.fullscreen_texture().is_some());
        let (key, view) = ui.fullscreen().unwrap();
        assert_eq!((key, view.state, view.muted), ("a", PlayerState::Playing, true));
        state.borrow_mut().log.clear();
        ui.toggle_mute();
        ui.seek(3.);
        ui.toggle_play();
        assert_eq!(state.borrow().log, ["mute false", "seek 3", "pause"]);
        state.borrow_mut().dropped = false;
        ui.close_fullscreen();
        assert!(state.borrow().dropped && ui.fullscreen().is_none());
    }

    #[test]
    fn the_audio_session_follows_the_sound_of_the_viewer() {
        use matrix_desktop::video_player::AudioSession::{Ambient, Playback};
        let ctx = crate::icons::test_context();
        let (mut ui, state) = rig();
        ui.put("a", vec![1u8].into());
        SESSIONS.take();
        ui.open_fullscreen("a", None);
        frames(&mut ui, &ctx, &["a"], 2);
        assert_eq!(state.borrow().log, ["mute true", "loop false", "play"]);
        assert!(ui.fullscreen().unwrap().1.muted);
        assert_eq!(SESSIONS.take(), [Ambient]);
        ui.toggle_mute();
        assert_eq!(SESSIONS.take(), [Playback]);
        ui.sync_muted();
        assert!(SESSIONS.take().is_empty(), "nothing changed behind the view");
        // The system controller mutes, then unmutes, the shared player.
        for (muted, session) in [(true, Ambient), (false, Playback)] {
            state.borrow_mut().muted = Some(muted);
            ui.sync_muted();
            assert_eq!(ui.fullscreen().unwrap().1.muted, muted);
            assert_eq!(SESSIONS.take(), [session]);
        }
        ui.close_fullscreen();
        ui.close_fullscreen();
        assert_eq!(SESSIONS.take(), [Ambient], "once, and only if a video was open");
    }

    #[test]
    fn a_tap_opens_the_viewer_and_never_the_share_sheet() {
        let (ui, _) = rig();
        for tap in [Tap::Bubble, Tap::FullscreenIcon] {
            assert_eq!(ui.tap(tap, "a"), Some(Action::OpenFullscreen("a".into())));
        }
    }
}

/// Test hook GNOBBI_EGUI_FAKE_VIDEO (debug and `test-hooks` builds only): a synthetic player, so screenshots on Linux show a
/// playing bubble and the viewer. It decodes nothing and plays no sound.
mod qa {
    use matrix_desktop::video_backend::{Frame, Playback};
    use std::{cell::Cell, time::Instant};

    pub struct Pattern { at: Cell<Instant>, base: Cell<f64>, playing: Cell<bool>, sent: Cell<i64> }

    const LEN: f64 = 6.0;

    impl Pattern {
        pub fn new() -> Self {
            Self { at: Cell::new(Instant::now()), base: Cell::new(0.0), playing: Cell::new(false), sent: Cell::new(-1) }
        }
        fn set(&self, base: f64, playing: bool) {
            self.base.set(base);
            self.at.set(Instant::now());
            self.playing.set(playing);
        }
    }

    impl Playback for Pattern {
        fn play(&self) { self.set(self.position(), true) }
        fn pause(&self) { self.set(self.position(), false) }
        fn mute(&self, _: bool) {}
        fn set_looping(&self, _: bool) {}
        fn seek(&self, seconds: f64) { self.set(seconds.clamp(0.0, LEN), self.playing.get()); self.sent.set(-1) }
        fn position(&self) -> f64 {
            let moved = if self.playing.get() { self.at.get().elapsed().as_secs_f64() } else { 0.0 };
            (self.base.get() + moved) % LEN
        }
        fn duration(&self) -> f64 { LEN }
        fn playing(&self) -> bool { self.playing.get() }
        fn failed(&self) -> bool { false }
        fn ended(&self) -> bool { false }
        fn frame(&self) -> Option<Frame> {
            let tenth = (self.position() * 10.0) as i64;
            if self.sent.replace(tenth) == tenth { return None }
            let (width, height) = (320usize, 200usize);
            let mut rgba = Vec::with_capacity(width * height * 4);
            for y in 0..height {
                for x in 0..width {
                    let band = ((x + y) / 40 + tenth as usize) % 6;
                    rgba.extend_from_slice(&[40 + band as u8 * 35, 200 - band as u8 * 25, 120 + (x * 100 / width) as u8, 255]);
                }
            }
            Some(Frame { width, height, rgba })
        }
    }
}
