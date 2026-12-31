//! Shared logic of «Condividi in Gnobbi» (Android, iOS) and of the multi-account list: which rooms
//! of every account match a search, newest first, and what a share intent carries. No UI, no SDK.
use crate::{room_chain, RoomSummary};
use std::{cmp::Reverse, collections::HashMap};

/// True when `room` matches the search `needle` (already trimmed and lowercase; empty matches all):
/// its name (the room name, or the display name of the peer in a DM) or the peer's MXID in a DM.
pub fn room_matches(name: &str, info: &crate::RoomInfo, needle: &str) -> bool {
    needle.is_empty()
        || name.to_lowercase().contains(needle)
        || info.dm_user_id.as_deref().is_some_and(|id| id.to_lowercase().contains(needle))
}

/// One row of the share picker: `account` is the position in the account list handed in, `room` the index
/// into that account's rooms. The caller draws the overlaid account avatar from `account` when there are several.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareTarget {
    pub account: usize,
    pub room: usize,
}

/// Rooms of all accounts that can receive a share (no invitations, no spaces; spaces are never selectable)
/// and match `query` (case-insensitive, see `room_matches`), in the order of the picker: pinned (`m.favourite`, by its
/// `order`), then those usually shared to (`usage` > 0, highest first), then by the last message the user sent (never:
/// last); `m.lowpriority` rooms always at the bottom. Ties go to room name, room id, then account position.
/// A replaced room (`room_chain::current`) is not offered: the room that stands for it adds up its `usage`, takes its
/// later last message and, with no pinned or low priority mark of its own, the mark of the nearest old version.
pub fn share_targets(accounts: &[&[RoomSummary]], query: &str, usage: impl Fn(usize, &RoomSummary) -> f64) -> Vec<ShareTarget> {
    let needle = query.trim().to_lowercase();
    let tagged = |r: &RoomSummary, tag: &str| r.info.tags.iter().any(|t| t == tag);
    let mut out = Vec::new();
    for (account, rooms) in accounts.iter().enumerate() {
        let known: room_chain::Known = rooms.iter().map(|r| (r.scope.room_id.as_str(), &r.info)).collect();
        // The replaced rooms under the one that stands for them.
        let mut old: HashMap<&str, Vec<&RoomSummary>> = HashMap::new();
        for r in rooms.iter().filter(|r| !r.info.pending()) {
            if let Some(now) = room_chain::current(&known, r.scope.room_id.as_str()) {
                old.entry(now).or_default().push(r);
            }
        }
        // Nearest version first.
        old.values_mut().for_each(|o| o.sort_by_cached_key(|r| room_chain::successors(&known, r.scope.room_id.as_str()).len()));
        for (room, r) in rooms.iter().enumerate() {
            let id = r.scope.room_id.as_str();
            if r.info.pending() || r.info.is_space || room_chain::superseded(&known, id) || !room_matches(&r.name, &r.info, &needle) {
                continue;
            }
            let chain = || std::iter::once(r).chain(old.get(id).into_iter().flatten().copied());
            let marked = chain().find(|r| tagged(r, "m.favourite") || tagged(r, "m.lowpriority")).unwrap_or(r);
            let pin = tagged(marked, "m.favourite").then(|| marked.info.favourite_order.unwrap_or(u64::MAX));
            let used: f64 = chain().map(|r| usage(account, r)).sum();
            let sent = chain().filter_map(|r| r.info.own_sent_ts).max();
            out.push((tagged(marked, "m.lowpriority"), pin, used, sent, ShareTarget { account, room }));
        }
    }
    let at = |t: &ShareTarget| &accounts[t.account][t.room];
    out.sort_by(|(low_a, pin_a, use_a, sent_a, a), (low_b, pin_b, use_b, sent_b, b)| {
        let (ra, rb) = (at(a), at(b));
        low_a.cmp(low_b)
            .then_with(|| pin_a.is_none().cmp(&pin_b.is_none()))
            .then_with(|| pin_a.cmp(pin_b))
            .then_with(|| use_b.total_cmp(use_a))
            .then_with(|| Reverse(sent_a).cmp(&Reverse(sent_b)))
            .then_with(|| ra.name.to_lowercase().cmp(&rb.name.to_lowercase()))
            .then_with(|| ra.scope.room_id.as_str().cmp(rb.scope.room_id.as_str()))
            .then_with(|| a.account.cmp(&b.account))
    });
    out.into_iter().map(|(.., t)| t).collect()
}

