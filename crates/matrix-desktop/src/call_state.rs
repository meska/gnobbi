//! The states of a 1:1 voice call as the window sees them: what rings, what runs, what has to be
//! asked of the call service. No SDK, no media, no clock of its own.

use std::collections::HashSet;
use std::time::{Duration, Instant};

pub use matrix_domain::call::{CallError, CallEvent, ShareState};

/// A call nobody else has entered by then ends: the ring lasts 30 s.
const UNANSWERED: Duration = Duration::from_secs(40);
/// How long a share that is over or never started is said.
const SHARE_SAID: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// We called, nobody answered yet.
    Calling,
    /// Answered (by us or by them), no sound yet.
    Connecting,
    Talking {
        secs: u64,
        muted: bool,
        /// Somebody in the call cannot be heard: their SFU is not reached.
        unreachable: bool,
    },
    Failed(CallError),
}

/// Our camera in the running call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Camera {
    #[default]
    Off,
    On,
    /// It could not be used; off.
    Failed,
}

/// Our screen in the running call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Share {
    #[default]
    Off,
    /// The system is asking what to share.
    Picking,
    On,
    /// Cancelled or refused: said for a moment.
    NotStarted,
    /// What was shared is gone: said for a moment.
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// The microphone state wanted.
    Mute(bool),
    /// The camera state wanted.
    Camera(bool),
    /// The other camera of a phone.
    Flip,
    /// Start or stop sharing the screen.
    Share(bool),
    End,
    /// After a failure: call again, or put the bar away.
    Retry,
    Dismiss,
}

/// What the service is asked to do; `id` tells one call from the next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// `ring`: we are the caller.
    Join {
        id: u64,
        room: String,
        ring: bool,
    },
    Mute {
        id: u64,
        muted: bool,
    },
    Camera {
        id: u64,
        on: bool,
    },
    Flip {
        id: u64,
    },
    Share {
        id: u64,
        on: bool,
    },
    Leave {
        id: u64,
    },
    Decline {
        room: String,
        event: String,
    },
}

