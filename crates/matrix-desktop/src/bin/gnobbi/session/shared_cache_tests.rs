//! The «Media, files and links» cache seen from the session: what a second opening shows at once, how news and redactions reach
//! it, that accounts never share it, and that the held lists are bounded (least recently used goes first, whatever the cap is).
//! The cap itself is not named here: the tests flood the cache and look at what stays.
use super::*;
use crate::shared::Tab;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::operations::{SharedItem, SharedKind, SharedLive, SharedState};

fn scope_of(account: u64, room: &str) -> RoomScope { RoomScope { account_id: AccountId::new(account), room_id: RoomId::new(room) } }

fn item(id: &str, ts: u64) -> SharedItem {
    SharedItem { event_id: id.into(), kind: SharedKind::Image, sender: "@a:t.invalid".into(), sender_name: "A".into(), ts, name: id.into(), size: None, duration_ms: None, url: None, thread_root: None }
}

fn st(items: &[(&str, u64)], more: MoreHits) -> SharedState {
    SharedState { items: items.iter().map(|(id, ts)| item(id, *ts)).collect(), more, next: Some("t_older".into()), jump: None }
}

fn session() -> Session {
    let dir = std::env::temp_dir().join(format!("gnobbi-shared-cache-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    s
}

fn ids(s: &Session) -> Vec<String> { s.shared.as_ref().map(|x| x.items.iter().map(|i| i.event_id.clone()).collect()).unwrap_or_default() }
fn more(s: &Session) -> MoreHits { s.shared.as_ref().unwrap().more }

fn feed(s: &mut Session, sc: &RoomScope, state: SharedState) {
    assert!(s.handle_result(OperationResult::SharedMedia { scope: sc.clone(), tab: SharedTab::Media, state }));
}

/// The room's Media tab read once, then closed.
fn read_and_close(s: &mut Session, sc: &RoomScope, items: &[(&str, u64)]) {
    s.draft_scope = Some(sc.clone());
    s.open_shared(Tab::Photos);
    feed(s, sc, st(items, MoreHits::Available));
    s.close_shared(sc.clone());
}

fn reopen(s: &mut Session, sc: &RoomScope) {
    s.draft_scope = Some(sc.clone());
    s.op_queue.clear();
    s.open_shared(Tab::Photos);
}

/// Commands that make the engine read history from the newest page.
fn fresh_reads(s: &Session) -> usize { s.op_queue.iter().filter(|c| matches!(c, OperationCommand::SharedMedia { tab: Some(_), resume: None, .. })).count() }

fn news(s: &mut Session, sc: &RoomScope, live: SharedLive) { assert!(s.handle_result(OperationResult::SharedMediaLive { scope: sc.clone(), live })); }

// ---- 1. second opening: the list at once, no network ----

#[test]
fn the_second_opening_shows_the_list_with_no_spinner_and_asks_for_no_fresh_read() {
    let (mut s, sc) = (session(), scope_of(1, "!r:t.invalid"));
    read_and_close(&mut s, &sc, &[("$c", 30), ("$b", 20), ("$a", 10)]);
    reopen(&mut s, &sc);
    assert_eq!(ids(&s), ["$c", "$b", "$a"]);
    assert_ne!(more(&s), MoreHits::Loading, "the whole tab is a spinner");
    assert_eq!(fresh_reads(&s), 0, "the list was read again from the newest page");
}

#[test]
fn an_empty_pass_with_more_history_is_held_and_reopens_without_a_fresh_read() {
    let (mut s, sc) = (session(), scope_of(1, "!enc:t.invalid"));
    s.draft_scope = Some(sc.clone());
    s.open_shared(Tab::Photos);
    let mut state = st(&[], MoreHits::Available);
    state.next = Some("t1".into());
    feed(&mut s, &sc, state);
    s.close_shared(sc.clone());
    reopen(&mut s, &sc);
    assert_ne!(more(&s), MoreHits::Loading, "the tab is a spinner again");
    assert_eq!(fresh_reads(&s), 0, "an empty pass was read again from the newest page");
}

// ---- 2. a new item arrives: nothing visible is lost ----

#[test]
fn a_new_item_joins_the_open_list_and_the_cache_without_emptying_the_view() {
    let (mut s, sc) = (session(), scope_of(1, "!r:t.invalid"));
    read_and_close(&mut s, &sc, &[("$b", 20), ("$a", 10)]);
    reopen(&mut s, &sc);
    // The sync tells of a new one while the panel is open: it comes in front, the two held stay.
    news(&mut s, &sc, SharedLive { added: vec![(SharedTab::Media, item("$new", 40))], ..Default::default() });
    assert_eq!(ids(&s), ["$new", "$b", "$a"]);
    // The engine's answer that follows the reopening (the newest window only) loses none of them either.
    feed(&mut s, &sc, st(&[("$new", 40), ("$b", 20)], MoreHits::Available));
    assert_eq!(ids(&s), ["$new", "$b", "$a"], "the item older than the window was dropped");
    s.close_shared(sc.clone());
    reopen(&mut s, &sc);
    assert_eq!(ids(&s), ["$new", "$b", "$a"]);
}

// ---- 3. redacted / withdrawn: out of the view and out of the cache ----

#[test]
fn a_redaction_from_the_sync_leaves_the_open_list_and_never_returns_from_the_cache() {
    let (mut s, sc) = (session(), scope_of(1, "!r:t.invalid"));
    read_and_close(&mut s, &sc, &[("$c", 30), ("$gone", 20), ("$a", 10)]);
    reopen(&mut s, &sc);
    news(&mut s, &sc, SharedLive { redacted: vec!["$gone".into()], ..Default::default() });
    assert_eq!(ids(&s), ["$c", "$a"]);
    s.close_shared(sc.clone());
    reopen(&mut s, &sc);
    assert_eq!(ids(&s), ["$c", "$a"], "it came back from the cache");
}

#[test]
fn a_redaction_while_the_panel_is_closed_is_not_shown_on_the_next_opening() {
    let (mut s, sc) = (session(), scope_of(1, "!r:t.invalid"));
    read_and_close(&mut s, &sc, &[("$c", 30), ("$gone", 20), ("$a", 10)]);
    news(&mut s, &sc, SharedLive { redacted: vec!["$gone".into()], ..Default::default() });
    reopen(&mut s, &sc);
    assert_eq!(ids(&s), ["$c", "$a"]);
}

// ---- 4. accounts never share the cache ----

#[test]
fn two_accounts_with_the_same_room_id_never_share_the_cache() {
    let mut s = session();
    let (one, two) = (scope_of(1, "!same:t.invalid"), scope_of(2, "!same:t.invalid"));
    read_and_close(&mut s, &one, &[("$mine", 10)]);
    reopen(&mut s, &two);
    assert!(ids(&s).is_empty(), "account 2 sees account 1's list");
    assert_eq!(more(&s), MoreHits::Loading, "the first opening of a room is the only spinner");
    assert_eq!(fresh_reads(&s), 1);
    // News of one account change nothing in the other's list.
    news(&mut s, &one, SharedLive { added: vec![(SharedTab::Media, item("$x", 99))], ..Default::default() });
    assert!(ids(&s).is_empty());
    s.close_shared(two.clone());
    reopen(&mut s, &one);
    assert_eq!(ids(&s), ["$mine", "$x"].iter().rev().map(|i| i.to_string()).collect::<Vec<_>>());
}

// ---- 5. the cache is LRU with a fixed cap ----

/// Reads and closes `n` more rooms, `first..first + n`, each with one item; `keep` is reopened every fourth room.
fn flood(s: &mut Session, first: usize, n: usize, keep: Option<&RoomScope>) {
    for i in first..first + n {
        let sc = scope_of(1, &format!("!room{i}:t.invalid"));
        read_and_close(s, &sc, &[(&format!("$e{i}"), 1)]);
        s.op_queue.clear();
        if let Some(k) = keep.filter(|_| i % 4 == 0) {
            reopen(s, k);
            s.close_shared(k.clone());
        }
    }
}

#[test]
fn the_held_lists_have_a_fixed_cap() {
    let mut s = session();
    flood(&mut s, 0, 3000, None);
    let held = s.shared_cache.len();
    assert!(held >= 8, "a cap this small keeps almost nothing ({held})");
    assert!(held < 3000, "unbounded: {held} lists held after 3000 rooms");
    flood(&mut s, 3000, 1000, None);
    assert_eq!(s.shared_cache.len(), held, "the cap moves with the traffic");
}

#[test]
fn the_least_recently_used_list_goes_first_and_the_newest_stay() {
    let mut s = session();
    flood(&mut s, 0, 3000, None);
    let (oldest, newest) = (scope_of(1, "!room0:t.invalid"), scope_of(1, "!room2999:t.invalid"));
    reopen(&mut s, &newest);
    assert_eq!(ids(&s), ["$e2999"], "the newest list was evicted");
    s.close_shared(newest);
    reopen(&mut s, &oldest);
    assert!(ids(&s).is_empty(), "the oldest list is still held");
    assert_eq!(more(&s), MoreHits::Loading, "an evicted room opens like a first opening");
    assert_eq!(fresh_reads(&s), 1);
}

#[test]
fn opening_a_list_makes_it_recent_so_it_outlives_older_ones() {
    let mut s = session();
    let (keep, stale) = (scope_of(1, "!keep:t.invalid"), scope_of(1, "!stale:t.invalid"));
    read_and_close(&mut s, &keep, &[("$keep", 5)]);
    read_and_close(&mut s, &stale, &[("$stale", 5)]);
    flood(&mut s, 0, 3000, Some(&keep));
    reopen(&mut s, &keep);
    assert_eq!(ids(&s), ["$keep"], "a list in use was evicted before an idle one");
    s.close_shared(keep);
    reopen(&mut s, &stale);
    assert!(ids(&s).is_empty(), "the idle list outlived 3000 other rooms");
}

#[test]
fn the_cap_counts_every_tab_of_every_room() {
    let mut s = session();
    for i in 0..3000 {
        let sc = scope_of(1, &format!("!room{i}:t.invalid"));
        s.draft_scope = Some(sc.clone());
        for tab in [Tab::Photos, Tab::Files, Tab::Links] {
            s.open_shared(tab);
            s.handle_result(OperationResult::SharedMedia { scope: sc.clone(), tab: tab.list(), state: st(&[("$x", 1)], MoreHits::Available) });
        }
        s.close_shared(sc);
        s.op_queue.clear();
    }
    assert!(s.shared_cache.len() < 9000, "unbounded: {} lists held", s.shared_cache.len());
}

// ---- photos and videos: one list, two views ----

#[test]
fn switching_between_photos_and_videos_asks_the_engine_nothing_and_news_and_redactions_reach_the_right_tab() {
    let (mut s, sc) = (session(), scope_of(1, "!r:t.invalid"));
    s.draft_scope = Some(sc.clone());
    s.open_shared(Tab::Photos);
    let clip = |id: &str, ts| SharedItem { kind: SharedKind::Video, ..item(id, ts) };
    s.op_queue.clear();
    // Still reading: the switch must not restart it.
    s.open_shared(Tab::Videos);
    assert!(s.op_queue.is_empty(), "a switch asked the engine");
    assert_eq!(more(&s), MoreHits::Loading);
    feed(&mut s, &sc, SharedState { items: vec![clip("$v", 20), item("$p", 10)], more: MoreHits::Available, next: Some("t".into()), jump: None });
    let shown = |s: &Session| s.shared.as_ref().unwrap().viewer_items().iter().map(|i| i.id.as_str().to_owned()).collect::<Vec<_>>();
    assert_eq!(shown(&s), ["$v"]);
    news(&mut s, &sc, SharedLive { added: vec![(SharedTab::Media, clip("$v2", 30)), (SharedTab::Media, item("$p2", 40))], ..Default::default() });
    assert_eq!(shown(&s), ["$v2", "$v"]);
    s.op_queue.clear();
    s.open_shared(Tab::Photos);
    assert!(s.op_queue.is_empty());
    assert_eq!(shown(&s), ["$p2", "$p"]);
    news(&mut s, &sc, SharedLive { redacted: vec!["$p2".into(), "$v".into()], ..Default::default() });
    assert_eq!(shown(&s), ["$p"]);
    s.close_shared(sc.clone());
    s.op_queue.clear();
    s.open_shared(Tab::Videos);
    assert_eq!(shown(&s), ["$v2"]);
    assert_ne!(more(&s), MoreHits::Loading, "the videos of a list already read show at once");
    assert_eq!(fresh_reads(&s), 0);
}

// ---- no regression: the same panel, whatever the cache does ----

#[test]
fn only_a_first_opening_and_the_next_pages_show_the_spinner() {
    let (mut s, sc) = (session(), scope_of(1, "!r:t.invalid"));
    s.draft_scope = Some(sc.clone());
    s.open_shared(Tab::Photos);
    assert_eq!((more(&s), ids(&s).is_empty()), (MoreHits::Loading, true), "first opening, nothing held: spinner");
    feed(&mut s, &sc, st(&[("$b", 20), ("$a", 10)], MoreHits::Available));
    assert_eq!(more(&s), MoreHits::Available, "the list is shown, «More» is a button");
    s.more_shared();
    assert_eq!((more(&s), ids(&s).len()), (MoreHits::Loading, 2), "next page: spinner under the list, the list stays");
    feed(&mut s, &sc, st(&[("$b", 20), ("$a", 10), ("$z", 1)], MoreHits::Available));
    assert_eq!((more(&s), ids(&s).len()), (MoreHits::Available, 3));
    s.close_shared(sc.clone());
    reopen(&mut s, &sc);
    assert_eq!((more(&s), ids(&s).len()), (MoreHits::Available, 3), "reopening: no spinner");
}

#[test]
fn closing_the_viewer_scrolls_the_reopened_grid_to_the_item_last_seen() {
    let (mut s, sc) = (session(), scope_of(1, "!r:t.invalid"));
    read_and_close(&mut s, &sc, &[("$c", 30), ("$b", 20), ("$a", 10)]);
    reopen(&mut s, &sc);
    s.open_shared_viewer(EventId::new("$a"), false, "a".into());
    s.step_viewer(-1);
    assert!(s.close_viewer());
    assert_eq!(s.shared.as_ref().unwrap().reveal, Some(EventId::new("$b")), "the grid must scroll to the item the viewer stopped on");
    // An item the cache does not hold (redacted meanwhile) leaves the scroll alone.
    s.shared.as_mut().unwrap().reveal = None;
    s.open_shared_viewer(EventId::new("$c"), false, "c".into());
    news(&mut s, &sc, SharedLive { redacted: vec!["$c".into()], ..Default::default() });
    s.close_viewer();
    assert_eq!(s.shared.as_ref().unwrap().reveal, None);
}

#[test]
fn the_message_icon_of_a_thread_item_still_opens_its_thread_when_the_list_came_from_the_cache() {
    let (mut s, sc) = (session(), scope_of(1, "!r:t.invalid"));
    s.draft_scope = Some(sc.clone());
    s.open_shared(Tab::Photos);
    let mut in_thread = item("$in", 20);
    in_thread.thread_root = Some("$root".into());
    feed(&mut s, &sc, SharedState { items: vec![in_thread, item("$main", 10)], more: MoreHits::Available, next: Some("t".into()), jump: None });
    s.close_shared(sc.clone());
    reopen(&mut s, &sc);
    assert_eq!(s.shared.as_ref().unwrap().items[0].thread_root.as_deref(), Some("$root"), "the cache dropped the thread root");
    s.open_shared_viewer(EventId::new("$in"), false, "a.png".into());
    s.go_to_original(false);
    assert_eq!(s.search_jump, Some((EventId::new("$root"), true)));
    reopen(&mut s, &sc);
    s.open_shared_viewer(EventId::new("$main"), false, "b.png".into());
    s.go_to_original(false);
    assert_eq!(s.search_jump, Some((EventId::new("$main"), false)));
}
