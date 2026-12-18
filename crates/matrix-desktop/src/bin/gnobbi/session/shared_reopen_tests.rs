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
    // The folder stays: removed under the opening profile it fails with «profile open failed (Storage)»; the temp dir is pruned.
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

fn numbered(prefix: &str, n: usize) -> Vec<String> { (0..n).map(|i| format!("{prefix}{i:03}")).collect() }

fn state_of(ids: &[String], more: MoreHits) -> SharedState {
    SharedState { items: ids.iter().enumerate().map(|(i, id)| SharedItem { ts: 1000 - i as u64, ..item(id, SharedKind::Image) }).collect(), more }
}

fn feed(s: &mut Session, room: &str, st: SharedState) {
    s.handle_result(OperationResult::SharedMedia { scope: scope(room), tab: SharedTab::Media, state: st });
}

#[test]
fn a_failed_refresh_after_reopening_keeps_the_list_and_the_cache() {
    each_room(|room| {
        let mut s = session(room);
        read(&mut s, room, SharedTab::Media, SharedKind::Image, &["$c", "$b", "$a"]);
        s.close_shared(scope(room));
        s.open_shared(SharedTab::Media);
        feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Failed });
        assert_eq!(ids(&s), ["$c", "$b", "$a"], "{room}: the list was emptied");
        assert_eq!(s.shared.as_ref().unwrap().more, MoreHits::Failed, "{room}: no Retry");
        s.close_shared(scope(room));
        s.open_shared(SharedTab::Media);
        assert_eq!(ids(&s), ["$c", "$b", "$a"], "{room}: the cache was lost");
        assert_ne!(s.shared.as_ref().unwrap().more, MoreHits::Failed, "{room}: the cache keeps a failure");
    });
}

#[test]
fn a_refresh_of_the_first_window_keeps_the_deep_list_and_more_adds_no_duplicates() {
    let room = PLAIN;
    let mut s = session(room);
    let deep = numbered("$e", 90);
    s.open_shared(SharedTab::Media);
    feed(&mut s, room, state_of(&deep, MoreHits::Available));
    s.close_shared(scope(room));
    s.open_shared(SharedTab::Media);
    // The refresh: the newest 30, one new in front, e010 redacted inside the window.
    let mut window: Vec<String> = deep[..30].iter().filter(|i| *i != "$e010").cloned().collect();
    window.insert(0, "$new".into());
    feed(&mut s, room, state_of(&window, MoreHits::Available));
    let mut want = window.clone();
    want.extend(deep[30..].iter().cloned());
    assert_eq!(ids(&s), want, "90 + 1 - 1 in order");
    // «More» from the restarted engine rereads pages already held.
    let mut reread = window.clone();
    reread.extend(deep[30..60].iter().cloned());
    feed(&mut s, room, state_of(&reread, MoreHits::Available));
    assert_eq!(ids(&s), want, "duplicates or lost order after «more»");
    s.close_shared(scope(room));
    s.open_shared(SharedTab::Media);
    assert_eq!(ids(&s), want, "the cache holds the same list");
}

#[test]
fn a_redaction_seen_while_the_panel_was_closed_is_not_shown_on_reopening() {
    each_room(|room| {
        let mut s = session(room);
        read(&mut s, room, SharedTab::Media, SharedKind::Image, &["$c", "$gone", "$a"]);
        s.close_shared(scope(room));
        let mut row = crate::timeline::test_media("$gone", matrix_engine::history::MediaKind::Image, "Image", None);
        row.redacted = true;
        s.messages = Some(DemoHistory::seeded(scope(room), row));
        s.open_shared(SharedTab::Media);
        assert_eq!(ids(&s), ["$c", "$a"], "{room}: the redacted media is shown until the engine answers");
        feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Failed }); // offline
        s.close_shared(scope(room));
        s.open_shared(SharedTab::Media);
        assert_eq!(ids(&s), ["$c", "$a"], "{room}: it came back from the cache");
    });
}

fn st_ts(ids: &[(&str, u64)], more: MoreHits) -> SharedState {
    SharedState { items: ids.iter().map(|(id, ts)| SharedItem { ts: *ts, ..item(id, SharedKind::Image) }).collect(), more }
}
fn more_of(s: &Session) -> MoreHits { s.shared.as_ref().unwrap().more }
fn reopened(room: &str, held: SharedState) -> Session {
    let mut s = session(room);
    s.open_shared(SharedTab::Media);
    feed(&mut s, room, held);
    s.close_shared(scope(room));
    s.open_shared(SharedTab::Media);
    s
}

#[test]
fn retry_after_a_failed_refresh_keeps_the_list_and_the_cache() {
    let room = PLAIN;
    let mut s = reopened(room, st_ts(&[("$c", 30), ("$b", 20), ("$a", 10)], MoreHits::Available));
    feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Failed });
    s.more_shared();
    feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Loading });
    assert_eq!((ids(&s), more_of(&s)), (vec!["$c".into(), "$b".into(), "$a".into()], MoreHits::Loading));
    feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Failed });
    s.close_shared(scope(room));
    s.open_shared(SharedTab::Media);
    assert_eq!(ids(&s), ["$c", "$b", "$a"], "the cache survived");
}

#[test]
fn an_empty_first_pass_does_not_empty_a_list_found_by_a_later_pass() {
    let room = PLAIN;
    let mut s = reopened(room, st_ts(&[("$b", 20), ("$a", 10)], MoreHits::Available));
    feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Available });
    assert_eq!((ids(&s), more_of(&s)), (vec!["$b".into(), "$a".into()], MoreHits::Available));
}

#[test]
fn a_complete_answer_replaces_the_list_so_a_redacted_item_leaves() {
    let room = PLAIN;
    let mut s = reopened(room, st_ts(&[("$c", 30), ("$b", 20), ("$gone", 10)], MoreHits::None));
    feed(&mut s, room, st_ts(&[("$c", 30), ("$b", 20)], MoreHits::None));
    assert_eq!(ids(&s), ["$c", "$b"]);
    s.close_shared(scope(room));
    s.open_shared(SharedTab::Media);
    assert_eq!(ids(&s), ["$c", "$b"], "not back from the cache");
    let mut s = reopened(room, st_ts(&[("$gone2", 20), ("$gone1", 10)], MoreHits::None));
    feed(&mut s, room, st_ts(&[("$new", 40)], MoreHits::None));
    assert_eq!(ids(&s), ["$new"]);
}
