//! The states of a 1:1 voice call as the window sees them: what rings, what runs, what has to be
//! asked of the call service. No SDK, no media, no clock of its own.

use std::collections::HashSet;
use std::time::{Duration, Instant};

pub use matrix_domain::call::{CallError, CallEvent};
use matrix_domain::notifications::PreviewContent;
pub use matrix_engine::push::CallFilter;

/// A call nobody else has entered by then ends: the ring lasts 30 s.
const UNANSWERED: Duration = Duration::from_secs(40);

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// The microphone state wanted.
    Mute(bool),
    /// The camera state wanted.
    Camera(bool),
    /// The other camera of a phone.
    Flip,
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
        contact: bool,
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
    unreachable: bool,
    failed: Option<CallError>,
}

#[derive(Debug, Default)]
pub struct Model {
    /// The server can call (`Update::Capable`).
    pub capable: bool,
    pub call: Option<Active>,
    pub ring: Option<Incoming>,
    /// «Receive calls» and «Calls from», as the settings have them now.
    pub filter: CallFilter,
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

    /// A call notification of the sync that must not alert.
    pub fn silences(&self, content: &PreviewContent) -> bool {
        matches!(content, PreviewContent::Call { contact } if !self.filter.allows(*contact))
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
            Update::Ring { room, event, left, contact } => {
                // Busy, or we are calling each other: the running call stays.
                if self.capable && !self.busy() && self.filter.allows(contact) {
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
            CallEvent::MissingKey { .. } | CallEvent::Speaking(_) | CallEvent::Muted { .. } => {}
            CallEvent::Unreachable(unreachable) => c.unreachable = unreachable,
            CallEvent::CameraFailed => c.camera = Camera::Failed,
            CallEvent::Ended(None) => self.call = None,
            CallEvent::Ended(Some(error)) => c.failed = Some(error),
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

    #[test]
    fn the_filter_decides_who_rings_and_who_alerts() {
        let update = |contact| Update::Ring { room: "!r".into(), event: "$e".into(), left: Duration::from_secs(30), contact };
        for (receive, contacts_only, contact, rings) in [
            (true, false, false, true),
            (true, true, true, true),
            (true, true, false, false),
            (false, false, true, false),
        ] {
            let (mut m, t) = model();
            m.filter = CallFilter { receive, contacts_only };
            m.update(update(contact), t);
            assert_eq!(m.ring.is_some(), rings, "{receive} {contacts_only} {contact}");
            assert_eq!(m.silences(&PreviewContent::Call { contact }), !rings, "{receive} {contacts_only} {contact}");
            assert!(!m.silences(&PreviewContent::Image));
        }
    }

    fn ring(m: &mut Model, now: Instant) {
        let left = Duration::from_secs(30);
        m.update(
            Update::Ring {
                room: "!r".into(),
                event: "$e".into(),
                left,
                contact: false,
            },
            now,
        );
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
        ring(&mut none, t);
        assert!(none.ring.is_none());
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
