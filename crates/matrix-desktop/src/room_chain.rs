//! Room upgrades: which rooms a tombstone replaces, and where «Vai alla nuova stanza» leads. Pure.
use matrix_engine::RoomInfo;
use std::collections::HashMap;

/// The rooms of the list by ID (joined, invited and requested).
pub type Known<'a> = HashMap<&'a str, &'a RoomInfo>;

/// The successors of `start`, nearest first. A successor that is listed and itself replaced is followed;
/// the walk ends at the first one that is not listed, not replaced, already seen (a loop), or that does not name
/// the room before it as its `predecessor`: a tombstone alone is the old room admin's word and may point at any room.
pub fn successors<'a>(known: &Known<'a>, start: &'a str) -> Vec<&'a str> {
    let (mut out, mut at) = (Vec::new(), start);
    while let Some(next) = known.get(at).and_then(|i| i.successor.as_deref()) {
        if next == start || out.contains(&next) || known.get(next).is_some_and(|i| i.predecessor.as_deref() != Some(at)) {
            break;
        }
        out.push(next);
        at = next;
    }
    out
}

/// The old room is hidden from the chat list once the user has joined any room that replaces it.
pub fn superseded(known: &Known, id: &str) -> bool {
    let Some((&id, _)) = known.get_key_value(id) else { return false };
    successors(known, id).iter().any(|s| known.get(s).is_some_and(|i| !i.pending()))
}

/// Where the banner of a replaced room leads: the end of the chain; None without a successor.
pub fn latest<'a>(known: &Known<'a>, id: &'a str) -> Option<&'a str> {
    successors(known, id).last().copied()
}

