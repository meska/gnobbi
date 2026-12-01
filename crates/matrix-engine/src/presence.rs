//! Presence through the SDK: ours is the client-owned value (`Client::set_presence`, sent with every sync and,
//! immediately, to the endpoint); the others' is one `get_presence` call. A server with presence off gives an error
//! or an offline user with no last activity: both mean «nothing to show», never an error for the user.
use matrix_sdk::ruma::{
    OwnedUserId,
    api::client::presence::get_presence,
    presence::PresenceState,
};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Online,
    /// Connected but idle: epoch ms of the last activity, when the server gave it.
    Unavailable(Option<u64>),
    /// Epoch ms of the last activity.
    LastSeen(u64),
}

/// `None` when the server says nothing useful (presence disabled, or an offline user never seen).
pub fn classify(state: &PresenceState, last_active_ago: Option<Duration>, now_ms: u64) -> Option<Presence> {
    let last_active = last_active_ago.map(|ago| now_ms.saturating_sub(ago.as_millis() as u64));
    match state {
        PresenceState::Online => Some(Presence::Online),
        PresenceState::Unavailable => Some(Presence::Unavailable(last_active)),
        PresenceState::Offline => last_active.map(Presence::LastSeen),
        _ => None,
    }
}

/// The presence of `user`; any failure (endpoint off, forbidden, network) is `None`, without a log line.
pub(crate) async fn read(client: &matrix_sdk::Client, user: &str) -> Option<Presence> {
    let user: OwnedUserId = user.parse().ok()?;
    let answer = client.send(get_presence::v3::Request::new(user)).await.ok()?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
    classify(&answer.presence, answer.last_active_ago, now)
}

/// Our own presence: `Online`, `Unavailable` (idle) or `Offline`. Errors are dropped: the next sync carries the same value anyway.
pub(crate) async fn publish(client: &matrix_sdk::Client, state: PresenceState) {
    let _ = client.set_presence(state, None, true).await;
}

/// Idle time after which we show `Unavailable`.
pub const IDLE: Duration = Duration::from_secs(300);

/// What the shell tells the machine; the machine owns no clock and does no I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// User input, or the window becoming visible and focused.
    Active,
    /// Minimized, hidden or in the tray (mobile: backgrounded without time to run).
    Hidden,
    /// Close, logout, tray «Quit», mobile background with time to publish.
    Closed,
}

/// Pure state machine: feed it events and `tick` from the frame; it returns a state only when it changes.
/// `now` is any monotonic `Duration` the caller injects (e.g. `Instant::elapsed` since start).
pub struct Machine {
    share_online: bool,
    last_input: Duration,
    hidden_since: Option<Duration>,
    closed: bool,
    sent: Option<PresenceState>,
}

impl Machine {
    pub fn new(share_online: bool, now: Duration) -> Self {
        Self { share_online, last_input: now, hidden_since: None, closed: false, sent: None }
    }

    pub fn set_share_online(&mut self, share_online: bool, now: Duration) -> Option<PresenceState> {
        self.share_online = share_online;
        self.tick(now)
    }

    pub fn event(&mut self, event: Event, now: Duration) -> Option<PresenceState> {
        match event {
            Event::Active => {
                self.last_input = now;
                self.hidden_since = None;
                self.closed = false;
            }
            Event::Hidden => {
                self.hidden_since.get_or_insert(now);
                self.closed = false;
            }
            Event::Closed => self.closed = true,
        }
        self.tick(now)
    }

    /// Call inside the frame, no timer needed: the idle thresholds are compared against `now`.
    pub fn tick(&mut self, now: Duration) -> Option<PresenceState> {
        let want = if !self.share_online || self.closed {
            PresenceState::Offline
        } else if self.hidden_since.is_some_and(|t| now.saturating_sub(t) >= IDLE)
            || (self.hidden_since.is_none() && now.saturating_sub(self.last_input) >= IDLE)
        {
            PresenceState::Unavailable
        } else {
            PresenceState::Online
        };
        (self.sent.as_ref() != Some(&want)).then(|| {
            self.sent = Some(want.clone());
            want
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_become_what_the_ui_shows() {
        let ago = Some(Duration::from_secs(90));
        assert_eq!(classify(&PresenceState::Online, None, 1_000_000), Some(Presence::Online));
        assert_eq!(classify(&PresenceState::Unavailable, ago, 1_000_000), Some(Presence::Unavailable(Some(910_000))));
        assert_eq!(classify(&PresenceState::Unavailable, None, 1_000_000), Some(Presence::Unavailable(None)));
        assert_ne!(classify(&PresenceState::Unavailable, None, 1_000_000), Some(Presence::Online));
        assert_eq!(classify(&PresenceState::Offline, ago, 1_000_000), Some(Presence::LastSeen(910_000)));
        assert_eq!(classify(&PresenceState::Offline, Some(Duration::from_secs(5_000)), 1_000), Some(Presence::LastSeen(0)));
    }

    #[test]
    fn presence_off_on_the_server_shows_nothing() {
        // Synapse and Tuwunel with presence disabled answer offline with no last activity.
        assert_eq!(classify(&PresenceState::Offline, None, 1_000_000), None);
    }

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn input_goes_online() {
        let mut m = Machine::new(true, S(0));
        assert_eq!(m.event(Event::Active, S(1)), Some(PresenceState::Online));
    }

    #[test]
    fn five_idle_minutes_go_unavailable_and_input_wakes() {
        let mut m = Machine::new(true, S(0));
        m.event(Event::Active, S(0));
        assert_eq!(m.tick(S(299)), None);
        assert_eq!(m.tick(S(300)), Some(PresenceState::Unavailable));
        assert_eq!(m.event(Event::Active, S(400)), Some(PresenceState::Online));
    }

    #[test]
    fn hidden_window_goes_unavailable_after_five_minutes() {
        let mut m = Machine::new(true, S(0));
        m.event(Event::Active, S(0));
        assert_eq!(m.event(Event::Hidden, S(10)), None);
        assert_eq!(m.tick(S(309)), None);
        assert_eq!(m.tick(S(310)), Some(PresenceState::Unavailable));
    }

    #[test]
    fn closing_goes_offline_and_reopening_online() {
        let mut m = Machine::new(true, S(0));
        m.event(Event::Active, S(0));
        assert_eq!(m.event(Event::Closed, S(5)), Some(PresenceState::Offline));
        assert_eq!(m.event(Event::Active, S(6)), Some(PresenceState::Online));
    }

    #[test]
    fn privacy_off_is_always_offline() {
        let mut m = Machine::new(false, S(0));
        assert_eq!(m.event(Event::Active, S(1)), Some(PresenceState::Offline));
        assert_eq!(m.tick(S(1000)), None);
        assert_eq!(m.event(Event::Active, S(1001)), None);
        assert_eq!(m.set_share_online(true, S(1002)), Some(PresenceState::Online));
    }

    #[test]
    fn no_duplicate_transitions() {
        let mut m = Machine::new(true, S(0));
        assert_eq!(m.event(Event::Active, S(0)), Some(PresenceState::Online));
        for t in 1..100 {
            assert_eq!(m.event(Event::Active, S(t)), None);
            assert_eq!(m.tick(S(t)), None);
        }
        assert_eq!(m.tick(S(500)), Some(PresenceState::Unavailable));
        assert_eq!(m.tick(S(501)), None);
        assert_eq!(m.event(Event::Closed, S(502)), Some(PresenceState::Offline));
        assert_eq!(m.event(Event::Closed, S(503)), None);
    }
}
