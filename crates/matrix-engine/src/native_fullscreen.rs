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
            (Opening | Playing | PictureInPicture, Dismissed(time)) => {
                let time = if time.is_finite() && time >= 0.0 { time } else { 0.0 };
                (Closed, Outcome::Seek(time))
            }
            _ => (self, Outcome::None),
        }
    }
}
