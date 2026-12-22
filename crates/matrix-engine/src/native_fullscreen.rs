//! Platform-independent lifecycle; native AVKit owns video orientation and aspect.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NativeFullscreenState {
    #[default]
    Closed,
    Opening,
    Playing,
    PictureInPicture,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    OpenRequested,
    Started,
    Failed,
    Dismissed(f64),
    /// The Picture in Picture window stopped: a close, unless a restore already brought the controller back.
    PipStopped(f64),
    PipStarted,
    RestoreFromPip,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    None,
    Fallback,
    Seek(f64),
}

impl NativeFullscreenState {
    /// A failed start includes a timeout, reported by the platform as `Failed`.
    pub fn transition(self, event: Event) -> (Self, Outcome) {
        use Event::*;
        use NativeFullscreenState::*;
        match (self, event) {
            (Closed, OpenRequested) => (Opening, Outcome::None),
            (Opening, Started) => (Playing, Outcome::None),
            (Opening, Failed) => (Closed, Outcome::Fallback),
            (Playing, PipStarted) => (PictureInPicture, Outcome::None),
            (PictureInPicture, RestoreFromPip) => (Playing, Outcome::None),
            (Opening | Playing | PictureInPicture, Dismissed(time)) | (PictureInPicture, PipStopped(time)) => {
                let time = if time.is_finite() && time >= 0.0 { time } else { 0.0 };
                (Closed, Outcome::Seek(time))
            }
            _ => (self, Outcome::None),
        }
    }

    /// The events of one frame, one by one in order (each sees the state the previous left). The time of a closing event is
    /// read from `position` only then: the one the player has at that moment, not one seen earlier. `Some` = closed, go back there.
    pub fn apply(mut self, events: impl IntoIterator<Item = Event>, position: impl Fn() -> f64) -> (Self, Option<f64>) {
        for event in events {
            let event = match event {
                Event::Dismissed(_) => Event::Dismissed(position()),
                Event::PipStopped(_) => Event::PipStopped(position()),
                other => other,
            };
            let (state, outcome) = self.transition(event);
            self = state;
            if let Outcome::Seek(time) = outcome { return (self, Some(time)); }
        }
        (self, None)
    }
}

/// What a Play on a video of the viewer asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayAction {
    /// The viewer's own player draws and plays it (no native player on this platform).
    InApp,
    /// Present the native controller over a new player.
    OpenNative,
    /// The native player of this video is already there, paused (after a close or Picture in Picture): show it again from where it is.
    ResumeNative,
}

/// `native`: the platform has a native player, with its state. The viewer draws the player's picture and controls only without one:
/// with one, the native controller (or its Picture in Picture window) is the single place the video plays.
pub fn viewer_draws_player(native: Option<NativeFullscreenState>) -> bool {
    native.is_none()
}

pub fn play_action(native: bool, paused_player: bool) -> PlayAction {
    match (native, paused_player) {
        (false, _) => PlayAction::InApp,
        (true, false) => PlayAction::OpenNative,
        (true, true) => PlayAction::ResumeNative,
    }
}

/// Stepping onto a video starts it by itself only where the viewer plays it; with a native player the user taps Play.
pub fn step_autoplays(native: bool) -> bool {
    !native
}

#[cfg(test)]
mod tests {
    use super::*;
    use NativeFullscreenState::*;

    #[test]
    fn viewer_never_draws_the_player_while_native_owns_it() {
        for state in [Closed, Opening, Playing, PictureInPicture] {
            assert!(!viewer_draws_player(Some(state)), "{state:?}");
        }
        assert!(viewer_draws_player(None));
    }

    #[test]
    fn play_opens_the_native_player_directly_on_ios_only() {
        assert_eq!(play_action(true, false), PlayAction::OpenNative);
        assert_eq!(play_action(true, true), PlayAction::ResumeNative);
        assert_eq!(play_action(false, true), PlayAction::InApp);
        assert_eq!(play_action(false, false), PlayAction::InApp);
    }

    #[test]
    fn a_swipe_onto_a_video_waits_for_play_with_a_native_player() {
        assert!(!step_autoplays(true));
        assert!(step_autoplays(false));
    }

    #[test]
    fn pip_stop_or_dismiss_after_a_restore_leaves_one_consistent_state() {
        let (s, back) = Playing.apply([Event::PipStarted, Event::RestoreFromPip, Event::PipStopped(0.)], || 12.5);
        assert_eq!((s, back), (Playing, None));
        let (s, back) = Playing.apply([Event::PipStarted, Event::PipStopped(0.)], || 12.5);
        assert_eq!((s, back), (Closed, Some(12.5)));
        let (s, back) = Playing.apply([Event::Dismissed(0.)], || f64::NAN);
        assert_eq!((s, back), (Closed, Some(0.)));
    }
}
