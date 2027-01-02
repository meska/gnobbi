//! Runs the [`Cmd`]s of `video_player` on real players and reports what they do back to the logic.
//! The players come from an [`Open`] closure (AVPlayer over memory on Apple, see `matrix_engine::video_play`);
//! everything here is platform-free and tested with a fake player. Call `poll` once per frame, on the main thread.
use crate::video_player::{Cmd, Op, PlayerState, Players, Surface};
pub use matrix_engine::video_play::Frame;
use matrix_engine::video_play::VideoPlayer;
use std::{collections::BTreeMap, sync::Arc, time::Duration};

/// What the backend needs from a player; `VideoPlayer` is the Apple one.
pub trait Playback {
    fn play(&self);
    fn pause(&self);
    fn mute(&self, muted: bool);
    /// Percent of the file's own level.
    fn volume(&self, _percent: u8) {}
    /// What the player itself says, for players something else can mute (the iOS system controller); `None` when unknown.
    fn muted(&self) -> Option<bool> { None }
    /// The file's sound was left out (see `VideoPlayer::silent`).
    fn silent(&self) -> bool { false }
    /// Whether there is sound to mute; `false` hides the speaker button.
    fn has_sound(&self) -> bool { true }
    /// The file's pictures were left out (see `VideoPlayer::blind`).
    fn blind(&self) -> bool { false }
    /// Longest side of the pictures a bubble wants (see `VideoPlayer::limit`).
    fn limit(&self, _side: u32) {}
    fn set_looping(&self, on: bool);
    fn seek(&self, seconds: f64);
    fn position(&self) -> f64;
    /// Zero when the duration is not known.
    fn duration(&self) -> f64;
    fn ready(&self) -> bool { self.duration() > 0. }
    /// Whether a paused player needs periodic health checks.
    fn poll_while_paused(&self) -> bool { false }
    fn playing(&self) -> bool;
    fn failed(&self) -> bool;
    fn ended(&self) -> bool;
    /// A picture newer than the last one returned.
    fn frame(&self) -> Option<Frame>;
    /// The platform player, for the native fullscreen controller (iOS); `None` when there is none to show.
    #[cfg(target_os = "ios")]
    fn native_player(&self) -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> { None }
}

impl Playback for VideoPlayer {
    fn play(&self) { VideoPlayer::play(self) }
    fn pause(&self) { VideoPlayer::pause(self) }
    fn mute(&self, muted: bool) { VideoPlayer::mute(self, muted) }
    fn volume(&self, percent: u8) { VideoPlayer::volume(self, percent) }
    fn silent(&self) -> bool { VideoPlayer::silent(self) }
    fn blind(&self) -> bool { VideoPlayer::blind(self) }
    fn set_looping(&self, on: bool) { VideoPlayer::set_looping(self, on) }
    fn seek(&self, seconds: f64) { VideoPlayer::seek(self, seconds) }
    fn position(&self) -> f64 { VideoPlayer::position(self) }
    fn duration(&self) -> f64 { VideoPlayer::duration(self) }
    fn playing(&self) -> bool { VideoPlayer::playing(self) }
    fn failed(&self) -> bool { VideoPlayer::failed(self) }
    fn ended(&self) -> bool { VideoPlayer::ended(self) }
    fn limit(&self, side: u32) { VideoPlayer::limit(self, side) }
    fn frame(&self) -> Option<Frame> { VideoPlayer::frame(self) }
    #[cfg(target_os = "ios")]
    fn muted(&self) -> Option<bool> { Some(VideoPlayer::muted(self)) }
    #[cfg(target_os = "ios")]
    fn native_player(&self) -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> { Some(self.av_player()) }
}

/// Player over the (already decrypted, in-memory) bytes of the video `key`; `None` when the system cannot play here.
pub type Open = Box<dyn FnMut(Surface, &str) -> Option<Box<dyn Playback>>>;

/// The real opener: `bytes` finds the video in memory, nothing touches the disk.
pub fn apple_open(mut bytes: impl FnMut(&str) -> Option<Arc<[u8]>> + 'static) -> Open {
    Box::new(move |_, key| VideoPlayer::open_memory(bytes(key)?).map(|p| Box::new(p) as Box<dyn Playback>))
}

/// Pause between two polls while something plays or loads: one video frame at 60 Hz. Idle means no repaint at all.
pub const TICK: Duration = Duration::from_millis(16);
/// Polls to wait for the picture of a seek or of the first load while paused (about a second), then give up ticking.
const WAIT: u8 = 60;

#[derive(Default)]
pub struct Polled {
    /// New pictures to upload to the texture of (surface, key).
    pub frames: Vec<(Surface, String, Frame)>,
    /// The fullscreen video that just loaded plays without its file's sound.
    pub silent: bool,
    /// The fullscreen video that just loaded plays its sound alone.
    pub blind: bool,
    /// Ask for the next repaint after this long; `None` when no player is alive.
    pub repaint_after: Option<Duration>,
}

fn held(logic: &Players, surface: Surface, key: &str) -> bool {
    surface == Surface::Inline && logic.state(key) == PlayerState::Paused
}

struct Entry {
    player: Box<dyn Playback>,
    loaded: bool,
    /// «No sound» was already reported.
    said_silent: bool,
    /// Polls left to wait for a picture although nothing plays.
    wait: u8,
}