/// What the service reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    Capable(bool),
    Ring {
        room: String,
        event: String,
        left: Duration,
    },
    RingOver {
        event: String,
    },
    Media {
        id: u64,
        event: CallEvent,
    },
    /// The other side refused our ring.
    Declined {
        id: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming {
    pub room: String,
    pub event: String,
    until: Instant,
}

impl Incoming {
    /// How long it still rings.
    pub fn left(&self, now: Instant) -> Duration {
        self.until.saturating_duration_since(now)
    }
}

#[derive(Debug)]
pub struct Active {
    pub id: u64,
    pub room: String,
    started: Instant,
    connected: bool,
    answering: bool,
    /// LiveKit identities of the others now in the call, and whether there ever was one.
    others: HashSet<String>,
    met: bool,
    since: Option<Instant>,
    muted: bool,
    camera: Camera,
    share: Share,
    /// Until when an ended or missing share is said.
    share_said: Option<Instant>,
    unreachable: bool,
    failed: Option<CallError>,
}

#[derive(Debug, Default)]
pub struct Model {
    /// The server can call (`Update::Capable`).
    pub capable: bool,
    pub call: Option<Active>,
    pub ring: Option<Incoming>,
    ids: u64,
}

impl Model {
    /// A call runs: no other can start or ring.
    pub fn busy(&self) -> bool {
        self.call.as_ref().is_some_and(|c| c.failed.is_none())
    }

    pub fn camera(&self) -> Camera {
        self.call.as_ref().map_or_else(Camera::default, |c| c.camera)
    }

    pub fn share(&self) -> Share {
        self.call.as_ref().map_or_else(Share::default, |c| c.share)
    }

    pub fn phase(&self, now: Instant) -> Option<Phase> {
        let c = self.call.as_ref()?;
        Some(if let Some(error) = c.failed {
            Phase::Failed(error)
        } else if c.since.is_some() || c.unreachable {
            // Never a silent wait: once somebody cannot be heard the bar says it.
            Phase::Talking {
                secs: now.saturating_duration_since(c.since.unwrap_or(c.started)).as_secs(),
                muted: c.muted,
                unreachable: c.unreachable,
            }
        } else if c.answering || c.met {
            Phase::Connecting
        } else {
            Phase::Calling
        })
    }

    fn begin(&mut self, room: String, answering: bool, now: Instant) -> Cmd {
        self.ids += 1;
        let id = self.ids;
        self.call = Some(Active {
            id,
            room: room.clone(),
            started: now,
            connected: false,
            answering,
            others: HashSet::new(),
            met: false,
            since: None,
            muted: false,
            camera: Camera::Off,
            share: Share::Off,
            share_said: None,
            unreachable: false,
            failed: None,
        });
        Cmd::Join {
            id,
            room,
            ring: !answering,
        }
    }

    pub fn start(&mut self, room: String, now: Instant) -> Option<Cmd> {
        (self.capable && !self.busy()).then(|| self.begin(room, false, now))
    }

    /// A ring the push service already rang for: the sync may not have brought it (nor the server's capability) yet.
    pub fn ring_pushed(&mut self, room: String, event: String, now: Instant) {
        if !self.busy() {
            self.ring = Some(Incoming { room, event, until: now + Duration::from_secs(30) });
        }
    }

    pub fn answer(&mut self, now: Instant) -> Option<Cmd> {
        if self.busy() {
            return None;
        }
        let ring = self.ring.take()?;
        Some(self.begin(ring.room, true, now))
    }

    pub fn decline(&mut self) -> Option<Cmd> {
        self.ring.take().map(|r| Cmd::Decline {
            room: r.room,
            event: r.event,
        })
    }

    fn end(&mut self) -> Option<Cmd> {
        self.call.take().map(|c| Cmd::Leave { id: c.id })
    }

    pub fn press(&mut self, press: Press, now: Instant) -> Option<Cmd> {
        match press {
            Press::End => self.end(),
            Press::Mute(muted) => {
                let c = self.call.as_mut()?;
                c.muted = muted;
                Some(Cmd::Mute { id: c.id, muted })
            }
            Press::Camera(on) => {
                let c = self.call.as_mut()?;
                c.camera = if on { Camera::On } else { Camera::Off };
                Some(Cmd::Camera { id: c.id, on })
            }
            Press::Flip => {
                let c = self.call.as_ref().filter(|c| c.camera == Camera::On)?;
                Some(Cmd::Flip { id: c.id })
            }
            Press::Share(on) => {
                // Only somebody there can see it; stopping is always allowed.
                let c = self.call.as_mut().filter(|c| c.failed.is_none() && (!on || c.since.is_some()))?;
                c.share = if on { Share::Picking } else { Share::Off };
                c.share_said = None;
                Some(Cmd::Share { id: c.id, on })
            }
            Press::Retry => {
                let room = self.call.take_if(|c| c.failed.is_some())?.room;
                self.start(room, now)
            }
            Press::Dismiss => {
                self.call.take_if(|c| c.failed.is_some());
                None
            }
        }
    }

    pub fn update(&mut self, update: Update, now: Instant) -> Option<Cmd> {
        match update {
            Update::Capable(capable) => self.capable = capable,
            Update::Ring { room, event, left } => {
                // Busy, or we are calling each other: the running call stays.
                // Not `capable`: the ring may beat the server probe, and is itself proof the server calls.
                if self.busy() {
                    tracing::info!("call ring dropped: a call is running");
                } else {
                    self.ring = Some(Incoming {
                        room,
                        event,
                        until: now + left,
                    });
                }
            }
            Update::RingOver { event } => {
                self.ring.take_if(|r| r.event == event);
            }
            Update::Declined { id } => {
                if self
                    .call
                    .as_ref()
                    .is_some_and(|c| c.id == id && c.others.is_empty())
                {
                    return self.end();
                }
            }
            Update::Media { id, event } => return self.media(id, event, now),
        }
        None
    }

    fn media(&mut self, id: u64, event: CallEvent, now: Instant) -> Option<Cmd> {
        let c = self
            .call
            .as_mut()
            .filter(|c| c.id == id && c.failed.is_none())?;
        match event {
            CallEvent::Connected => c.connected = true,
            CallEvent::Participant {
                identity,
                joined: true,
            } => {
                c.others.insert(identity);
                c.met = true;
            }
            CallEvent::Participant {
                identity,
                joined: false,
            } => {
                c.others.remove(&identity);
                // One to one: the other one gone is the call over.
                if c.met && c.others.is_empty() {
                    return self.end();
                }
            }
            CallEvent::MissingKey { .. } => {}
            CallEvent::Unreachable(unreachable) => c.unreachable = unreachable,
            CallEvent::CameraFailed => c.camera = Camera::Failed,
            // Late news of a share already stopped changes nothing.
            CallEvent::Share(state) if matches!(c.share, Share::Picking | Share::On) => {
                c.share = match state {
                    ShareState::Active => Share::On,
                    ShareState::NotStarted => Share::NotStarted,
                    ShareState::Ended => Share::Ended,
                };
                c.share_said = (state != ShareState::Active).then(|| now + SHARE_SAID);
            }
            CallEvent::Share(_) => {}
            CallEvent::Ended(None) => self.call = None,
            CallEvent::Ended(Some(error)) => {
                c.failed = Some(error);
                (c.share, c.share_said) = (Share::Off, None);
            }
        }
        if let Some(c) = &mut self.call
            && c.connected
            && !c.others.is_empty()
        {
            c.since.get_or_insert(now);
        }
        None
    }

    /// Time passing: an old ring goes away, a call nobody entered ends.
    pub fn tick(&mut self, now: Instant) -> Option<Cmd> {
        self.ring.take_if(|r| now >= r.until);
        if let Some(c) = &mut self.call
            && c.share_said.is_some_and(|until| now >= until)
        {
            (c.share, c.share_said) = (Share::Off, None);
        }
        let lonely = self
            .call
            .as_ref()
            .is_some_and(|c| c.failed.is_none() && !c.met && !c.unreachable && now >= c.started + UNANSWERED);
        if lonely { self.end() } else { None }
    }

    /// When `tick` has something to do next.
    pub fn deadline(&self) -> Option<Instant> {
        let call = self
            .call
            .as_ref()
            .filter(|c| c.failed.is_none() && !c.met && !c.unreachable)
            .map(|c| c.started + UNANSWERED);
        self.ring
            .as_ref()
            .map(|r| r.until)
            .into_iter()
            .chain(call)
            .chain(self.call.as_ref().and_then(|c| c.share_said))
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> (Model, Instant) {
        let now = Instant::now();
        let mut m = Model::default();
        m.update(Update::Capable(true), now);
        (m, now)
    }

    fn media(m: &mut Model, id: u64, event: CallEvent, now: Instant) -> Option<Cmd> {
        m.update(Update::Media { id, event }, now)
    }

    fn other(joined: bool) -> CallEvent {
        CallEvent::Participant {
            identity: "them".into(),
            joined,
        }
    }

    fn ring(m: &mut Model, now: Instant) {
        let left = Duration::from_secs(30);
        m.update(
            Update::Ring {
                room: "!r".into(),
                event: "$e".into(),
                left,
            },
            now,
        );
    }

    /// Opened from the notification: the sync brings the ring before the server probe answers, or the
    /// probe answered from a stale cache. The ring is the proof that the server calls.
    #[test]
    fn a_ring_rings_whatever_the_server_probe_said() {
        for probe in [None, Some(false)] {
            let now = Instant::now();
            let mut m = Model::default();
            if let Some(capable) = probe {
                m.update(Update::Capable(capable), now);
            }
            ring(&mut m, now);
            assert!(m.ring.is_some(), "{probe:?}");
        }
    }

    #[test]
    fn the_camera_is_off_until_pressed_and_after_a_failure() {
        let (mut m, now) = model();
        assert_eq!(m.press(Press::Camera(true), now), None, "no call, no camera");
        m.start("!r".into(), now);
        assert_eq!(m.camera(), Camera::Off);
        assert_eq!(m.press(Press::Camera(true), now), Some(Cmd::Camera { id: 1, on: true }));
        assert_eq!(m.camera(), Camera::On);
        m.update(Update::Media { id: 1, event: CallEvent::CameraFailed }, now);
        assert_eq!(m.camera(), Camera::Failed);
        assert_eq!(m.press(Press::Camera(true), now), Some(Cmd::Camera { id: 1, on: true }));
        assert_eq!(m.press(Press::Flip, now), Some(Cmd::Flip { id: 1 }));
        assert_eq!(m.press(Press::Camera(false), now), Some(Cmd::Camera { id: 1, on: false }));
        assert_eq!(m.press(Press::Flip, now), None, "camera off, nothing to switch");
        assert_eq!(m.camera(), Camera::Off);
    }

    #[test]
    fn the_screen_is_shared_only_while_talking() {
        let (mut m, t) = model();
        assert_eq!(m.press(Press::Share(true), t), None, "no call");
        m.start("!r".into(), t);
        assert_eq!(m.press(Press::Share(true), t), None, "nobody there yet");
        media(&mut m, 1, CallEvent::Connected, t);
        media(&mut m, 1, other(true), t);
        m.press(Press::Camera(true), t);
        assert_eq!(m.press(Press::Share(true), t), Some(Cmd::Share { id: 1, on: true }));
        assert_eq!((m.share(), m.camera()), (Share::Picking, Camera::On));
        media(&mut m, 1, CallEvent::Share(ShareState::Active), t);
        assert_eq!(m.share(), Share::On);
        assert_eq!(m.press(Press::Share(false), t), Some(Cmd::Share { id: 1, on: false }));
        assert_eq!((m.share(), m.camera()), (Share::Off, Camera::On));
        media(&mut m, 1, CallEvent::Share(ShareState::Active), t);
        assert_eq!(m.share(), Share::Off, "late news of a share already stopped");
    }

    #[test]
    fn a_share_that_never_started_or_ended_is_said_and_then_forgotten() {
        for (state, shown) in [(ShareState::NotStarted, Share::NotStarted), (ShareState::Ended, Share::Ended)] {
            let (mut m, t) = model();
            m.start("!r".into(), t);
            media(&mut m, 1, CallEvent::Connected, t);
            media(&mut m, 1, other(true), t);
            m.press(Press::Share(true), t);
            media(&mut m, 1, CallEvent::Share(state), t);
            assert_eq!(m.share(), shown);
            assert_eq!(m.deadline(), Some(t + SHARE_SAID));
            m.tick(t + SHARE_SAID);
            assert_eq!((m.share(), m.deadline()), (Share::Off, None));
        }
    }

    #[test]
    fn the_end_of_the_call_ends_the_share() {
        let (mut m, t) = model();
        m.start("!r".into(), t);
        media(&mut m, 1, CallEvent::Connected, t);
        media(&mut m, 1, other(true), t);
        m.press(Press::Share(true), t);
        media(&mut m, 1, CallEvent::Ended(Some(CallError::Media)), t);
        assert_eq!(m.share(), Share::Off, "failed");
        m.press(Press::Retry, t);
        assert_eq!(m.share(), Share::Off);
        assert_eq!(m.press(Press::Share(true), t), None);
    }

    #[test]
    fn outgoing_goes_calling_connecting_talking_and_counts_from_there() {
        let (mut m, t) = model();
        assert_eq!(
            m.start("!r".into(), t),
            Some(Cmd::Join {
                id: 1,
                room: "!r".into(),
                ring: true
            })
        );
        assert_eq!(m.phase(t), Some(Phase::Calling));
        media(&mut m, 1, CallEvent::Connected, t);
        assert_eq!(
            m.phase(t),
            Some(Phase::Calling),
            "alone on the SFU is not talking"
        );
        let joined = t + Duration::from_secs(5);
        media(&mut m, 1, other(true), joined);
        assert_eq!(
            m.phase(joined + Duration::from_secs(7)),
            Some(Phase::Talking {
                secs: 7,
                muted: false,
            unreachable: false
            })
        );
        assert_eq!(
            m.press(Press::Mute(true), joined),
            Some(Cmd::Mute { id: 1, muted: true })
        );
        assert_eq!(
            m.phase(joined),
            Some(Phase::Talking {
                secs: 0,
                muted: true,
            unreachable: false
            })
        );
    }

    #[test]
    fn the_other_first_on_the_sfu_is_connecting_then_talking() {
        let (mut m, t) = model();
        m.start("!r".into(), t);
        media(&mut m, 1, other(true), t);
        assert_eq!(m.phase(t), Some(Phase::Connecting));
        media(&mut m, 1, CallEvent::Connected, t);
        assert!(matches!(m.phase(t), Some(Phase::Talking { .. })));
    }

    #[test]
    fn the_other_leaving_ends_the_call() {
        let (mut m, t) = model();
        m.start("!r".into(), t);
        media(&mut m, 1, CallEvent::Connected, t);
        media(&mut m, 1, other(true), t);
        assert_eq!(
            media(&mut m, 1, other(false), t),
            Some(Cmd::Leave { id: 1 })
        );
        assert_eq!(m.phase(t), None);
    }

    #[test]
    fn a_failure_stays_until_retried_or_dismissed() {
        let (mut m, t) = model();
        m.start("!r".into(), t);
        media(&mut m, 1, CallEvent::Ended(Some(CallError::Token)), t);
        assert_eq!(m.phase(t), Some(Phase::Failed(CallError::Token)));
        assert!(!m.busy(), "the button comes back");
        assert_eq!(
            m.press(Press::Retry, t),
            Some(Cmd::Join {
                id: 2,
                room: "!r".into(),
                ring: true
            })
        );
        media(&mut m, 1, CallEvent::Ended(None), t);
        assert_eq!(
            m.phase(t),
            Some(Phase::Calling),
            "news of the old call changes nothing"
        );
        media(&mut m, 2, CallEvent::Ended(Some(CallError::Media)), t);
        assert_eq!(m.press(Press::Dismiss, t), None);
        assert_eq!(m.phase(t), None);
    }

    #[test]
    fn somebody_out_of_reach_is_said_and_never_hung_up_on_silently() {
        let (mut m, t) = model();
        m.start("!r".into(), t);
        media(&mut m, 1, CallEvent::Connected, t);
        media(&mut m, 1, CallEvent::Unreachable(true), t);
        let later = t + UNANSWERED;
        assert_eq!(m.tick(later), None, "the line stays until the user hangs up");
        assert!(matches!(m.phase(later), Some(Phase::Talking { unreachable: true, .. })));
        media(&mut m, 1, CallEvent::Unreachable(false), later);
        assert_eq!(m.phase(later), Some(Phase::Calling), "the warning goes away");
    }

    #[test]
    fn a_clean_end_takes_the_bar_away() {
        let (mut m, t) = model();
        m.start("!r".into(), t);
        media(&mut m, 1, CallEvent::Ended(None), t);
        assert_eq!(m.phase(t), None);
    }

    #[test]
    fn a_pushed_ring_is_answered_before_the_server_is_known() {
        let (mut m, t) = (Model::default(), Instant::now());
        m.ring_pushed("!r".into(), "$e".into(), t);
        assert_eq!(m.answer(t), Some(Cmd::Join { id: 1, room: "!r".into(), ring: false }));
        m.ring_pushed("!q".into(), "$f".into(), t);
        assert!(m.ring.is_none(), "busy");
    }

    #[test]
    fn a_ring_is_answered_or_declined() {
        let (mut m, t) = model();
        ring(&mut m, t);
        assert_eq!(
            m.answer(t),
            Some(Cmd::Join {
                id: 1,
                room: "!r".into(),
                ring: false
            })
        );
        assert_eq!(
            (m.phase(t), m.ring.is_some()),
            (Some(Phase::Connecting), false)
        );
        m.press(Press::End, t);
        ring(&mut m, t);
        assert_eq!(
            m.decline(),
            Some(Cmd::Decline {
                room: "!r".into(),
                event: "$e".into()
            })
        );
        assert_eq!((m.phase(t), m.ring.is_some()), (None, false));
    }

    #[test]
    fn a_ring_ends_with_its_time_or_when_the_service_says_so() {
        let (mut m, t) = model();
        ring(&mut m, t);
        m.update(
            Update::RingOver {
                event: "$other".into(),
            },
            t,
        );
        assert!(m.ring.is_some());
        m.update(Update::RingOver { event: "$e".into() }, t);
        assert!(m.ring.is_none());
        ring(&mut m, t);
        assert_eq!(m.deadline(), Some(t + Duration::from_secs(30)));
        m.tick(t + Duration::from_secs(30));
        assert!(m.ring.is_none());
    }

    #[test]
    fn no_second_call_and_no_call_on_a_server_that_cannot() {
        let (mut m, t) = model();
        m.start("!r".into(), t);
        ring(&mut m, t);
        assert!(m.ring.is_none(), "busy: nothing rings");
        assert_eq!(m.start("!q".into(), t), None);
        let mut none = Model::default();
        assert_eq!(none.start("!r".into(), t), None);
    }

    #[test]
    fn declined_or_unanswered_ends_our_call() {
        let (mut m, t) = model();
        m.start("!r".into(), t);
        assert_eq!(
            m.update(Update::Declined { id: 1 }, t),
            Some(Cmd::Leave { id: 1 })
        );
        m.start("!r".into(), t);
        assert_eq!(m.tick(t + UNANSWERED - Duration::from_secs(1)), None);
        assert_eq!(m.tick(t + UNANSWERED), Some(Cmd::Leave { id: 2 }));
        m.start("!r".into(), t);
        media(&mut m, 3, other(true), t);
        assert_eq!(
            m.update(Update::Declined { id: 3 }, t),
            None,
            "they are already here"
        );
        assert_eq!(m.tick(t + UNANSWERED * 2), None);
    }
}
