//! The states of a voice call, of two or of a group, as the window sees them: what rings, what runs, what has to be
//! asked of the call service. No SDK, no media, no clock of its own.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub use matrix_domain::call::{CallError, CallEvent, Participant, ShareState, TestFailure};
use matrix_domain::notifications::PreviewContent;
pub use matrix_engine::push::CallFilter;

/// A call nobody else has entered by then ends: the ring lasts 30 s.
pub(crate) const UNANSWERED: Duration = Duration::from_secs(40);
/// Signalling, media and (answering) the other one: longer than that and the call is given up.
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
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

/// Where the sound of the call comes out, as the system says it. Desktops never say: there is no button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Earpiece,
    Speaker,
    /// Wired or Bluetooth headset, car, hearing aid.
    External,
}

/// Who decides between earpiece and loudspeaker: the user's button, else the kind of call, and a headset before both.
/// `apply(true)` forces the loudspeaker, `apply(false)` leaves the system's own route (headset, else earpiece).
pub struct SpeakerRoute<F: FnMut(bool)> {
    apply: F,
    choice: Option<bool>,
    seen: Option<Output>,
    asked: Option<bool>,
    video: bool,
}

impl<F: FnMut(bool)> SpeakerRoute<F> {
    pub fn new(apply: F) -> Self {
        Self { apply, choice: None, seen: None, asked: None, video: false }
    }

    /// The button.
    pub fn press(&mut self, on: bool) {
        self.choice = Some(on);
        self.ask(on);
    }

    /// The system may have lost what was asked: ask again, now.
    pub fn reapply(&mut self) {
        if let Some(on) = self.asked {
            (self.apply)(on);
        }
    }

    /// `observed`: where the sound comes out now; `video`: there is a picture. The output when it changed.
    /// The system is asked only when what we want changes, so a route chosen in its own picker stays.
    pub fn step(&mut self, observed: Output, video: bool) -> Option<Output> {
        // Once a video call, it stays one: a camera switched off must not move the sound to the ear.
        self.video |= video;
        let changed = self.seen.replace(observed) != Some(observed);
        // A headset that comes wins over what was chosen before it.
        if changed && observed == Output::External {
            self.choice = None;
        }
        let wanted = self.choice.unwrap_or(self.video && observed != Output::External);
        if self.asked != Some(wanted) {
            self.ask(wanted);
        }
        changed.then_some(observed)
    }

    fn ask(&mut self, on: bool) {
        self.asked = Some(on);
        (self.apply)(on);
    }
}

/// The end of the call: the loudspeaker is no longer forced.
impl<F: FnMut(bool)> Drop for SpeakerRoute<F> {
    fn drop(&mut self) {
        (self.apply)(false);
    }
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
    /// The loudspeaker wanted.
    Speaker(bool),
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
    Speaker {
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
    /// Keep telling who is in the calls of these rooms, and only of these.
    Watch {
        rooms: Vec<String>,
    },
    /// The call test of Settings.
    Test,
    /// The sound settings changed: they come with the command.
    Audio,
}

/// What the service reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    Capable(bool),
    Ring {
        room: String,
        event: String,
        left: Duration,
        /// Who calls, and whether the room has more than the two of us.
        caller: String,
        group: bool,
    },
    RingOver {
        event: String,
    },
    Media {
        id: u64,
        event: CallEvent,
    },
    /// Where the sound of the call comes out (phones only).
    Route {
        id: u64,
        output: Output,
    },
    /// The other side refused our ring.
    Declined {
        id: u64,
    },
    /// The room of this call has more than the two of us.
    Group {
        id: u64,
    },
    /// Who is in the call of a watched room, and whether its power levels let us in.
    Room {
        room: String,
        allowed: bool,
        people: Vec<Participant>,
    },
    Tested(Result<(), TestFailure>),
}