/// How often and how lately chats were shared to (see `Usage::record`): ids are hashes, nothing about rooms or content.
#[cfg(feature = "sdk")]
#[derive(Default)]
pub struct Usage(std::collections::BTreeMap<String, (f64, u64)>);

/// The key of a chat in `Usage`: `account` is whatever identifies the account on this platform.
#[cfg(feature = "sdk")]
pub fn share_key(account: &str, room: &str) -> String {
    gnobbi_nse::suggest::conversation_id(account, room)
}

#[cfg(feature = "sdk")]
pub const USAGE_FILE: &str = "share-usage.json";

#[cfg(feature = "sdk")]
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A share counts half as much after this long.
#[cfg(feature = "sdk")]
const HALF_LIFE_MS: f64 = 30. * 86_400_000.;

#[cfg(feature = "sdk")]
fn faded((score, last): (f64, u64), now: u64) -> f64 {
    score * 0.5f64.powf(now.saturating_sub(last) as f64 / HALF_LIFE_MS)
}

#[cfg(feature = "sdk")]
impl Usage {
    /// Nothing recorded, or an unreadable file: empty (the order then ignores habits).
    pub fn load(dir: &std::path::Path) -> Self {
        Self(std::fs::read(dir.join(USAGE_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default())
    }

    /// 0 = not a habit: never shared to, or once and more than two half-lives ago.
    pub fn score(&self, key: &str, now: u64) -> f64 {
        self.0.get(key).map(|&v| faded(v, now)).filter(|s| *s >= 0.25).unwrap_or(0.)
    }

    /// One share to each of `keys`. Best effort: without the file the order only loses the habit.
    // shortcut: no lock, iOS writes from the extension and Android from the app; two writers at once would need one.
    pub fn record(dir: &std::path::Path, keys: &[String], now: u64) {
        let mut all = Self::load(dir);
        for key in keys {
            let before = all.0.get(key).map_or(0., |&v| faded(v, now));
            all.0.insert(key.clone(), (before + 1., now));
        }
        all.save(dir);
    }

    /// Forgets every chat that is not in `keep` (left rooms, signed-out accounts).
    pub fn retain(dir: &std::path::Path, keep: &std::collections::HashSet<String>) {
        let mut all = Self::load(dir);
        let before = all.0.len();
        all.0.retain(|k, _| keep.contains(k));
        if all.0.len() != before {
            all.save(dir);
        }
    }

    fn save(&self, dir: &std::path::Path) {
        let file = dir.join(USAGE_FILE);
        if self.0.is_empty() {
            let _ = std::fs::remove_file(file);
            return;
        }
        let tmp = file.with_extension("tmp");
        if serde_json::to_vec(&self.0).ok().and_then(|b| std::fs::write(&tmp, b).ok()).is_some() {
            let _ = std::fs::rename(tmp, file);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachmentKind {
    Image,
    Video,
    File,
}

/// A shared file as the platform hands it over (`uri` is opaque here: content://, file://, a path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareAttachment {
    pub uri: String,
    pub mime: Option<String>,
    pub kind: AttachmentKind,
}

/// What to send: with no attachments `text` is the message; with attachments it is the caption of the first one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareDraft {
    pub text: Option<String>,
    pub attachments: Vec<ShareAttachment>,
}

impl ShareDraft {
    /// Maps an intent (Android SEND with one stream, SEND_MULTIPLE with many, or iOS items) into a draft.
    /// `text` is EXTRA_TEXT (a URL is text too), `streams` the `(uri, mime)` of each shared file. Blank text
    /// counts as none. None when nothing is left to share. Mime kinds: image/*, video/*, anything else a file.
    pub fn from_intent(text: Option<&str>, streams: impl IntoIterator<Item = (String, Option<String>)>) -> Option<Self> {
        let text = text.map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
        let attachments: Vec<_> = streams
            .into_iter()
            .filter(|(uri, _)| !uri.trim().is_empty())
            .map(|(uri, mime)| {
                let kind = match mime.as_deref().map(str::to_ascii_lowercase) {
                    Some(m) if m.starts_with("image/") => AttachmentKind::Image,
                    Some(m) if m.starts_with("video/") => AttachmentKind::Video,
                    _ => AttachmentKind::File,
                };
                ShareAttachment { uri, mime, kind }
            })
            .collect();
        (text.is_some() || !attachments.is_empty()).then_some(Self { text, attachments })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RoomInfo;
    use matrix_domain::{AccountId, RoomId, RoomScope};

    fn room(id: &str, name: &str, ts: Option<u64>, dm: Option<&str>) -> RoomSummary {
        RoomSummary {
            scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(format!("!{id}:t.invalid")) },
            name: name.into(),
            unread: 0,
            info: RoomInfo { own_sent_ts: ts, dm_user_id: dm.map(Into::into), ..Default::default() },
        }
    }

    fn found(accounts: &[&[RoomSummary]], q: &str) -> Vec<(usize, String)> {
        share_targets(accounts, q, |_, _| 0.).into_iter().map(|t| (t.account, accounts[t.account][t.room].name.clone())).collect()
    }

    #[test]
    fn last_sent_first_across_accounts_without_stamp_last() {
        let a = [room("1", "old", Some(10), None), room("2", "idle", None, None), room("3", "mid", Some(30), None)];
        let b = [room("4", "new", Some(50), None), room("5", "same", Some(30), None)];
        let names: Vec<_> = found(&[&a, &b], "").into_iter().map(|(s, n)| (s, n)).collect();
        assert_eq!(names, [(1, "new".into()), (0, "mid".into()), (1, "same".into()), (0, "old".into()), (0, "idle".into())]);
    }

    #[test]
    fn search_by_name_display_name_and_mxid_case_insensitive_on_every_account() {
        let a = [room("1", "Family chat", Some(1), None), room("2", "Anna Rossi", Some(2), Some("@arossi:x.org"))];
        let b = [room("3", "Famiglia", Some(3), None), room("4", "Bob", Some(4), Some("@Anna.b:y.org"))];
        let all: &[&[RoomSummary]] = &[&a, &b];
        assert_eq!(found(all, "  FAM "), [(1, "Famiglia".into()), (0, "Family chat".into())]);
        assert_eq!(found(all, "rossi"), [(0, "Anna Rossi".into())]);
        assert_eq!(found(all, "@ANNA.b"), [(1, "Bob".into())]);
        assert_eq!(found(all, "anna"), [(1, "Bob".into()), (0, "Anna Rossi".into())]);
        assert!(found(all, "zzz").is_empty());
        assert_eq!(found(all, "").len(), 4);
        assert!(share_targets(&[], "x", |_, _| 0.).is_empty());
    }

    #[test]
    fn invitations_and_spaces_are_not_targets() {
        let mut inv = room("1", "invite", Some(9), None);
        inv.info.invited = true;
        let mut space = room("2", "space", Some(8), None);
        space.info.is_space = true;
        let a = [inv, space, room("3", "chat", Some(1), None)];
        assert_eq!(found(&[&a], ""), [(0, "chat".into())]);
    }

    #[test]
    fn pinned_then_usual_then_last_sent_then_low_priority() {
        let tagged = |id: &str, ts, tag: &str, order: Option<f64>| {
            let mut r = room(id, id, Some(ts), None);
            r.info.tags = vec![tag.into()];
            r.info.favourite_order = order.map(f64::to_bits);
            r
        };
        let mut received = room("received", "received", None, None);
        received.info.last_event_ts = Some(999);
        let a = [
            tagged("low", 900, "m.lowpriority", None),
            room("sent-old", "sent-old", Some(10), None),
            received,
            room("usual", "usual", Some(1), None),
            tagged("pin-second", 2, "m.favourite", Some(0.9)),
        ];
        let b = [
            tagged("pin-first", 1, "m.favourite", Some(0.1)),
            room("usual-more", "usual-more", None, None),
            room("sent-new", "sent-new", Some(20), None),
            tagged("low-usual", 1, "m.lowpriority", None),
        ];
        let all: &[&[RoomSummary]] = &[&a, &b];
        let usage = |_, r: &RoomSummary| match r.name.as_str() {
            "usual" => 1.,
            "usual-more" | "low-usual" => 3.,
            _ => 0.,
        };
        let names: Vec<_> = share_targets(all, "", usage).into_iter().map(|t| all[t.account][t.room].name.as_str()).collect();
        assert_eq!(names, ["pin-first", "pin-second", "usual-more", "usual", "sent-new", "sent-old", "received", "low-usual", "low"]);
    }

    /// `rooms[i]` was upgraded into `rooms[i + 1]`.
    fn upgraded(rooms: &mut [RoomSummary]) {
        let ids: Vec<String> = rooms.iter().map(|r| r.scope.room_id.as_str().to_owned()).collect();
        for i in 1..rooms.len() {
            rooms[i - 1].info.successor = Some(ids[i].clone());
            rooms[i - 1].info.tombstoned = true;
            rooms[i].info.predecessor = Some(ids[i - 1].clone());
        }
    }

    #[test]
    fn an_upgraded_room_is_offered_only_in_its_newest_joined_version() {
        let mut two = [room("a", "Appunti", Some(9), None), room("b", "Appunti", Some(1), None)];
        upgraded(&mut two);
        let ids = |rooms: &[RoomSummary]| -> Vec<String> { share_targets(&[rooms], "", |_, _| 0.).into_iter().map(|t| rooms[t.room].scope.room_id.as_str().to_owned()).collect() };
        assert_eq!(ids(&two), ["!b:t.invalid"]);
        let mut three = [room("a", "Appunti", None, None), room("b", "Appunti", None, None), room("c", "Appunti", None, None)];
        upgraded(&mut three);
        assert_eq!(ids(&three), ["!c:t.invalid"]);
        // The middle one was only offered an invitation, the last one is joined.
        three[1].info.invited = true;
        assert_eq!(ids(&three), ["!c:t.invalid"]);
        // The newest is not joined yet: the middle one stands.
        three[1].info.invited = false;
        three[2].info.invited = true;
        assert_eq!(ids(&three), ["!b:t.invalid"]);
    }

    #[test]
    fn an_old_room_stays_until_its_successor_is_reached() {
        let mut old = [room("a", "Appunti", None, None)];
        old[0].info.successor = Some("!b:t.invalid".into());
        old[0].info.tombstoned = true;
        assert_eq!(found(&[&old], ""), [(0, "Appunti".into())]);
        let mut invited = [room("a", "old", None, None), room("b", "new", None, None)];
        upgraded(&mut invited);
        invited[1].info.invited = true;
        assert_eq!(found(&[&invited], ""), [(0, "old".into())]);
        // Another account still in the old room keeps it.
        let new = [room("b", "new", None, None)];
        assert_eq!(found(&[&invited[..1], &new], "").len(), 2);
    }

    #[test]
    fn the_new_room_inherits_habits_and_marks_of_the_old_ones() {
        let tag = |r: &mut RoomSummary, t: &str| r.info.tags = vec![t.into()];
        let mut chain = [room("a", "chain", Some(50), None), room("b", "chain", None, None), room("c", "chain", None, None)];
        upgraded(&mut chain);
        let [a, b, c] = chain;
        let rooms = [a, b, c, room("x", "other", Some(40), None), room("y", "usual", None, None)];
        let order = |rooms: &[RoomSummary], usage: &dyn Fn(&str) -> f64| -> Vec<String> {
            share_targets(&[rooms], "", |_, r| usage(r.scope.room_id.as_str())).into_iter().map(|t| rooms[t.room].name.clone()).collect()
        };
        // Shares to the old versions add up on the new one: 1 + 1 beats 1.5.
        let usage = |id: &str| match id { "!a:t.invalid" | "!b:t.invalid" => 1., "!y:t.invalid" => 1.5, _ => 0. };
        assert_eq!(order(&rooms, &usage), ["chain", "usual", "other"]);
        // So does the last message the user sent.
        assert_eq!(order(&rooms, &|_| 0.), ["chain", "other", "usual"]);
        let mut pinned = rooms.clone();
        tag(&mut pinned[0], "m.favourite");
        assert_eq!(order(&pinned, &|id| if id == "!y:t.invalid" { 9. } else { 0. }), ["chain", "usual", "other"]);
        let mut low = rooms.clone();
        tag(&mut low[0], "m.lowpriority");
        assert_eq!(order(&low, &|_| 0.), ["other", "usual", "chain"]);
        // The nearer version wins, and the new room's own mark over every old one.
        tag(&mut low[1], "m.favourite");
        assert_eq!(order(&low, &|_| 0.)[0], "chain");
        tag(&mut low[2], "m.lowpriority");
        assert_eq!(order(&low, &|_| 0.)[2], "chain");
    }

    #[cfg(feature = "sdk")]
    #[test]
    fn usage_counts_frequency_fades_with_time_and_is_pruned() {
        const DAY: u64 = 86_400_000;
        let dir = std::env::temp_dir().join(format!("gnobbi-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (share_key("@a:x", "!a:x"), share_key("@a:x", "!b:x"));
        assert!(!a.contains('!') && a != b);
        for _ in 0..3 {
            Usage::record(&dir, std::slice::from_ref(&a), DAY);
        }
        Usage::record(&dir, std::slice::from_ref(&b), 10 * DAY);
        let at = |key: &str, now| Usage::load(&dir).score(key, now);
        assert!(at(&a, 10 * DAY) > at(&b, 10 * DAY), "often beats once");
        assert!(at(&b, 130 * DAY) == 0., "one old share is not a habit");
        assert!(at(&b, 11 * DAY) > 0.);
        Usage::retain(&dir, &[b.clone()].into());
        assert_eq!((at(&a, 10 * DAY), at(&b, 10 * DAY) > 0.), (0., true));
        Usage::retain(&dir, &Default::default());
        assert!(!dir.join(USAGE_FILE).exists(), "nothing left to remember: no file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn intent_to_draft() {
        let s = |u: &str, m: Option<&str>| (u.to_owned(), m.map(str::to_owned));
        // SEND text / URL.
        let d = ShareDraft::from_intent(Some(" https://a.b/c "), []).unwrap();
        assert_eq!((d.text.as_deref(), d.attachments.len()), (Some("https://a.b/c"), 0));
        // SEND with one image and a caption.
        let d = ShareDraft::from_intent(Some("look"), [s("content://1", Some("Image/PNG"))]).unwrap();
        assert_eq!(d.text.as_deref(), Some("look"));
        assert_eq!(d.attachments[0].kind, AttachmentKind::Image);
        // SEND_MULTIPLE: image, video, a pdf and one without mime; blank uri dropped, blank text none.
        let d = ShareDraft::from_intent(Some("  "), [s("a", Some("image/jpeg")), s("b", Some("video/mp4")), s("c", Some("application/pdf")), s("d", None), s(" ", None)]).unwrap();
        assert_eq!(d.text, None);
        let kinds: Vec<_> = d.attachments.iter().map(|a| a.kind).collect();
        assert_eq!(kinds, [AttachmentKind::Image, AttachmentKind::Video, AttachmentKind::File, AttachmentKind::File]);
        assert_eq!(ShareDraft::from_intent(Some(" "), []), None);
    }
}