pub struct Backend {
    open: Open,
    live: BTreeMap<(Surface, String), Entry>,
    /// Longest side in pixels of a bubble's pictures; 0 leaves the file's size.
    pub inline_side: u32,
}

impl Backend {
    pub fn new(open: Open) -> Self {
        Self { open, live: BTreeMap::new(), inline_side: 0 }
    }

    pub fn alive(&self) -> usize {
        self.live.len()
    }

    /// Execute the commands; what the logic answers (an unplayable video fails at once) is executed too.
    pub fn run(&mut self, logic: &mut Players, cmds: Vec<Cmd>) {
        let mut todo = std::collections::VecDeque::from(cmds);
        while let Some(Cmd { surface, key, op }) = todo.pop_front() {
            let id = (surface, key);
            match op {
                Op::Prepare { muted, looping } => match (self.open)(id.0, &id.1) {
                    Some(player) => {
                        if id.0 == Surface::Inline && self.inline_side > 0 { player.limit(self.inline_side); }
                        player.mute(muted);
                        player.set_looping(looping);
                        self.live.insert(id, Entry { player, loaded: false, said_silent: false, wait: WAIT });
                    }
                    None => todo.extend(logic.failed(id.0, &id.1)),
                },
                // Dropping the player pauses it, detaches its output and frees the decoder.
                Op::Release => drop(self.live.remove(&id)),
                op => {
                    let Some(e) = self.live.get_mut(&id) else { continue };
                    match op {
                        Op::Play => e.player.play(),
                        Op::Pause => e.player.pause(),
                        Op::SetMuted(m) => e.player.mute(m),
                        Op::SetVolume(v) => e.player.volume(v),
                        Op::Seek(s) => {
                            e.player.seek(f64::from(s));
                            e.wait = WAIT;
                        }
                        Op::Prepare { .. } | Op::Release => {}
                    }
                }
            }
        }
    }

    /// The player of the fullscreen video `key`, if it is alive.
    #[cfg(target_os = "ios")]
    pub fn native_player(&self, key: &str) -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
        self.live.get(&(Surface::Fullscreen, key.to_owned()))?.player.native_player()
    }

    /// Whether the fullscreen player of `key` is muted right now.
    pub fn muted(&self, key: &str) -> Option<bool> {
        self.live.get(&(Surface::Fullscreen, key.to_owned()))?.player.muted()
    }

    /// Whether the fullscreen player of `key` has sound to mute.
    pub fn has_sound(&self, key: &str) -> bool {
        self.live.get(&(Surface::Fullscreen, key.to_owned())).is_none_or(|e| e.player.has_sound())
    }

    /// Whether the fullscreen player of `key` runs right now.
    pub fn playing(&self, key: &str) -> bool {
        self.live.get(&(Surface::Fullscreen, key.to_owned())).is_some_and(|e| e.player.playing())
    }

    /// Pauses the fullscreen player of `key` itself, whatever the logic's view says (the native controller plays it too).
    #[cfg(target_os = "ios")]
    pub fn pause_live(&self, key: &str) {
        if let Some(e) = self.live.get(&(Surface::Fullscreen, key.to_owned())) { e.player.pause(); }
    }

    /// Where the fullscreen player of `key` is now.
    #[cfg(target_os = "ios")]
    pub fn position(&self, key: &str) -> Option<f64> {
        Some(self.live.get(&(Surface::Fullscreen, key.to_owned()))?.player.position())
    }

    /// Look at every player: report loaded / failed / ended / position to the logic, collect new pictures.
    pub fn poll(&mut self, logic: &mut Players) -> Polled {
        let mut out = Polled::default();
        let mut cmds = vec![];
        for ((surface, key), e) in &mut self.live {
            if e.player.failed() {
                cmds.extend(logic.failed(*surface, key));
                continue;
            }
            if !e.loaded && e.player.ready() {
                e.loaded = true;
                out.blind |= *surface == Surface::Fullscreen && e.player.blind();
                cmds.extend(logic.loaded(*surface, key));
            }
            // Not only at load: a sound server can go away while the video plays.
            if e.loaded && !e.said_silent && *surface == Surface::Fullscreen && e.player.silent() {
                e.said_silent = true;
                out.silent = true;
            }
            // A bubble held still by a scroll is asked nothing: AVPlayer answers only once the pause is done (100 ms stall).
            if held(logic, *surface, key) { continue; }
            if e.loaded {
                if let Some(frame) = e.player.frame() {
                    e.wait = 0;
                    out.frames.push((*surface, key.clone(), frame));
                }
                if *surface == Surface::Fullscreen {
                    logic.progress(key, e.player.position() as f32, e.player.duration() as f32);
                }
                if e.player.ended() {
                    cmds.extend(logic.ended(*surface, key));
                }
            }
        }
        self.run(logic, cmds);
        // Repaint only while something moves: a load, a playing video, a seek still waiting for its picture.
        let moving = self.live.iter_mut().any(|((surface, key), e)| {
            e.wait = e.wait.saturating_sub(1);
            !held(logic, *surface, key) && (!e.loaded || e.player.playing() || e.wait > 0)
        });
        out.repaint_after = if moving { Some(TICK) } else if self.live.values().any(|e| e.player.poll_while_paused()) { Some(Duration::from_millis(250)) } else { None };
        out
    }
}
