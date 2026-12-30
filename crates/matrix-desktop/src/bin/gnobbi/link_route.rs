//! Which signed-in account a `matrix:`/matrix.to room link opens in (pure: no SDK, no network).

/// A room as the account lists it: room id and its aliases (canonical first, then alternatives).
pub type RoomKey<'a> = (&'a str, &'a [String]);

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Shown,
    /// Index into the `others` given to `pick`.
    Other(usize),
    None,
}

fn holds<'a>(rooms: impl IntoIterator<Item = RoomKey<'a>>, target: &str) -> bool {
    rooms.into_iter().any(|(id, aliases)| id == target || aliases.iter().any(|a| a == target))
}

/// What a tapped link is: a `!id` link that may be a sticker pack (asked first), another room link (opens in the app), or a user link (their DM or card), or the web.
#[derive(Debug, PartialEq)]
pub enum Click {
    Pack(matrix_domain::MatrixLink),
    Room(matrix_domain::MatrixLink),
    User(matrix_domain::MatrixLink),
    Web,
}

pub fn click(url: &str) -> Click {
    use matrix_domain::MatrixLink;
    match matrix_engine::matrix_link::parse_matrix_link(url) {
        Ok(link @ MatrixLink::Room { .. }) => match &link {
            MatrixLink::Room { target, event: None, .. } if target.starts_with('!') && url.starts_with("https://matrix.to/") => Click::Pack(link),
            _ => Click::Room(link),
        },
        Ok(link @ MatrixLink::User { .. }) => Click::User(link),
        Err(_) => Click::Web,
    }
}

/// An account has its first room list: rooms in it, or the sync has settled (ready or failed, no longer connecting).
pub fn list_loaded(has_rooms: bool, sync: Option<matrix_engine::RoomSyncStatus>) -> bool {
    has_rooms || sync.is_some_and(|s| s != matrix_engine::RoomSyncStatus::Connecting)
}

/// A room found goes at once; «in no account» only when every account has its list (an account without rooms does not block the others) or the time is up (then `gave_up` says whether the user gets the «Link timed out» line).
pub fn settled(route: &Route, loaded: impl IntoIterator<Item = bool>, timed_out: bool) -> bool {
    !matches!(route, Route::None) || timed_out || loaded.into_iter().all(|l| l)
}

/// The time ran out while a list was still missing: a one-line error, never a silent give-up. With every list loaded «in no account» is plain «Unisciti», no line.
pub fn gave_up(route: &Route, all_loaded: bool, timed_out: bool) -> bool {
    timed_out && matches!(route, Route::None) && !all_loaded
}

/// The shown account wins, then the first of `others` (caller passes them in catalog order).
pub fn pick<'a, R: IntoIterator<Item = RoomKey<'a>>>(target: &str, shown: R, others: impl IntoIterator<Item = R>) -> Route {
    if holds(shown, target) {
        return Route::Shown;
    }
    others.into_iter().position(|r| holds(r, target)).map_or(Route::None, Route::Other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn al(a: &[&str]) -> Vec<String> { a.iter().map(|s| s.to_string()).collect() }

    #[test]
    fn shown_other_both_none() {
        let (none, main) = (al(&[]), al(&["#m:s.org", "#alt:s.org"]));
        let shown = vec![("!a:s.org", none.as_slice())];
        let other = vec![("!b:s.org", main.as_slice())];
        let others = || vec![vec![("!z:s.org", none.as_slice())], other.clone()];
        assert_eq!(pick("!a:s.org", shown.clone(), others()), Route::Shown);
        assert_eq!(pick("!b:s.org", shown.clone(), others()), Route::Other(1));
        assert_eq!(pick("#m:s.org", shown.clone(), others()), Route::Other(1), "canonical alias");
        assert_eq!(pick("#alt:s.org", shown.clone(), others()), Route::Other(1), "alt alias");
        assert_eq!(pick("!nope:s.org", shown.clone(), others()), Route::None);
        // in several accounts: shown first, then catalog order
        let both = vec![("!b:s.org", main.as_slice())];
        assert_eq!(pick("!b:s.org", both.clone(), others()), Route::Shown);
        assert_eq!(pick("!b:s.org", shown, vec![other.clone(), other, both]), Route::Other(0));
    }

    #[test]
    fn a_tapped_link_is_a_room_a_pack_candidate_or_the_web() {
        let room = |t: &str, e: Option<&str>, via: &[&str]| matrix_domain::MatrixLink::Room { target: t.into(), via: via.iter().map(|v| v.to_string()).collect(), event: e.map(Into::into) };
        assert_eq!(click("https://matrix.to/#/!a:s.org?via=s.org"), Click::Pack(room("!a:s.org", None, &["s.org"])), "id without event: the pack sheet asks first");
        assert_eq!(click("https://matrix.to/#/#m:s.org"), Click::Room(room("#m:s.org", None, &[])), "alias");
        assert_eq!(click("https://matrix.to/#/!a:s.org/$e?via=s.org"), Click::Room(room("!a:s.org", Some("$e"), &["s.org"])), "with event");
        assert_eq!(click("https://matrix.to/#/#m:s.org/$e"), Click::Room(room("#m:s.org", Some("$e"), &[])));
        assert_eq!(click("matrix:roomid/a:s.org"), Click::Room(room("!a:s.org", None, &[])), "matrix: scheme is no pack candidate");
        assert_eq!(click("https://matrix.to/#/@u:s.org"), Click::User(matrix_domain::MatrixLink::User { user_id: "@u:s.org".into() }), "user links open in the app");
        assert_eq!(click("https://example.org/x"), Click::Web);
    }

    #[test]
    fn none_is_final_only_when_every_account_has_its_list_or_time_is_up() {
        // the shown account has no rooms and is loaded; B has not its list yet: wait
        assert!(!settled(&Route::None, [true, false], false));
        assert!(settled(&Route::None, [true, true], false), "all loaded: really in no account");
        assert!(settled(&Route::None, [true, false], true), "60 s: give up");
        assert!(gave_up(&Route::None, false, true), "60 s with a list missing: the error line");
        assert!(!gave_up(&Route::None, true, true), "all loaded: only the form, no line");
        assert!(!gave_up(&Route::None, false, false) && !gave_up(&Route::Shown, false, true));
        // a room found never waits, whatever the other accounts do
        assert!(settled(&Route::Other(0), [true, false], false) && settled(&Route::Shown, [false], false));
        // empty shown account, room in B: pick finds it
        let main = vec!["#m:s.org".to_string()];
        let b = vec![("!b:s.org", main.as_slice())];
        assert_eq!(pick("#m:s.org", Vec::<RoomKey>::new(), vec![b]), Route::Other(0));
        use matrix_engine::RoomSyncStatus::*;
        assert!(!list_loaded(false, None) && !list_loaded(false, Some(Connecting)));
        assert!(list_loaded(true, Some(Connecting)) && list_loaded(false, Some(Ready)) && list_loaded(false, Some(SyncFailed)));
    }
}
