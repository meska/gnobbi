//! «Is typing»: when to send our own notice, what the others' notices say per room, and the line to show.
//! Timings are the SDK's (`Room::typing_notice` resends at most every 3 s, the server forgets after 4 s).
use crate::i18n;
use matrix_domain::RoomScope;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Silence after which we say we stopped.
pub const IDLE: Duration = Duration::from_secs(4);
/// A notice already sent is renewed no sooner than this while keys keep coming.
pub const RESEND: Duration = Duration::from_secs(3);

/// A notice to send: `true` = started or renewed, `false` = stopped.
pub type Notice = (RoomScope, bool);

/// Decides from the draft of the open room. Call `observe` every frame; it is cheap.
#[derive(Default)]
pub struct Sender {
    room: Option<RoomScope>,
    draft: String,
    /// Our last `true` notice and the last time the draft changed; None = nothing announced.
    active: Option<(Instant, Instant)>,
}

impl Sender {
    /// `enabled` is the privacy option: off, nothing goes out (not even a stop), as nothing was announced.
    pub fn observe(&mut self, now: Instant, room: Option<&RoomScope>, draft: &str, enabled: bool) -> Vec<Notice> {
        let mut out = Vec::new();
        if self.room.as_ref() != room || !enabled {
            if let (Some(old), Some(_), true) = (&self.room, self.active, enabled) {
                out.push((old.clone(), false));
            }
            self.active = None;
            self.room = room.cloned();
            self.draft = draft.to_owned();
            return out;
        }
        let Some(scope) = room else { return out };
        let changed = self.draft != draft;
        if changed {
            draft.clone_into(&mut self.draft);
        }
        match self.active {
            // Sent, or emptied, or the idle time is up: stop.
            Some((_, key)) if draft.is_empty() || now.duration_since(key) >= IDLE => {
                self.active = None;
                out.push((scope.clone(), false));
            }
            Some((sent, _)) if changed => {
                let renew = now.duration_since(sent) >= RESEND;
                self.active = Some((if renew { now } else { sent }, now));
                if renew {
                    out.push((scope.clone(), true));
                }
            }
            None if changed && !draft.is_empty() => {
                self.active = Some((now, now));
                out.push((scope.clone(), true));
            }
            _ => {}
        }
        out
    }

    /// How long until `observe` has something to do without a key (the idle stop); None = nothing pending.
    pub fn wake(&self, now: Instant) -> Option<Duration> {
        self.active.map(|(_, key)| (key + IDLE).saturating_duration_since(now))
    }
}

/// Who is typing, per room, as the engine reports it (own user already left out, display names resolved).
#[derive(Default)]
pub struct Typers(HashMap<RoomScope, Vec<String>>);

impl Typers {
    pub fn set(&mut self, scope: RoomScope, names: Vec<String>) {
        if names.is_empty() {
            self.0.remove(&scope);
        } else {
            self.0.insert(scope, names);
        }
    }

    pub fn names(&self, scope: &RoomScope) -> &[String] {
        self.0.get(scope).map_or(&[], Vec::as_slice)
    }

    /// For the chat list: somebody is typing in this room.
    pub fn is_typing(&self, scope: &RoomScope) -> bool {
        self.0.contains_key(scope)
    }

    /// The line for the room (see `line`); None = nobody.
    pub fn line(&self, scope: &RoomScope) -> Option<String> {
        line(self.names(scope))
    }
}

/// «X is typing…», «X and Y are typing…», «X, Y and N others are typing…»; None for nobody.
pub fn line(names: &[String]) -> Option<String> {
    Some(match names {
        [] => return None,
        [a] => i18n::t("{a} is typing…").replace("{a}", a),
        [a, b] => i18n::t("{a} and {b} are typing…").replace("{a}", a).replace("{b}", b),
        [a, b, rest @ ..] => {
            i18n::plural(rest.len() as u64, "{a}, {b} and {n} other are typing…", "{a}, {b} and {n} others are typing…").replace("{a}", a).replace("{b}", b)
        }
    })
}

