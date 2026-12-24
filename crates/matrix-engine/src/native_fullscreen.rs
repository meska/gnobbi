//! Platform-independent lifecycle; native AVKit owns video orientation and aspect.

/// The native controller offers no Picture in Picture: the in-app viewer is the one player the user returns to.
pub const ALLOWS_PIP: bool = false;

/// One player at a time: while the native controller is up (or Picture in Picture holds the player) the viewer neither draws nor commands it.
pub fn viewer_drives_player(state: NativeFullscreenState) -> bool { state == NativeFullscreenState::Closed }

/// Where the viewer goes on after the native controller closes at `time`: a clip closed on its last frame starts over on the next Play.
pub fn resume_position(time: f64, duration: f64) -> f64 {
    if duration > 0.0 && time >= duration - 0.25 { 0.0 } else { time }
}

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
