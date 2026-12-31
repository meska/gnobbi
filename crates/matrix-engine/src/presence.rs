//! Presence through the SDK: ours is the client-owned value (`Client::set_presence`, sent with every sync and,
//! immediately, to the endpoint); the others' is one `get_presence` call. A server with presence off gives an error
//! or an offline user with no last activity: both mean «nothing to show», never an error for the user.
use matrix_sdk::{
    HttpError,
    config::RequestConfig,
    ruma::{
        OwnedUserId,
        api::{
            client::presence::{get_presence, set_presence},
            error::{ErrorKind, RetryAfter},
        },
        presence::PresenceState,
    },
};
use std::{
    sync::{Arc, atomic::{AtomicU64, Ordering}},
    time::Duration,
};
use unicode_segmentation::UnicodeSegmentation;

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

/// The presence and phrase of `user`; `None` for any failure (endpoint off, forbidden, network), without a log line.
/// Neither server puts presence in simplified sliding sync, so it is read on demand.
pub(crate) async fn read(client: &matrix_sdk::Client, user: &str) -> Option<(Option<Presence>, Option<String>)> {
    let user = user.parse::<OwnedUserId>().ok()?;
    let answer = client.send(get_presence::v3::Request::new(user)).await.ok()?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    Some((classify(&answer.presence, answer.last_active_ago, now), answer.status_msg.as_deref().and_then(clean_status)))
}

/// Offline with nothing else: what Synapse answers both with presence off and for an account it has no entry for.
fn bare(a: &get_presence::v3::Response) -> bool {
    a.presence == PresenceState::Offline && a.status_msg.is_none() && a.last_active_ago.is_none() && a.currently_active.is_none()
}

/// Longest phrase, in graphemes (an emoji counts one); the byte cap bounds stacked combining marks.
pub const STATUS_MAX: usize = 100;
const STATUS_MAX_BYTES: usize = 512;

/// Bytes of `text` that fit the phrase limits, on a grapheme boundary: the field stops there.
pub fn fit_status(text: &str) -> usize {
    text.grapheme_indices(true).take(STATUS_MAX).map(|(at, g)| at + g.len()).take_while(|&end| end <= STATUS_MAX_BYTES).last().unwrap_or(0)
}

