//! Platform-free logic of the video player: which videos play, with what sound, and what a tap does.
//! The backend (AVPlayer on Apple) only executes the returned [`Cmd`]s and reports back
//! `loaded` / `failed` / `ended` / `progress`; the UI calls `sync` every frame with the visible videos.
//! Nothing here touches the disk: the backend plays from memory.
use std::collections::BTreeMap;

/// Players running (loading or playing) at the same time in the chat.
pub const MAX_ACTIVE: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerState {
    Idle,
    Loading,
    Playing,
    Paused,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Surface {
    Inline,
    Fullscreen,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Prepare { muted: bool, looping: bool },
    Play,
    Pause,
    SetMuted(bool),
    Seek(f32),
    /// Percent of the file's own level: this player's sound only, never the system's.
    SetVolume(u8),
    /// Stop and free the player.
    Release,
}

/// One instruction for the backend.
#[derive(Clone, Debug, PartialEq)]
pub struct Cmd {
    pub surface: Surface,
    pub key: String,
    pub op: Op,
}

/// A video bubble on screen. `downloaded`: the bytes are available (no autoplay before that).
#[derive(Clone, Debug, PartialEq)]
pub struct Visible {
    pub key: String,
    pub downloaded: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    Bubble,
    FullscreenIcon,
    ShareIcon,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    OpenFullscreen(String),
    OpenShare(String),
}

/// The audio session a video needs (iOS): `Ambient` mixes with other apps' audio, `Playback` takes it over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioSession {
    Ambient,
    Playback,
}

