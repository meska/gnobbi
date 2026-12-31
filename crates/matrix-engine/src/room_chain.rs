//! Room upgrades: which rooms a tombstone replaces. Pure; the one rule of the chat list, the pickers and the share sheets.
use crate::RoomInfo;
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

/// The room that stands for `id`: the newest joined one of those that replace it. None = `id` is not replaced.
pub fn current<'a>(known: &Known<'a>, id: &str) -> Option<&'a str> {
    let (&id, _) = known.get_key_value(id)?;
    successors(known, id).into_iter().rev().find(|s| known.get(s).is_some_and(|i| !i.pending()))
}

/// The old room is hidden from lists and pickers once the user has joined any room that replaces it.
pub fn superseded(known: &Known, id: &str) -> bool {
    current(known, id).is_some()
}

/// Where the banner of a replaced room leads: the end of the chain; None without a successor.
pub fn latest<'a>(known: &Known<'a>, id: &'a str) -> Option<&'a str> {
    successors(known, id).last().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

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
