//! Room upgrades: which rooms a tombstone replaces, and where «Vai alla nuova stanza» leads. Pure.
use matrix_engine::RoomInfo;
use std::collections::HashMap;

/// The rooms of the list by ID (joined and invited).
pub type Known<'a> = HashMap<&'a str, &'a RoomInfo>;

/// The successors of `start`, nearest first. A successor that is listed and itself replaced is followed;
/// the walk ends at the first one that is not listed, not replaced, or already seen (a loop).
pub fn successors<'a>(known: &Known<'a>, start: &'a str) -> Vec<&'a str> {
    let (mut out, mut at) = (Vec::new(), start);
    while let Some(next) = known.get(at).and_then(|i| i.successor.as_deref()) {
        if next == start || out.contains(&next) {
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
    successors(known, id).iter().any(|s| known.get(s).is_some_and(|i| !i.invited))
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

    fn known(rows: &[(&'static str, RoomInfo)]) -> Vec<(&'static str, RoomInfo)> {
        rows.to_vec()
    }

    fn map<'a>(rows: &'a [(&'static str, RoomInfo)]) -> Known<'a> {
        rows.iter().map(|(id, i)| (*id, i)).collect()
    }

    #[test]
    fn old_room_is_hidden_only_when_the_new_one_is_joined() {
        let rows = known(&[("!a", info(Some("!b"), false)), ("!b", info(None, false))]);
        assert!(superseded(&map(&rows), "!a"));
        assert!(!superseded(&map(&rows), "!b"));
        let invited = known(&[("!a", info(Some("!b"), false)), ("!b", info(None, true))]);
        assert!(!superseded(&map(&invited), "!a"), "an invitation is not joined");
        let missing = known(&[("!a", info(Some("!b"), false))]);
        assert!(!superseded(&map(&missing), "!a"), "the new room was never joined: the old one stays");
        assert_eq!(latest(&map(&missing), "!a"), Some("!b"), "the banner still leads there (join)");
    }

    #[test]
    fn a_chain_leads_to_the_last_room_and_hides_every_older_one() {
        let rows = known(&[("!a", info(Some("!b"), false)), ("!b", info(Some("!c"), false)), ("!c", info(None, false))]);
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
        let rows = known(&[("!a", info(Some("!b"), false)), ("!b", info(Some("!a"), false))]);
        let k = map(&rows);
        assert_eq!(successors(&k, "!a"), vec!["!b"]);
        assert!(superseded(&k, "!a"));
    }

    #[test]
    fn a_room_that_is_not_replaced_has_no_target() {
        let rows = known(&[("!a", info(None, false))]);
        assert_eq!(latest(&map(&rows), "!a"), None);
        assert!(!superseded(&map(&rows), "!a"));
    }
}