/// The `via` of a join of `target`, best first: its own server, the tombstone senders' servers, the servers of the rooms it
/// replaces or is replaced by. Unique and valid server names; a v12 room ID names no server, so the others carry the join.
pub fn join_via(known: &Known, target: &str) -> Vec<String> {
    let mut ids: Vec<_> = known.iter().filter(|(id, i)| i.successor.as_deref() == Some(target) || i.predecessor.as_deref() == Some(target) || known.get(target).is_some_and(|t| t.predecessor.as_deref() == Some(**id))).collect();
    ids.sort_by_key(|(id, _)| **id);
    let named = ids.iter().map(|(id, _)| **id).filter_map(matrix_engine::signin::server_of_id).map(str::to_owned);
    let mut out: Vec<String> = Vec::new();
    let senders = ids.iter().flat_map(|(_, i)| i.successor_via.iter().cloned());
    for s in std::iter::once(target).filter_map(matrix_engine::signin::server_of_id).map(str::to_owned).chain(senders).chain(named) {
        if !out.iter().any(|o| o.trim().eq_ignore_ascii_case(s.trim())) && matrix_engine::operations::parse_server(&s).is_ok() {
            out.push(s);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_join_names_every_known_server_once_and_the_new_room_first() {
        let old = RoomInfo { successor: Some("!n:new.org".into()), successor_via: vec!["admin.org".into(), "new.org".into(), "bad server".into()], tombstoned: true, ..Default::default() };
        let rows = [("!o:old.org", old), ("!n:new.org", RoomInfo { predecessor: Some("!o:old.org".into()), ..Default::default() })];
        assert_eq!(join_via(&map(&rows), "!n:new.org"), ["new.org", "admin.org", "old.org"]);
        // Seen from the old room, the new one that names it as predecessor gives the way; case and spaces do not make a second server.
        let rows = [("!new:b.org", RoomInfo { predecessor: Some("!old".into()), successor_via: vec!["B.org".into(), "b.org".into(), " b.org".into()], ..Default::default() })];
        assert_eq!(join_via(&map(&rows), "!old"), ["B.org"]);
        // A v12 ID has no server part: the tombstone's sender and the old room still give one.
        let rows = [("!old", RoomInfo { successor: Some("!new".into()), successor_via: vec!["admin.org".into()], ..Default::default() })];
        assert_eq!(join_via(&map(&rows), "!new"), ["admin.org"]);
    }

    fn info(successor: Option<&str>, invited: bool) -> RoomInfo {
        RoomInfo { successor: successor.map(str::to_owned), tombstoned: successor.is_some(), invited, ..Default::default() }
    }

    fn after(predecessor: &str, successor: Option<&str>) -> RoomInfo {
        RoomInfo { predecessor: Some(predecessor.to_owned()), ..info(successor, false) }
    }

    fn known(rows: &[(&'static str, RoomInfo)]) -> Vec<(&'static str, RoomInfo)> {
        rows.to_vec()
    }

    fn map<'a>(rows: &'a [(&'static str, RoomInfo)]) -> Known<'a> {
        rows.iter().map(|(id, i)| (*id, i)).collect()
    }

    #[test]
    fn old_room_is_hidden_only_when_the_new_one_is_joined() {
        let rows = known(&[("!a", info(Some("!b"), false)), ("!b", after("!a", None))]);
        assert!(superseded(&map(&rows), "!a"));
        assert!(!superseded(&map(&rows), "!b"));
        let invited = known(&[("!a", info(Some("!b"), false)), ("!b", info(None, true))]);
        assert!(!superseded(&map(&invited), "!a"), "an invitation is not joined");
        let knocked = known(&[("!a", info(Some("!b"), false)), ("!b", RoomInfo { knocked: true, ..after("!a", None) })]);
        assert!(!superseded(&map(&knocked), "!a"), "a request to enter is not joined");
        let missing = known(&[("!a", info(Some("!b"), false))]);
        assert!(!superseded(&map(&missing), "!a"), "the new room was never joined: the old one stays");
        assert_eq!(latest(&map(&missing), "!a"), Some("!b"), "the banner still leads there (join)");
    }

    #[test]
    fn a_chain_leads_to_the_last_room_and_hides_every_older_one() {
        let rows = known(&[("!a", info(Some("!b"), false)), ("!b", after("!a", Some("!c"))), ("!c", after("!b", None))]);
        let k = map(&rows);
        assert_eq!(latest(&k, "!a"), Some("!c"));
        assert!(superseded(&k, "!a") && superseded(&k, "!b") && !superseded(&k, "!c"));
        // Only the oldest and newest are listed: the middle one was left, the old row is still replaced by the newest.
        let gap = known(&[("!a", info(Some("!b"), false)), ("!c", info(None, false))]);
        assert_eq!(latest(&map(&gap), "!a"), Some("!b"));
        assert!(!superseded(&map(&gap), "!a"), "the chain is only as long as the rooms we know");
    }

    #[test]
    fn a_loop_ends() {
        let rows = known(&[("!a", after("!b", Some("!b"))), ("!b", after("!a", Some("!a")))]);
        let k = map(&rows);
        assert_eq!(successors(&k, "!a"), vec!["!b"]);
    }

    #[test]
    fn a_tombstone_pointing_at_an_unrelated_room_hides_nothing() {
        let rows = known(&[("!dm", info(None, false)), ("!evil", info(Some("!dm"), false))]);
        let k = map(&rows);
        assert!(!superseded(&k, "!evil") && !superseded(&k, "!dm"));
        assert_eq!(latest(&k, "!evil"), None, "no banner leads to a room that does not claim the old one");
        let cycle = known(&[("!a", info(Some("!b"), false)), ("!b", info(Some("!a"), false))]);
        assert!(!superseded(&map(&cycle), "!a") && !superseded(&map(&cycle), "!b"));
    }

    #[test]
    fn a_room_that_is_not_replaced_has_no_target() {
        let rows = known(&[("!a", info(None, false))]);
        assert_eq!(latest(&map(&rows), "!a"), None);
        assert!(!superseded(&map(&rows), "!a"));
    }
}