/// The call test of Settings, as far as it got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerTest {
    Running,
    Done(Result<(), TestFailure>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming {
    pub room: String,
    pub event: String,
    /// Empty when only the push service told of it.
    pub caller: String,
    pub group: bool,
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
    /// Who rang, while the room list may not be there yet; empty for our own call.
    pub caller: String,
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
    group: bool,
    /// Phones only.
    output: Option<Output>,
    /// LiveKit identities: who speaks now (ours included), and who of the others is muted.
    speaking: HashSet<String>,
    silent: HashSet<String>,
}

impl Active {
    /// More than the two of us: it goes on whoever leaves.
    pub fn group(&self) -> bool {
        self.group
    }
}

/// When a call still on its way is given up: our media not connected, or (answering) nobody there.
fn connect_by(c: &Active) -> Option<Instant> {
    (c.failed.is_none() && c.since.is_none() && !c.unreachable && (!c.connected || c.answering))
        .then(|| c.started + CONNECT_LIMIT)
}

/// Who is in the call of a watched room.
#[derive(Debug, Default)]
pub struct RoomCall {
    pub allowed: bool,
    pub people: Vec<Participant>,
}

/// One person of a call, whatever the number of their devices in it.
#[derive(Debug)]
pub struct Seat<'a> {
    pub user_id: &'a str,
    pub name: &'a str,
    pub avatar: Option<&'a str>,
    pub speaking: bool,
    pub muted: bool,
}

#[derive(Debug, Default)]
pub struct Model {
    /// The server can call (`Update::Capable`).
    pub capable: bool,
    pub call: Option<Active>,
    pub ring: Option<Incoming>,
    /// «Receive calls», as the settings have it now.
    pub filter: CallFilter,
    /// The watched rooms that told something.
    pub rooms: HashMap<String, RoomCall>,
    watched: Vec<String>,
    pub test: Option<ServerTest>,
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

