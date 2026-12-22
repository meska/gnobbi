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
    /// Not a Play (Share, a failed read, no player support): the file is fetched as before.
    Fetch,
    /// The controller is there already (Opening or Playing): nothing to do, the player is not touched.
    Nothing,
    /// Present the native controller over a new player.
    OpenNative,
    /// The player of this video waits paused (after a close): the controller shows it again from where it is, and it plays.
    ResumeNative,
    /// The player of this video runs in Picture in Picture: the controller comes back on it, at its position, without a toggle.
    ReturnFromPip,
}

/// The player the video layer holds for the video on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldPlayer {
    None,
    Paused,
    Running,
}

pub fn play_action(native: NativeFullscreenState, held: HeldPlayer, share: bool, failed: bool, supported: bool) -> PlayAction {
    use NativeFullscreenState::*;
    if share || failed || !supported { return PlayAction::Fetch; }
    match (native, held) {
        (Opening | Playing, _) => PlayAction::Nothing,
        (PictureInPicture, HeldPlayer::None) => PlayAction::OpenNative,
        (PictureInPicture, _) => PlayAction::ReturnFromPip,
        (Closed, HeldPlayer::Paused) => PlayAction::ResumeNative,
        (Closed, _) => PlayAction::OpenNative,
    }
}

/// The viewer draws the player's picture and controls only without a native player: with one, the native controller (or its
/// Picture in Picture window) is the single place the video plays.
pub fn viewer_draws_player(native: Option<NativeFullscreenState>) -> bool {
    native.is_none()
}

/// Stepping onto a video starts it by itself only where the viewer plays it; with a native player the user taps Play.
pub fn step_autoplays(native: bool) -> bool {
    !native
}

#[cfg(test)]
mod tests {
    use super::*;
    use NativeFullscreenState::*;

    const PLAY: (bool, bool, bool) = (false, false, true);

    fn play(native: NativeFullscreenState, held: HeldPlayer) -> PlayAction {
        play_action(native, held, PLAY.0, PLAY.1, PLAY.2)
    }

    #[test]
    fn play_in_pip_keeps_the_running_player() {
        assert_eq!(play(PictureInPicture, HeldPlayer::Running), PlayAction::ReturnFromPip);
        assert_eq!(play(PictureInPicture, HeldPlayer::Paused), PlayAction::ReturnFromPip);
    }

    #[test]
    fn play_while_the_controller_is_up_does_not_touch_the_player() {
        for state in [Opening, Playing] {
            assert_eq!(play(state, HeldPlayer::Running), PlayAction::Nothing, "{state:?}");
        }
    }

    #[test]
    fn play_after_dismiss_resumes_the_held_player() {
        assert_eq!(play(Closed, HeldPlayer::Paused), PlayAction::ResumeNative);
    }

    #[test]
    fn play_after_a_swipe_opens_a_new_player() {
        assert_eq!(play(Closed, HeldPlayer::None), PlayAction::OpenNative);
        assert!(!step_autoplays(true));
    }

    #[test]
    fn share_failed_or_unsupported_never_open_the_player() {
        for (share, failed, supported) in [(true, false, true), (false, true, true), (false, false, false)] {
            for held in [HeldPlayer::None, HeldPlayer::Paused, HeldPlayer::Running] {
                for state in [Closed, PictureInPicture] {
                    assert_eq!(play_action(state, held, share, failed, supported), PlayAction::Fetch);
                }
            }
        }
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