/// A phrase as one bounded plain line, `None` when nothing visible is left. Used on what we send and, as untrusted text, on
/// what others sent: whitespace runs become one space, control and direction characters go, an emoji is never cut.
pub fn clean_status(raw: &str) -> Option<String> {
    let line: String = raw
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        // Controls, direction marks and invisible fillers; the joiners of emoji and scripts (U+200C/D) stay.
        .filter(|&c| !c.is_control() && !matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'))
        .collect();
    let line = line.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let mut out = line;
    out.truncate(fit_status(&out));
    out.truncate(out.trim_end().len());
    out.chars().any(|c| !matches!(c, ' ' | '\u{200c}' | '\u{200d}' | '\u{fe00}'..='\u{fe0f}')).then_some(out)
}

/// Our own presence: `Online`, `Unavailable` (idle) or `Offline`, together with our phrase. A `PUT` without `status_msg`
/// removes it (Synapse and Tuwunel), so every `PUT` carries the one the server holds, read just before: a phrase set on
/// another device survives, one removed there stays removed. Syncs do not touch it. Synapse answers 429 to a second update
/// within 10 s (`rc_presence.per_user`) and drops it, so the newest value is sent again once the server says it may; a
/// newer publish cancels the older retry (last write wins). Other errors are dropped: the next sync carries the same state.
#[derive(Clone, Default)]
pub(crate) struct Publisher(Arc<Shared>);

#[derive(Default)]
struct Shared {
    newest: AtomicU64,
    /// Held across read and write, so a retry cannot put back a phrase just replaced from here.
    ours: tokio::sync::Mutex<Ours>,
}

#[derive(Default)]
struct Ours {
    /// `None` until the shell publishes: offline, as the worker starts.
    state: Option<PresenceState>,
    /// A phrase (or its removal) chosen here and not yet accepted by the server.
    pending: Option<Option<String>>,
}

enum Sent {
    Done,
    /// Server pause asked by a 429.
    Later(Duration),
    Failed,
}

fn refused(error: &HttpError) -> Sent {
    // The server's own limit is 10 s per user; used when it names no time.
    const DEFAULT: Duration = Duration::from_secs(11);
    match error.client_api_error_kind() {
        Some(ErrorKind::LimitExceeded(limit)) => Sent::Later(match &limit.retry_after {
            Some(RetryAfter::Delay(d)) => *d + Duration::from_millis(250),
            _ => DEFAULT,
        }),
        _ => Sent::Failed,
    }
}

impl Publisher {
    async fn send(&self, client: &matrix_sdk::Client) -> Sent {
        let Some(user) = client.user_id().map(ToOwned::to_owned) else { return Sent::Failed };
        // No SDK retry: it would hold a phrase read before the wait.
        let once = RequestConfig::new().disable_retry();
        let mut ours = self.0.ours.lock().await;
        let state = ours.state.clone().unwrap_or(PresenceState::Offline);
        let status = match &ours.pending {
            // Removal is an empty one: Tuwunel keeps the old phrase when an offline `PUT` names none.
            Some(chosen) => Some(chosen.clone().unwrap_or_default()),
            None => match client.send(get_presence::v3::Request::new(user.clone())).with_request_config(once).await {
                // No entry yet: a blank phrase (no client shows it) creates one, so `supported` can tell presence off apart.
                Ok(answer) => if bare(&answer) { Some(" ".to_owned()) } else { answer.status_msg },
                // Tuwunel, a user with no presence yet.
                Err(e) if matches!(e.client_api_error_kind(), Some(ErrorKind::NotFound)) => None,
                // Not knowing the phrase, a `PUT` could remove it.
                Err(e) => return refused(&e),
            },
        };
        let put = |status| {
            let mut request = set_presence::v3::Request::new(user.clone(), state.clone());
            request.status_msg = status;
            client.send(request).with_request_config(once)
        };
        if let Err(e) = put(status).await {
            return refused(&e);
        }
        // Tuwunel keeps one phrase per device and shows the newest non-empty one, so removing ours can bring back another
        // device's. A blank one covers it (no client shows it) and the other devices then pass the blank on.
        if ours.pending == Some(None) {
            let left = client.send(get_presence::v3::Request::new(user.clone())).with_request_config(once).await;
            if left.is_ok_and(|a| a.status_msg.as_deref().and_then(clean_status).is_some())
                && let Err(e) = put(Some(" ".to_owned())).await
            {
                return refused(&e);
            }
        }
        ours.pending = None;
        Sent::Done
    }

    /// Sends what we hold; false when it failed for good.
    async fn flush(&self, client: &matrix_sdk::Client) -> bool {
        let mine = self.0.newest.fetch_add(1, Ordering::AcqRel) + 1;
        let mut wait = match self.send(client).await {
            Sent::Done => return true,
            Sent::Failed => return false,
            Sent::Later(wait) => wait,
        };
        let (client, publisher) = (client.clone(), self.clone());
        // One-shot retries, no timer running while nothing is pending; shortcut: 3 tries, a server asking more is left to the next publish.
        tokio::spawn(async move {
            for _ in 0..3 {
                tokio::time::sleep(wait.min(Duration::from_secs(30))).await;
                if publisher.0.newest.load(Ordering::Acquire) != mine {
                    return;
                }
                match publisher.send(&client).await {
                    Sent::Later(again) => wait = again,
                    _ => return,
                }
            }
        });
        true
    }

    pub(crate) async fn publish(&self, client: &matrix_sdk::Client, state: PresenceState) {
        // The value of the next syncs, whatever happens to the `PUT`.
        let _ = client.set_presence(state.clone(), None, false).await;
        self.0.ours.lock().await.state = Some(state);
        self.flush(client).await;
    }

    /// Sets (cleaned) or, with nothing visible, removes our phrase. Returns what was asked and whether it stands:
    /// sent, or waiting out the server's rate limit.
    pub(crate) async fn set_status(&self, client: &matrix_sdk::Client, text: &str) -> (Option<String>, bool) {
        let status = clean_status(text);
        self.0.ours.lock().await.pending = Some(status.clone());
        let ok = self.flush(client).await;
        if !ok {
            // Told as failed: never applied later behind the user's back.
            self.0.ours.lock().await.pending = None;
        }
        (status, ok)
    }
}

/// Whether the server has presence, judged from our own entry (nothing advertises it): Tuwunel refuses the endpoint,
/// Synapse keeps answering a bare offline. Ask after the first publish, which leaves an entry where there was none; ask again
/// when `false` (that publish may still be waiting out a rate limit). A failure that says nothing (network) is `true`.
pub(crate) async fn supported(client: &matrix_sdk::Client) -> bool {
    let Some(user) = client.user_id().map(ToOwned::to_owned) else { return false };
    match client.send(get_presence::v3::Request::new(user)).await {
        Ok(a) => !bare(&a),
        Err(e) => !matches!(e.client_api_error_kind(), Some(ErrorKind::Forbidden | ErrorKind::Unrecognized)),
    }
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

    #[test]
    fn a_phrase_is_one_clean_line() {
        assert_eq!(clean_status("  in\r\n\tferie\u{2028}ora  ").as_deref(), Some("in ferie ora"));
        assert_eq!(clean_status("a\u{0}b\u{202e}c\u{2066}d\u{200b}e\u{feff}").as_deref(), Some("abcde"));
        assert_eq!(clean_status("👨‍👩‍👧 🏳️‍🌈").as_deref(), Some("👨‍👩‍👧 🏳️‍🌈"));
        for empty in ["", "   ", "\n\u{202e}", "\u{200d}\u{fe0f}"] {
            assert_eq!(clean_status(empty), None, "{empty:?}");
        }
    }

    #[test]
    fn a_long_phrase_never_splits_an_emoji() {
        let family = "👨‍👩‍👧";
        assert_eq!(clean_status(&family.repeat(500)).unwrap(), family.repeat(STATUS_MAX_BYTES / family.len()));
        let text = format!("{}{family}", "a".repeat(STATUS_MAX - 1));
        assert_eq!(clean_status(&format!("{text}tail")), Some(text));
        // One grapheme of endless combining marks is bounded too.
        assert_eq!(clean_status(&format!("a{}", "\u{301}".repeat(5000))), None);
    }

    #[test]
    fn the_field_stops_at_the_limit_and_keeps_what_was_typed() {
        assert_eq!(fit_status(" due  spazi "), " due  spazi ".len());
        assert_eq!(fit_status(&"a".repeat(STATUS_MAX + 1)), STATUS_MAX);
        let family = "👨‍👩‍👧";
        assert_eq!(fit_status(&family.repeat(500)), (STATUS_MAX_BYTES / family.len()) * family.len());
        assert_eq!(fit_status(""), 0);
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