/// What to publish as our presence: `Some(share)` only when the option differs from what we published (`shared` starts false: option off at start = nothing sent; on→off clears it).
/// shortcut: Synapse drops a second update within 10 s (rc_presence.per_user), so a quick on→off can stay online; not retried.
pub fn presence_change(shared: &mut bool, enabled: bool) -> Option<bool> {
    (std::mem::replace(shared, enabled) != enabled).then_some(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::{AccountId, RoomId};

    fn room(id: &str) -> RoomScope {
        RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) }
    }
    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).to_owned()).collect()
    }
    fn secs(t0: Instant, s: f32) -> Instant {
        t0 + Duration::from_millis((s * 1000.0).round() as u64)
    }

    #[test]
    fn presence_is_published_only_on_changes_and_never_for_an_off_start() {
        let mut shared = false;
        assert_eq!(presence_change(&mut shared, false), None);
        assert_eq!(presence_change(&mut shared, true), Some(true));
        assert_eq!(presence_change(&mut shared, true), None);
        assert_eq!(presence_change(&mut shared, false), Some(false));
        assert_eq!(presence_change(&mut shared, false), None);
    }

    #[test]
    fn first_key_starts_and_the_next_ones_are_rate_limited() {
        let (t0, a) = (Instant::now(), room("!a:x"));
        let mut s = Sender::default();
        assert!(s.observe(t0, Some(&a), "", true).is_empty());
        assert_eq!(s.observe(secs(t0, 0.1), Some(&a), "h", true), vec![(a.clone(), true)]);
        // Keys every 0.5 s for 2.5 s: nothing more goes out.
        for (i, text) in ["he", "hel", "hell", "hello"].iter().enumerate() {
            assert!(s.observe(secs(t0, 0.6 + i as f32 * 0.5), Some(&a), text, true).is_empty());
        }
        // 3 s after the first notice the next key renews it.
        assert_eq!(s.observe(secs(t0, 3.2), Some(&a), "hello!", true), vec![(a.clone(), true)]);
        assert!(s.observe(secs(t0, 3.4), Some(&a), "hello!!", true).is_empty());
    }

    #[test]
    fn four_seconds_without_keys_stop_it_once() {
        let (t0, a) = (Instant::now(), room("!a:x"));
        let mut s = Sender::default();
        s.observe(t0, Some(&a), "", true);
        s.observe(secs(t0, 0.1), Some(&a), "h", true);
        assert_eq!(s.wake(secs(t0, 1.1)), Some(Duration::from_secs(3)));
        assert!(s.observe(secs(t0, 3.9), Some(&a), "h", true).is_empty());
        assert_eq!(s.observe(secs(t0, 4.1), Some(&a), "h", true), vec![(a.clone(), false)]);
        assert!(s.observe(secs(t0, 9.0), Some(&a), "h", true).is_empty());
        assert_eq!(s.wake(secs(t0, 9.0)), None);
    }

    #[test]
    fn sending_the_message_stops_it_at_once() {
        let (t0, a) = (Instant::now(), room("!a:x"));
        let mut s = Sender::default();
        s.observe(t0, Some(&a), "", true);
        s.observe(secs(t0, 0.1), Some(&a), "hi", true);
        // The send empties the draft.
        assert_eq!(s.observe(secs(t0, 0.5), Some(&a), "", true), vec![(a, false)]);
    }

    #[test]
    fn leaving_the_room_stops_it_there() {
        let (t0, a, b) = (Instant::now(), room("!a:x"), room("!b:x"));
        let mut s = Sender::default();
        s.observe(t0, Some(&a), "", true);
        s.observe(secs(t0, 0.1), Some(&a), "hi", true);
        assert_eq!(s.observe(secs(t0, 0.5), Some(&b), "", true), vec![(a, false)]);
    }

    #[test]
    fn the_privacy_option_off_sends_nothing() {
        let (t0, a) = (Instant::now(), room("!a:x"));
        let mut s = Sender::default();
        s.observe(t0, Some(&a), "", false);
        assert!(s.observe(secs(t0, 0.1), Some(&a), "h", false).is_empty());
        assert!(s.observe(secs(t0, 0.2), Some(&a), "he", false).is_empty());
        assert_eq!(s.wake(secs(t0, 0.2)), None);
        // Switched off while announced: no further traffic either.
        let mut s = Sender::default();
        s.observe(t0, Some(&a), "", true);
        s.observe(secs(t0, 0.1), Some(&a), "h", true);
        assert!(s.observe(secs(t0, 0.2), Some(&a), "he", false).is_empty());
        assert!(s.observe(secs(t0, 9.0), Some(&a), "he", false).is_empty());
    }

    #[test]
    fn line_for_one_two_and_more() {
        assert_eq!(line(&[]), None);
        assert_eq!(line(&names(&["Ann"])).unwrap(), "Ann is typing…");
        assert_eq!(line(&names(&["Ann", "Bob"])).unwrap(), "Ann and Bob are typing…");
        assert_eq!(line(&names(&["Ann", "Bob", "Cy"])).unwrap(), "Ann, Bob and 1 other are typing…");
        assert_eq!(line(&names(&["Ann", "Bob", "Cy", "Di", "Ed"])).unwrap(), "Ann, Bob and 3 others are typing…");
    }

    #[test]
    fn typers_are_per_room_and_clear_when_empty() {
        let (a, b) = (room("!a:x"), room("!b:x"));
        let mut t = Typers::default();
        t.set(a.clone(), names(&["Ann"]));
        assert!(t.is_typing(&a) && !t.is_typing(&b));
        assert_eq!(t.line(&a).unwrap(), "Ann is typing…");
        t.set(a.clone(), Vec::new());
        assert!(!t.is_typing(&a) && t.names(&a).is_empty());
    }
}
