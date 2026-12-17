//! Reopening «Media, file e link» of a room already read: the list comes from what the session holds (no spinner, no restart from
//! the newest page), and what changed since (a new media, a redacted one) is told by the engine's refresh. The engine's answers are
//! fed by hand, as `handle_result` receives them. A background refresh on reopen is allowed (it is how news arrive); the engine's own page counter is not covered here.
//! An encrypted room reaches the session already decrypted and filtered by the engine (`shared_media::pass`): same path, run on both ids.
use super::*;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::operations::{SharedItem, SharedKind, SharedState};

const PLAIN: &str = "!plain:t.invalid";
const ENCRYPTED: &str = "!sealed:t.invalid";

fn scope(id: &str) -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) } }

fn item(id: &str, kind: SharedKind) -> SharedItem {
    SharedItem { event_id: id.into(), kind, sender: "@a:t.invalid".into(), sender_name: "A".into(), ts: 1, name: id.into(), size: None, duration_ms: None, url: None }
}

fn state(ids: &[&str], kind: SharedKind, more: MoreHits) -> SharedState {
    SharedState { items: ids.iter().map(|i| item(i, kind)).collect(), more }
}

fn session(room: &str) -> Session {
    let dir = std::env::temp_dir().join(format!("gnobbi-shared-reopen-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
    let _ = std::fs::remove_dir_all(&dir);
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    s.draft_scope = Some(scope(room));
    s
}

fn ids(s: &Session) -> Vec<String> { s.shared.as_ref().map(|x| x.items.iter().map(|i| i.event_id.clone()).collect()).unwrap_or_default() }

/// The tab as the engine ends its first pass: `shown` items, more history available.
fn read(s: &mut Session, room: &str, tab: SharedTab, kind: SharedKind, shown: &[&str]) {
    s.open_shared(tab);
    assert!(s.handle_result(OperationResult::SharedMedia { scope: scope(room), tab, state: state(shown, kind, MoreHits::Available) }));
    assert_eq!(ids(s), shown, "first read shows what the engine found");
}

fn each_room(check: impl Fn(&str)) { for room in [PLAIN, ENCRYPTED] { check(room); } }

#[test]
fn reopening_the_media_tab_shows_the_list_at_once_without_a_spinner() {
    each_room(|room| {
        let mut s = session(room);
        read(&mut s, room, SharedTab::Media, SharedKind::Image, &["$c", "$b", "$a"]);
        s.close_shared(scope(room));
        s.open_shared(SharedTab::Media);
        assert_eq!(ids(&s), ["$c", "$b", "$a"], "{room}: reopened list is empty until the engine answers");
        assert_ne!(s.shared.as_ref().unwrap().more, MoreHits::Loading, "{room}: the whole tab is a spinner again");
    });
}

#[test]
fn files_and_links_tabs_keep_their_own_list_when_reopened() {
    each_room(|room| {
        for (tab, kind) in [(SharedTab::Files, SharedKind::File), (SharedTab::Links, SharedKind::Link)] {
            let mut s = session(room);
            read(&mut s, room, tab, kind, &["$y", "$x"]);
            s.open_shared(SharedTab::Media); // tab change away ...
            s.open_shared(tab); // ... and back
            assert_eq!(ids(&s), ["$y", "$x"], "{room}: {tab:?} restarts from empty");
        }
    });
}

#[test]
fn a_media_that_arrived_since_shows_up_over_the_cached_list() {
    each_room(|room| {
        let mut s = session(room);
        read(&mut s, room, SharedTab::Media, SharedKind::Image, &["$b", "$a"]);
        s.close_shared(scope(room));
        s.open_shared(SharedTab::Media);
        assert_eq!(ids(&s), ["$b", "$a"], "{room}: cache not shown");
        s.handle_result(OperationResult::SharedMedia { scope: scope(room), tab: SharedTab::Media, state: state(&["$new", "$b", "$a"], SharedKind::Image, MoreHits::Available) });
        assert_eq!(ids(&s), ["$new", "$b", "$a"]);
    });
}

#[test]
fn a_redacted_media_is_gone_after_the_refresh_and_never_comes_back_from_the_cache() {
    each_room(|room| {
        let mut s = session(room);
        read(&mut s, room, SharedTab::Media, SharedKind::Image, &["$c", "$gone", "$a"]);
        s.close_shared(scope(room));
        s.open_shared(SharedTab::Media);
        assert_eq!(ids(&s), ["$c", "$gone", "$a"], "{room}: cache not shown");
        s.handle_result(OperationResult::SharedMedia { scope: scope(room), tab: SharedTab::Media, state: state(&["$c", "$a"], SharedKind::Image, MoreHits::Available) });
        assert_eq!(ids(&s), ["$c", "$a"]);
        // The refresh replaces the cache: the next reopening must not bring the redacted one back.
        s.close_shared(scope(room));
        s.open_shared(SharedTab::Media);
        assert_eq!(ids(&s), ["$c", "$a"], "{room}: the redacted media came back from the cache");
    });
}

#[test]
fn another_room_never_shows_the_cache_of_this_one() {
    let mut s = session(PLAIN);
    read(&mut s, PLAIN, SharedTab::Media, SharedKind::Image, &["$a"]);
    s.close_shared(scope(PLAIN));
    s.draft_scope = Some(scope(ENCRYPTED));
    s.open_shared(SharedTab::Media);
    assert!(ids(&s).is_empty());
}