    /// Whether the loudspeaker is on; `None`: nothing to choose (a desktop, no call, or not known yet).
    pub fn speaker(&self) -> Option<bool> {
        self.call.as_ref()?.output.map(|o| o == Output::Speaker)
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
        } else if c.answering || c.met || c.group {
            Phase::Connecting
        } else {
            Phase::Calling
        })
    }

    fn begin(&mut self, room: String, answering: bool, now: Instant) -> Cmd {
        self.ids += 1;
        let id = self.ids;
        // Entering the call is the answer to its ring.
        let caller = self.ring.take_if(|r| r.room == room).map(|r| r.caller).unwrap_or_default();
        self.call = Some(Active {
            id,
            room: room.clone(),
            caller,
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
            group: false,
            output: None,
            speaking: HashSet::new(),
            silent: HashSet::new(),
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

    /// The call of `room` (`None`: the one ringing) cannot begin: the bar says why.
    pub fn refuse(&mut self, room: Option<&str>, error: CallError, now: Instant) {
        let Some(room) = room.map(str::to_owned).or_else(|| self.ring.as_ref().map(|r| r.room.clone())) else {
            return;
        };
        if self.busy() {
            return;
        }
        self.begin(room, false, now); // the join it asks for is dropped
        if let Some(c) = &mut self.call {
            c.failed = Some(error);
        }
    }

    /// The rooms whose calls are on screen; a command only when they change.
    /// The service was replaced: the watches and a running test ended with the old one. So did a call it never
    /// said the end of: that one is said to have failed.
    pub fn service_restarted(&mut self) {
        if let Some(c) = self.call.as_mut().filter(|c| c.failed.is_none()) {
            c.failed = Some(CallError::Media);
            (c.share, c.share_said) = (Share::Off, None);
        }
        self.watched.clear();
        self.rooms.clear();
        self.test.take_if(|t| *t == ServerTest::Running);
    }

    pub fn watch(&mut self, rooms: Vec<String>) -> Option<Cmd> {
        if !self.capable || rooms == self.watched {
            return None;
        }
        self.rooms.retain(|room, _| rooms.contains(room));
        self.watched.clone_from(&rooms);
        Some(Cmd::Watch { rooms })
    }

    /// The people in the call of `room`, one each. `own_device`: with this device (the call we are in); without it for a
    /// call we are out of, where our leave may still be on its way.
    pub fn seats(&self, room: &str, own_device: bool) -> Vec<Seat<'_>> {
        let call = self.call.as_ref().filter(|c| c.room == room && c.failed.is_none());
        let mut seats: Vec<Seat> = Vec::new();
        for p in self.rooms.get(room).into_iter().flat_map(|r| &r.people).filter(|p| own_device || !p.own) {
            let speaking = call.is_some_and(|c| c.speaking.contains(&p.identity));
            let muted = call.is_some_and(|c| if p.own { c.muted } else { c.silent.contains(&p.identity) });
            match seats.iter_mut().find(|s| s.user_id == p.user_id) {
                // Muted only when every device of theirs is.
                Some(seat) => (seat.speaking, seat.muted) = (seat.speaking || speaking, seat.muted && muted),
                None => seats.push(Seat { user_id: &p.user_id, name: &p.name, avatar: p.avatar.as_deref(), speaking, muted }),
            }
        }
        seats
    }

    /// A call notification of the sync that must not alert.
    pub fn silences(&self, content: &PreviewContent) -> bool {
        matches!(content, PreviewContent::Call) && !self.filter.receive
    }

    /// A ring the push service already rang for: the sync may not have brought it (nor the server's capability) yet.
    pub fn ring_pushed(&mut self, room: String, event: String, caller: String, now: Instant) {
        if !self.busy() {
            self.ring = Some(Incoming { room, event, caller, group: false, until: now + Duration::from_secs(30) });
        }
    }

    pub fn answer(&mut self, now: Instant) -> Option<Cmd> {
        if self.busy() {
            return None;
        }
        let room = self.ring.as_ref()?.room.clone();
        Some(self.begin(room, true, now))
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
            // The button changes when the system says so (`Update::Route`).
            Press::Speaker(on) => self.call.as_ref().map(|c| Cmd::Speaker { id: c.id, on }),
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

    /// Refused while one runs, or during a call.
    pub fn start_test(&mut self) -> Option<Cmd> {
        if self.busy() || self.test == Some(ServerTest::Running) {
            return None;
        }
        self.test = Some(ServerTest::Running);
        Some(Cmd::Test)
    }

    pub fn update(&mut self, update: Update, now: Instant) -> Option<Cmd> {
        match update {
            Update::Tested(result) => self.test = Some(ServerTest::Done(result)),
            Update::Capable(capable) => self.capable = capable,
            Update::Ring { room, event, left, caller, group } => {
                // Busy, or we are calling each other: the running call stays.
                // Not `capable`: the ring may beat the server probe, and is itself proof the server calls.
                if self.busy() {
                    tracing::info!("call ring dropped: a call is running");
                } else if !self.filter.receive {
                    tracing::info!("call ring dropped: the settings do not let it ring");
                } else {
                    self.ring = Some(Incoming {
                        room,
                        event,
                        caller,
                        group,
                        until: now + left,
                    });
                }
            }
            Update::RingOver { event } => {
                self.ring.take_if(|r| r.event == event);
            }
            Update::Route { id, output } => {
                if let Some(c) = self.call.as_mut().filter(|c| c.id == id) {
                    c.output = Some(output);
                }
            }
            Update::Declined { id } => {
                if self
                    .call
                    .as_ref()
                    .is_some_and(|c| c.id == id && !c.group && c.others.is_empty())
                {
                    return self.end();
                }
            }
            Update::Media { id, event } => return self.media(id, event, now),
            Update::Group { id } => {
                if let Some(c) = self.call.as_mut().filter(|c| c.id == id) {
                    c.group = true;
                }
            }
            Update::Room { room, allowed, people } => {
                // Late news of a room no longer watched is dropped.
                if self.watched.contains(&room) {
                    self.rooms.insert(room, RoomCall { allowed, people });
                }
            }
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
                if !c.group && c.met && c.others.is_empty() {
                    return self.end();
                }
            }
            CallEvent::MissingKey { .. } => {}
            CallEvent::Speaking(who) => c.speaking = who.into_iter().collect(),
            CallEvent::Muted { identity, muted: true } => {
                c.silent.insert(identity);
            }
            CallEvent::Muted { identity, muted: false } => {
                c.silent.remove(&identity);
            }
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
            && (c.group || !c.others.is_empty())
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
        if let Some(c) = &mut self.call
            && connect_by(c).is_some_and(|by| now >= by)
        {
            tracing::warn!(stage = matrix_domain::call::stage(), answering = c.answering, "call not connected in time");
            c.failed = Some(CallError::Timeout);
            return Some(Cmd::Leave { id: c.id });
        }
        let lonely = self
            .call
            .as_ref()
            .is_some_and(|c| c.failed.is_none() && !c.group && !c.met && !c.unreachable && now >= c.started + UNANSWERED);
        if lonely { self.end() } else { None }
    }

    /// When `tick` has something to do next.
    pub fn deadline(&self) -> Option<Instant> {
        let call = self
            .call
            .as_ref()
            .filter(|c| c.failed.is_none() && !c.group && !c.met && !c.unreachable)
            .map(|c| c.started + UNANSWERED);
        self.ring
            .as_ref()
            .map(|r| r.until)
            .into_iter()
            .chain(call)
            .chain(self.call.as_ref().and_then(connect_by))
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

    #[test]
    fn the_filter_decides_whether_a_call_rings_and_alerts() {
        let update = Update::Ring { room: "!r".into(), event: "$e".into(), left: Duration::from_secs(30), caller: "Anna".into(), group: false };
        for receive in [true, false] {
            let (mut m, t) = model();
            m.filter = CallFilter { receive };
            m.update(update.clone(), t);
            assert_eq!(m.ring.is_some(), receive);
            assert_eq!(m.silences(&PreviewContent::Call), !receive);
            assert!(!m.silences(&PreviewContent::Image));
        }
    }

    fn who(user: &str, identity: &str, own: bool) -> Participant {
        Participant { user_id: user.into(), name: user.into(), avatar: None, identity: identity.into(), own }
    }

    #[test]
    fn a_group_call_goes_on_when_others_leave_or_nobody_comes() {
        let (mut m, t) = model();
        m.start("!g".into(), t);
        m.update(Update::Group { id: 1 }, t);
        assert_eq!(m.phase(t), Some(Phase::Connecting));
        media(&mut m, 1, CallEvent::Connected, t);
        assert!(matches!(m.phase(t), Some(Phase::Talking { .. })), "alone in a group call is in it");
        assert_eq!(m.tick(t + UNANSWERED), None);
        assert_eq!(m.deadline(), None);
        media(&mut m, 1, other(true), t);
        assert_eq!(media(&mut m, 1, other(false), t), None);
        assert_eq!(m.update(Update::Declined { id: 1 }, t), None, "one refusal ends nothing");
        assert_eq!(m.press(Press::End, t), Some(Cmd::Leave { id: 1 }));
    }

    #[test]
    fn entering_the_ringing_room_stops_its_ring() {
        let (mut m, t) = model();
        ring(&mut m, t);
        m.start("!r".into(), t);
        assert!(m.ring.is_none());
    }

    #[test]
    fn one_seat_per_person_with_who_speaks_and_who_is_muted() {
        let (mut m, t) = model();
        assert_eq!(m.watch(vec!["!g".into()]), Some(Cmd::Watch { rooms: vec!["!g".into()] }));
        assert_eq!(m.watch(vec!["!g".into()]), None, "asked once");
        let people = vec![who("@me", "me1", true), who("@a", "a1", false), who("@a", "a2", false), who("@b", "b1", false)];
        m.update(Update::Room { room: "!g".into(), allowed: true, people }, t);
        let seats = |m: &Model, own| m.seats("!g", own).iter().map(|s| (s.user_id.to_owned(), s.speaking, s.muted)).collect::<Vec<_>>();
        let quiet = |u: &'static str| (u.to_owned(), false, false);
        assert_eq!(seats(&m, false), [quiet("@a"), quiet("@b")], "out of it: without this device");
        m.start("!g".into(), t);
        media(&mut m, 1, CallEvent::Speaking(vec!["a2".into()]), t);
        media(&mut m, 1, CallEvent::Muted { identity: "a1".into(), muted: true }, t);
        media(&mut m, 1, CallEvent::Muted { identity: "b1".into(), muted: true }, t);
        m.press(Press::Mute(true), t);
        assert_eq!(seats(&m, true), [("@me".into(), false, true), ("@a".into(), true, false), ("@b".into(), false, true)]);
        media(&mut m, 1, CallEvent::Muted { identity: "b1".into(), muted: false }, t);
        assert!(!seats(&m, true)[2].2);
        assert_eq!(m.watch(vec![]), Some(Cmd::Watch { rooms: vec![] }));
        assert!(m.seats("!g", true).is_empty());
    }

    /// A new service knows nothing of the old one: its watches are asked again, the ring can still be answered.
    #[test]
    fn a_restarted_service_is_asked_again() {
        let (mut m, t) = (Model::default(), Instant::now());
        m.capable = true;
        m.watch(vec!["!g".into()]);
        ring(&mut m, t);
        m.start("!g".into(), t);
        m.test = Some(ServerTest::Running);
        ring(&mut m, t); // dropped: busy
        m.ring_pushed("!r".into(), "$e".into(), String::new(), t);
        m.service_restarted();
        assert_eq!(m.phase(t), Some(Phase::Failed(CallError::Media)), "the call is not dropped without a word");
        assert!(!m.busy() && m.test.is_none() && m.ring.is_some());
        assert_eq!(m.watch(vec!["!g".into()]), Some(Cmd::Watch { rooms: vec!["!g".into()] }));
    }

    fn ring(m: &mut Model, now: Instant) {
        let left = Duration::from_secs(30);
        m.update(
            Update::Ring {
                room: "!r".into(),
                event: "$e".into(),
                left,
                caller: "Anna".into(),
                group: false,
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

    /// A router and what it asked of the system.
    fn router() -> (SpeakerRoute<impl FnMut(bool)>, std::rc::Rc<std::cell::RefCell<Vec<bool>>>) {
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = asked.clone();
        (SpeakerRoute::new(move |on| log.borrow_mut().push(on)), asked)
    }

    #[test]
    fn a_voice_call_starts_on_the_earpiece_and_a_video_call_on_the_speaker() {
        use Output::*;
        let (mut r, asked) = router();
        assert_eq!(r.step(Earpiece, false), Some(Earpiece));
        assert_eq!(*asked.borrow(), [false]);
        let (mut r, asked) = router();
        r.step(Earpiece, true);
        assert_eq!(*asked.borrow(), [true]);
        assert_eq!(r.step(Speaker, true), Some(Speaker));
        assert_eq!(r.step(Speaker, false), None, "a camera switched off keeps the speaker");
        assert_eq!(*asked.borrow(), [true]);
    }

    #[test]
    fn a_headset_keeps_the_sound_unless_the_user_chooses_the_speaker() {
        use Output::*;
        let (mut r, asked) = router();
        r.step(External, true);
        assert_eq!(*asked.borrow(), [false], "not even a video takes it");
        r.press(true);
        r.step(Speaker, true);
        r.press(false);
        r.step(External, true);
        assert_eq!(*asked.borrow(), [false, true, false]);
    }

    #[test]
    fn the_users_choice_holds_against_the_default() {
        use Output::*;
        let (mut r, asked) = router();
        r.step(Earpiece, false);
        r.press(true);
        r.step(Speaker, false);
        r.step(Speaker, true);
        assert_eq!(*asked.borrow(), [false, true]);
        r.press(false);
        r.step(Earpiece, true);
        assert_eq!(*asked.borrow(), [false, true, false], "a video does not undo the choice");
    }

    #[test]
    fn changes_of_the_system_route_are_followed() {
        use Output::*;
        let (mut r, asked) = router();
        r.step(Earpiece, true);
        r.step(Speaker, true);
        // Chosen in the system's own picker: told to the window, not fought.
        assert_eq!(r.step(Earpiece, true), Some(Earpiece));
        assert_eq!(*asked.borrow(), [true]);
        r.press(true);
        r.step(Speaker, true);
        // A headset plugged in wins over an earlier choice, and unplugged gives the video its speaker back.
        assert_eq!(r.step(External, true), Some(External));
        assert_eq!(r.step(Earpiece, true), Some(Earpiece));
        assert_eq!(*asked.borrow(), [true, true, false, true]);
        r.reapply();
        assert_eq!(*asked.borrow(), [true, true, false, true, true], "asked again at once after the system was reconfigured");
        r.step(Earpiece, true);
        assert_eq!(asked.borrow().len(), 5);
    }

    #[test]
    fn the_end_of_the_call_gives_the_route_back() {
        let (mut r, asked) = router();
        r.step(Output::Earpiece, true);
        drop(r);
        assert_eq!(*asked.borrow(), [true, false]);
    }

    #[test]
    fn the_button_follows_the_route_and_asks_the_service() {
        let (mut m, t) = model();
        m.capable = true;
        m.start("!r".into(), t);
        assert_eq!(m.speaker(), None, "a desktop never tells a route");
        m.update(Update::Route { id: 1, output: Output::Earpiece }, t);
        assert_eq!(m.speaker(), Some(false));
        assert_eq!(m.press(Press::Speaker(true), t), Some(Cmd::Speaker { id: 1, on: true }));
        assert_eq!(m.speaker(), Some(false), "only the system says it is on");
        m.update(Update::Route { id: 1, output: Output::Speaker }, t);
        assert_eq!(m.speaker(), Some(true));
        m.update(Update::Route { id: 9, output: Output::External }, t);
        assert_eq!(m.speaker(), Some(true), "news of another call");
        m.press(Press::End, t);
        assert_eq!(m.speaker(), None);
    }

    #[test]
    fn a_call_refused_before_it_begins_shows_why() {
        let (mut m, t) = model();
        m.refuse(Some("!r"), CallError::MicrophoneDenied, t);
        assert_eq!(m.phase(t), Some(Phase::Failed(CallError::MicrophoneDenied)));
        assert!(!m.busy(), "the button comes back");

        let ring = Update::Ring { room: "!a".into(), event: "$e".into(), left: Duration::from_secs(30), caller: String::new(), group: false };
        m.update(ring, t);
        m.refuse(None, CallError::MicrophoneDenied, t);
        assert_eq!(m.phase(t), Some(Phase::Failed(CallError::MicrophoneDenied)), "answering");
        assert_eq!(m.call.as_ref().map(|c| c.room.as_str()), Some("!a"));
        assert!(m.ring.is_none(), "the card gives way to the bar");

        let (mut m, t) = model();
        m.start("!r".into(), t);
        m.refuse(Some("!b"), CallError::MicrophoneDenied, t);
        assert_eq!(m.phase(t), Some(Phase::Calling), "a running call stays");
        assert_eq!(m.call.as_ref().map(|c| c.room.as_str()), Some("!r"));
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
        m.ring_pushed("!r".into(), "$e".into(), String::new(), t);
        assert_eq!(m.answer(t), Some(Cmd::Join { id: 1, room: "!r".into(), ring: false }));
        m.ring_pushed("!q".into(), "$f".into(), String::new(), t);
        assert!(m.ring.is_none(), "busy");
    }

    /// The call bar names who rang before the room list is there.
    #[test]
    fn an_answered_call_keeps_the_name_of_who_rang() {
        let (mut m, t) = (Model::default(), Instant::now());
        m.ring_pushed("!r".into(), "$e".into(), "Anna".into(), t);
        m.answer(t);
        assert_eq!(m.call.as_ref().map(|c| c.caller.as_str()), Some("Anna"), "pushed");
        let (mut m, t) = model();
        ring(&mut m, t);
        let caller = m.ring.as_ref().map(|r| r.caller.clone()).unwrap();
        assert!(!caller.is_empty());
        m.answer(t);
        assert_eq!(m.call.as_ref().map(|c| c.caller.clone()), Some(caller), "rung by the sync");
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
    fn a_call_that_does_not_connect_is_given_up_with_an_error() {
        let late = |m: &mut Model, t: Instant| {
            assert_eq!(m.deadline(), Some(t + CONNECT_LIMIT));
            assert_eq!(m.tick(t + CONNECT_LIMIT - Duration::from_secs(1)), None);
            assert_eq!(m.tick(t + CONNECT_LIMIT), Some(Cmd::Leave { id: 1 }));
            assert_eq!(m.phase(t + CONNECT_LIMIT), Some(Phase::Failed(CallError::Timeout)));
            assert!(!m.busy());
            // What arrives afterwards changes nothing.
            media(m, 1, CallEvent::Connected, t + CONNECT_LIMIT);
            media(m, 1, other(true), t + CONNECT_LIMIT);
            media(m, 1, CallEvent::Ended(None), t + CONNECT_LIMIT);
            assert_eq!(m.phase(t + CONNECT_LIMIT), Some(Phase::Failed(CallError::Timeout)));
            assert_eq!((m.tick(t + UNANSWERED), m.deadline()), (None, None));
        };
        // Answered, the media never connects.
        let (mut m, t) = model();
        ring(&mut m, t);
        m.answer(t);
        late(&mut m, t);
        // Answered after the ring and the call were over: connected, nobody there.
        let (mut m, t) = model();
        m.ring_pushed("!r".into(), "$e".into(), String::new(), t);
        m.answer(t);
        media(&mut m, 1, CallEvent::Connected, t);
        late(&mut m, t);
        // We call, our media never connects; in a group too.
        for group in [false, true] {
            let (mut m, t) = model();
            m.start("!r".into(), t);
            if group {
                m.update(Update::Group { id: 1 }, t);
            }
            late(&mut m, t);
        }
    }

    #[test]
    fn hanging_up_while_connecting_leaves_no_error_behind() {
        let (mut m, t) = model();
        ring(&mut m, t);
        m.answer(t);
        assert_eq!(m.press(Press::End, t), Some(Cmd::Leave { id: 1 }));
        assert_eq!(m.tick(t + CONNECT_LIMIT), None);
        media(&mut m, 1, CallEvent::Connected, t + CONNECT_LIMIT);
        assert_eq!((m.phase(t + CONNECT_LIMIT), m.deadline()), (None, None));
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
        media(&mut m, 2, CallEvent::Connected, t);
        assert_eq!(m.tick(t + UNANSWERED - Duration::from_secs(1)), None);
        assert_eq!(m.tick(t + UNANSWERED), Some(Cmd::Leave { id: 2 }));
        m.start("!r".into(), t);
        media(&mut m, 3, CallEvent::Connected, t);
        media(&mut m, 3, other(true), t);
        assert_eq!(
            m.update(Update::Declined { id: 3 }, t),
            None,
            "they are already here"
        );
        assert_eq!(m.tick(t + UNANSWERED * 2), None);
    }

    #[test]
    fn one_server_test_at_a_time_and_none_during_a_call() {
        let (mut m, t) = model();
        assert_eq!(m.start_test(), Some(Cmd::Test));
        assert_eq!(m.start_test(), None, "already running");
        assert_eq!(m.update(Update::Tested(Err(TestFailure::Sfu)), t), None);
        assert_eq!(m.test, Some(ServerTest::Done(Err(TestFailure::Sfu))));
        assert_eq!(m.start_test(), Some(Cmd::Test), "again after a failure");
        m.update(Update::Tested(Ok(())), t);
        assert_eq!(m.test, Some(ServerTest::Done(Ok(()))));
        m.start("!r".into(), t);
        assert_eq!(m.start_test(), None, "a call runs");
    }
}
