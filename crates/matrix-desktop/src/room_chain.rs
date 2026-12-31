//! Where «Vai alla nuova stanza» leads, and the servers that can let the user in. Which rooms are replaced:
//! `matrix_engine::room_chain`.
pub use matrix_engine::room_chain::*;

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
    use matrix_engine::RoomInfo;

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

    fn map<'a>(rows: &'a [(&'static str, RoomInfo)]) -> Known<'a> {
        rows.iter().map(|(id, i)| (*id, i)).collect()
    }
}