pub fn audio_session(muted: bool) -> AudioSession {
    if muted { AudioSession::Ambient } else { AudioSession::Playback }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FullscreenView {
    pub state: PlayerState,
    pub muted: bool,
    /// Percent of the file's own level (1..=100), kept while muted.
    pub volume: u8,
    pub position: f32,
    pub duration: f32,
}

struct Fullscreen {
    key: String,
    view: FullscreenView,
    at_end: bool,
}

#[derive(Default)]
pub struct Players {
    inline: BTreeMap<String, PlayerState>,
    fullscreen: Option<Fullscreen>,
    reduce_motion: bool,
    scrolling: bool,
    remember_errors: bool,
    start_muted: bool,
    /// `None`: the file's own level.
    start_volume: Option<u8>,
}

fn cmd(surface: Surface, key: &str, op: Op) -> Cmd {
    Cmd { surface, key: key.into(), op }
}

fn active(s: PlayerState) -> bool {
    matches!(s, PlayerState::Loading | PlayerState::Playing)
}

impl Players {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn remember_errors(&mut self, on: bool) { self.remember_errors = on; }

    /// The system «reduce motion» preference: no autoplay, the thumbnail stays.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.reduce_motion = on;
    }

    /// Whether the next large viewer opens muted: the caller's default, or the choice it remembers.
    pub fn set_start_muted(&mut self, on: bool) {
        self.start_muted = on;
    }

    /// The volume the next large viewer opens with.
    pub fn set_start_volume(&mut self, percent: u8) {
        self.start_volume = Some(percent.clamp(1, 100));
    }

    /// 0 mutes and keeps the level, so that unmuting brings it back.
    pub fn fullscreen_set_volume(&mut self, percent: u8) -> Vec<Cmd> {
        let Some(f) = self.fullscreen.as_mut() else { return vec![] };
        let mut out = vec![];
        let percent = percent.min(100);
        if percent > 0 && percent != f.view.volume {
            f.view.volume = percent;
            out.push(cmd(Surface::Fullscreen, &f.key, Op::SetVolume(percent)));
        }
        if (percent == 0) != f.view.muted {
            f.view.muted = percent == 0;
            out.push(cmd(Surface::Fullscreen, &f.key, Op::SetMuted(f.view.muted)));
        }
        out
    }

    pub fn state(&self, key: &str) -> PlayerState {
        self.inline.get(key).copied().unwrap_or(PlayerState::Idle)
    }

    /// While the list moves the bubbles' players pause and none starts.
    pub fn set_scrolling(&mut self, on: bool) {
        self.scrolling = on;
    }

    /// The thumbnail covers the bubble until the video really plays; a paused one keeps its last picture.
    pub fn thumbnail_visible(&self, key: &str) -> bool {
        !matches!(self.state(key), PlayerState::Playing | PlayerState::Paused)
    }

    /// Bring the inline players in line with the videos on screen, most important first.
    pub fn sync(&mut self, visible: &[Visible]) -> Vec<Cmd> {
        let allowed = !self.reduce_motion && self.fullscreen.is_none();
        let wanted: Vec<&str> = visible
            .iter()
            .filter(|v| allowed && v.downloaded && self.state(&v.key) != PlayerState::Error)
            .take(MAX_ACTIVE)
            .map(|v| v.key.as_str())
            .collect();
        let mut out = vec![];
        let on_screen = |k: &str| visible.iter().any(|v| v.key == k);
        // Stop what is no longer visible; some backends retain errors until an explicit retry.
        let remember_errors = self.remember_errors;
        let scrolling = self.scrolling;
        self.inline.retain(|k, s| {
            // During a scroll only what left the screen (or may not play at all) goes: a picture in view never drops back to its thumbnail.
            let keep = if scrolling { allowed && on_screen(k) } else { wanted.contains(&k.as_str()) };
            if (active(*s) || *s == PlayerState::Paused) && !keep {
                out.push(cmd(Surface::Inline, k, Op::Release));
                return false;
            }
            if scrolling && *s == PlayerState::Playing {
                *s = PlayerState::Paused;
                out.push(cmd(Surface::Inline, k, Op::Pause));
            }
            on_screen(k) || (remember_errors && *s == PlayerState::Error)
        });
        for k in wanted.into_iter().filter(|_| !scrolling) {
            match self.state(k) {
                PlayerState::Idle => {
                    self.inline.insert(k.into(), PlayerState::Loading);
                    out.push(cmd(Surface::Inline, k, Op::Prepare { muted: true, looping: true }));
                }
                PlayerState::Paused => {
                    self.inline.insert(k.into(), PlayerState::Playing);
                    out.push(cmd(Surface::Inline, k, Op::Play));
                }
                _ => {}
            }
        }
        out
    }

    pub fn loaded(&mut self, surface: Surface, key: &str) -> Vec<Cmd> {
        let state = match surface {
            Surface::Inline => self.inline.get_mut(key),
            Surface::Fullscreen => self.fullscreen.as_mut().filter(|f| f.key == key).map(|f| &mut f.view.state),
        };
        match state {
            Some(s) if *s == PlayerState::Loading && surface == Surface::Inline && self.scrolling => {
                *s = PlayerState::Paused;
                vec![]
            }
            Some(s) if *s == PlayerState::Loading => {
                *s = PlayerState::Playing;
                vec![cmd(surface, key, Op::Play)]
            }
            _ => vec![],
        }
    }

    pub fn failed(&mut self, surface: Surface, key: &str) -> Vec<Cmd> {
        let state = match surface {
            Surface::Inline => self.inline.get_mut(key),
            Surface::Fullscreen => self.fullscreen.as_mut().filter(|f| f.key == key).map(|f| &mut f.view.state),
        };
        match state {
            Some(s) if active(*s) || *s == PlayerState::Paused => {
                *s = PlayerState::Error;
                vec![cmd(surface, key, Op::Release)]
            }
            _ => vec![],
        }
    }

    /// The video reached its end: inline loops, fullscreen stops on the last frame.
    pub fn ended(&mut self, surface: Surface, key: &str) -> Vec<Cmd> {
        match surface {
            Surface::Inline if self.state(key) == PlayerState::Playing => {
                vec![cmd(surface, key, Op::Seek(0.0)), cmd(surface, key, Op::Play)]
            }
            Surface::Fullscreen => {
                if let Some(f) = self.fullscreen.as_mut().filter(|f| f.key == key && f.view.state == PlayerState::Playing) {
                    f.view.state = PlayerState::Paused;
                    f.at_end = true;
                }
                vec![]
            }
            _ => vec![],
        }
    }

    /// Playhead report from the backend for the fullscreen video.
    pub fn progress(&mut self, key: &str, position: f32, duration: f32) {
        if let Some(f) = self.fullscreen.as_mut().filter(|f| f.key == key) {
            f.view.duration = duration.max(0.0);
            f.view.position = if f.view.duration > 0.0 { position.clamp(0.0, f.view.duration) } else { position.max(0.0) };
        }
    }

    /// What a tap means. The share sheet only comes from its own icon.
    pub fn tap(&self, tap: Tap, key: &str) -> Option<Action> {
        match tap {
            Tap::ShareIcon => Some(Action::OpenShare(key.into())),
            _ if self.fullscreen.is_some() => None,
            _ => Some(Action::OpenFullscreen(key.into())),
        }
    }

    pub fn fullscreen_key(&self) -> Option<&str> {
        self.fullscreen.as_ref().map(|f| f.key.as_str())
    }

    pub fn fullscreen_view(&self) -> Option<FullscreenView> {
        self.fullscreen.as_ref().map(|f| f.view)
    }

    /// The fullscreen video has played to its end and waits on the last frame: `Some(muted)`.
    pub fn fullscreen_ended(&self) -> Option<bool> {
        self.fullscreen.as_ref().filter(|f| f.at_end).map(|f| f.view.muted)
    }

    /// Open the fullscreen, with sound unless `set_start_muted`; every inline player is released meanwhile.
    pub fn open_fullscreen(&mut self, key: &str) -> Vec<Cmd> {
        let mut out = self.close_fullscreen();
        for (k, s) in std::mem::take(&mut self.inline) {
            if active(s) || s == PlayerState::Paused {
                out.push(cmd(Surface::Inline, &k, Op::Release));
            } else if self.remember_errors && s == PlayerState::Error {
                self.inline.insert(k, s);
            }
        }
        self.fullscreen = Some(Fullscreen {
            key: key.into(),
            view: FullscreenView { state: PlayerState::Loading, muted: self.start_muted, volume: self.start_volume.unwrap_or(100), position: 0.0, duration: 0.0 },
            at_end: false,
        });
        out.push(cmd(Surface::Fullscreen, key, Op::Prepare { muted: self.start_muted, looping: false }));
        if let Some(percent) = self.start_volume.filter(|&p| p < 100) {
            out.push(cmd(Surface::Fullscreen, key, Op::SetVolume(percent)));
        }
        out
    }

    pub fn close_fullscreen(&mut self) -> Vec<Cmd> {
        self.fullscreen.take().map(|f| vec![cmd(Surface::Fullscreen, &f.key, Op::Release)]).unwrap_or_default()
    }

    pub fn fullscreen_toggle_play(&mut self) -> Vec<Cmd> {
        let Some(f) = self.fullscreen.as_mut() else { return vec![] };
        match f.view.state {
            PlayerState::Playing => {
                f.view.state = PlayerState::Paused;
                vec![cmd(Surface::Fullscreen, &f.key, Op::Pause)]
            }
            PlayerState::Paused => {
                f.view.state = PlayerState::Playing;
                let mut out = vec![];
                if std::mem::take(&mut f.at_end) {
                    f.view.position = 0.0;
                    out.push(cmd(Surface::Fullscreen, &f.key, Op::Seek(0.0)));
                }
                out.push(cmd(Surface::Fullscreen, &f.key, Op::Play));
                out
            }
            _ => vec![],
        }
    }

    pub fn fullscreen_toggle_mute(&mut self) -> Vec<Cmd> {
        let Some(f) = self.fullscreen.as_mut() else { return vec![] };
        f.view.muted = !f.view.muted;
        vec![cmd(Surface::Fullscreen, &f.key, Op::SetMuted(f.view.muted))]
    }

    /// Back from the system fullscreen: its controls may have changed the player's sound, the view follows.
    /// The player already is that way, so there is no command.
    pub fn fullscreen_set_muted(&mut self, muted: bool) {
        if let Some(f) = self.fullscreen.as_mut() {
            f.view.muted = muted;
        }
    }

    /// The system fullscreen pressed Play: the view follows. The player already runs, so there is no command.
    pub fn fullscreen_set_playing(&mut self) {
        if let Some(f) = self.fullscreen.as_mut().filter(|f| f.view.state == PlayerState::Paused) {
            f.view.state = PlayerState::Playing;
            f.at_end = false;
        }
    }

    /// Move the playhead to `secs`, kept inside the video.
    pub fn fullscreen_seek(&mut self, secs: f32) -> Vec<Cmd> {
        let Some(f) = self.fullscreen.as_mut() else { return vec![] };
        if f.view.duration <= 0.0 { return vec![]; }
        f.view.position = secs.clamp(0.0, f.view.duration);
        f.at_end = false;
        vec![cmd(Surface::Fullscreen, &f.key, Op::Seek(f.view.position))]
    }
}
