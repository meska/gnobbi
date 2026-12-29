//! Reopening «Media, file e link» of a room already read: the list comes from what the session holds (no spinner, no restart from
//! the newest page), and what changed since (a new media, a redacted one) is told by the engine's refresh. The engine's answers are
//! fed by hand, as `handle_result` receives them. A background refresh on reopen is allowed (it is how news arrive); the engine's own page counter is not covered here.
//! An encrypted room reaches the session already decrypted and filtered by the engine (`shared_media::pass`): same path, run on both ids.
use super::*;
use crate::shared::Tab;
use matrix_desktop::i18n;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::operations::{SharedItem, SharedKind, SharedState};

const PLAIN: &str = "!plain:t.invalid";
const ENCRYPTED: &str = "!sealed:t.invalid";

fn scope(id: &str) -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) } }

fn item(id: &str, kind: SharedKind) -> SharedItem {
    SharedItem { event_id: id.into(), kind, sender: "@a:t.invalid".into(), sender_name: "A".into(), ts: 1, name: id.into(), size: None, duration_ms: None, url: None, thread_root: None }
}

fn state(ids: &[&str], kind: SharedKind, more: MoreHits) -> SharedState {
    SharedState { items: ids.iter().map(|i| item(i, kind)).collect(), more, next: None, jump: None }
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
fn read(s: &mut Session, room: &str, tab: Tab, kind: SharedKind, shown: &[&str]) {
    s.open_shared(tab);
    assert!(s.handle_result(OperationResult::SharedMedia { scope: scope(room), tab: tab.list(), state: state(shown, kind, MoreHits::Available) }));
    assert_eq!(ids(s), shown, "first read shows what the engine found");
}

fn each_room(check: impl Fn(&str)) { for room in [PLAIN, ENCRYPTED] { check(room); } }

#[test]
fn shared_grid_requests_thumbnails_even_when_originals_are_disallowed() {
    use matrix_desktop::auto_download::{Kind, Limit, Network};
    for (limit, size, allowed) in [(Limit::Never, Some(1 << 20), false), (Limit::Always, Some(26 << 20), false), (Limit::Always, Some(1 << 20), true), (Limit::Always, None, false)] {
        let mut s = session(PLAIN);
        s.media_route = None;
        s.messages = Some(matrix_desktop::DemoHistory::new(scope(PLAIN), 0));
        read(&mut s, PLAIN, Tab::Photos, SharedKind::Image, &["$image"]);
        s.shared.as_mut().unwrap().visible = vec![EventId::new("$image")];
        s.shared.as_mut().unwrap().items[0].size = size;
        s.auto.0.set(Kind::Photo, Network::Wifi, limit);
        s.auto.1 = Network::Wifi;
        s.drive_media(&crate::icons::test_context());
        assert!(s.media.loading(), "the grid must still request thumbnails");
        let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(4).unwrap());
        s.media.flush(&mut tx);
        assert!(matches!(rx.try_recv(), Ok(matrix_engine::media::MediaCommand::Download { original: false, original_allowed, .. }) if original_allowed == allowed));
    }
}

#[test]
fn reopening_the_media_tab_shows_the_list_at_once_without_a_spinner() {
    each_room(|room| {
        let mut s = session(room);
        read(&mut s, room, Tab::Photos, SharedKind::Image, &["$c", "$b", "$a"]);
        s.close_shared(scope(room));
        s.open_shared(Tab::Photos);
        assert_eq!(ids(&s), ["$c", "$b", "$a"], "{room}: reopened list is empty until the engine answers");
        assert_ne!(s.shared.as_ref().unwrap().more, MoreHits::Loading, "{room}: the whole tab is a spinner again");
    });
}

#[test]
fn files_and_links_tabs_keep_their_own_list_when_reopened() {
    each_room(|room| {
        for (tab, kind) in [(Tab::Files, SharedKind::File), (Tab::Links, SharedKind::Link)] {
            let mut s = session(room);
            read(&mut s, room, tab, kind, &["$y", "$x"]);
            s.open_shared(Tab::Photos); // tab change away ...
            s.open_shared(tab); // ... and back
            assert_eq!(ids(&s), ["$y", "$x"], "{room}: {tab:?} restarts from empty");
        }
    });
}

#[test]
fn a_media_that_arrived_since_shows_up_over_the_cached_list() {
    each_room(|room| {
        let mut s = session(room);
        read(&mut s, room, Tab::Photos, SharedKind::Image, &["$b", "$a"]);
        s.close_shared(scope(room));
        s.open_shared(Tab::Photos);
        assert_eq!(ids(&s), ["$b", "$a"], "{room}: cache not shown");
        s.handle_result(OperationResult::SharedMedia { scope: scope(room), tab: SharedTab::Media, state: state(&["$new", "$b", "$a"], SharedKind::Image, MoreHits::Available) });
        assert_eq!(ids(&s), ["$new", "$b", "$a"]);
    });
}

#[test]
fn a_redacted_media_is_gone_after_the_refresh_and_never_comes_back_from_the_cache() {
    each_room(|room| {
        let mut s = session(room);
        read(&mut s, room, Tab::Photos, SharedKind::Image, &["$c", "$gone", "$a"]);
        s.close_shared(scope(room));
        s.open_shared(Tab::Photos);
        assert_eq!(ids(&s), ["$c", "$gone", "$a"], "{room}: cache not shown");
        s.handle_result(OperationResult::SharedMedia { scope: scope(room), tab: SharedTab::Media, state: state(&["$c", "$a"], SharedKind::Image, MoreHits::Available) });
        assert_eq!(ids(&s), ["$c", "$a"]);
        // The refresh replaces the cache: the next reopening must not bring the redacted one back.
        s.close_shared(scope(room));
        s.open_shared(Tab::Photos);
        assert_eq!(ids(&s), ["$c", "$a"], "{room}: the redacted media came back from the cache");
    });
}

#[test]
fn another_room_never_shows_the_cache_of_this_one() {
    let mut s = session(PLAIN);
    read(&mut s, PLAIN, Tab::Photos, SharedKind::Image, &["$a"]);
    s.close_shared(scope(PLAIN));
    s.draft_scope = Some(scope(ENCRYPTED));
    s.open_shared(Tab::Photos);
    assert!(ids(&s).is_empty());
}

fn numbered(prefix: &str, n: usize) -> Vec<String> { (0..n).map(|i| format!("{prefix}{i:03}")).collect() }

fn state_of(ids: &[String], more: MoreHits) -> SharedState {
    SharedState { items: ids.iter().enumerate().map(|(i, id)| SharedItem { ts: 1000 - i as u64, ..item(id, SharedKind::Image) }).collect(), more, next: None, jump: None }
}

fn feed(s: &mut Session, room: &str, st: SharedState) {
    s.handle_result(OperationResult::SharedMedia { scope: scope(room), tab: SharedTab::Media, state: st });
}

#[test]
fn a_failed_refresh_after_reopening_keeps_the_list_and_the_cache() {
    each_room(|room| {
        let mut s = session(room);
        read(&mut s, room, Tab::Photos, SharedKind::Image, &["$c", "$b", "$a"]);
        s.close_shared(scope(room));
        s.open_shared(Tab::Photos);
        feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Failed, next: None, jump: None });
        assert_eq!(ids(&s), ["$c", "$b", "$a"], "{room}: the list was emptied");
        assert_eq!(s.shared.as_ref().unwrap().more, MoreHits::Failed, "{room}: no Retry");
        s.close_shared(scope(room));
        s.open_shared(Tab::Photos);
        assert_eq!(ids(&s), ["$c", "$b", "$a"], "{room}: the cache was lost");
        assert_ne!(s.shared.as_ref().unwrap().more, MoreHits::Failed, "{room}: the cache keeps a failure");
    });
}

#[test]
fn a_refresh_of_the_first_window_keeps_the_deep_list_and_more_adds_no_duplicates() {
    let room = PLAIN;
    let mut s = session(room);
    let deep = numbered("$e", 90);
    s.open_shared(Tab::Photos);
    feed(&mut s, room, state_of(&deep, MoreHits::Available));
    s.close_shared(scope(room));
    s.open_shared(Tab::Photos);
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
    s.open_shared(Tab::Photos);
    assert_eq!(ids(&s), want, "the cache holds the same list");
}

#[test]
fn a_redaction_seen_while_the_panel_was_closed_is_not_shown_on_reopening() {
    each_room(|room| {
        let mut s = session(room);
        read(&mut s, room, Tab::Photos, SharedKind::Image, &["$c", "$gone", "$a"]);
        s.close_shared(scope(room));
        let mut row = crate::timeline::test_media("$gone", matrix_engine::history::MediaKind::Image, "Image", None);
        row.redacted = true;
        s.messages = Some(DemoHistory::seeded(scope(room), row));
        s.open_shared(Tab::Photos);
        assert_eq!(ids(&s), ["$c", "$a"], "{room}: the redacted media is shown until the engine answers");
        feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Failed, next: None, jump: None }); // offline
        s.close_shared(scope(room));
        s.open_shared(Tab::Photos);
        assert_eq!(ids(&s), ["$c", "$a"], "{room}: it came back from the cache");
    });
}

fn st_ts(ids: &[(&str, u64)], more: MoreHits) -> SharedState {
    SharedState { items: ids.iter().map(|(id, ts)| SharedItem { ts: *ts, ..item(id, SharedKind::Image) }).collect(), more, next: None, jump: None }
}
fn more_of(s: &Session) -> MoreHits { s.shared.as_ref().unwrap().more }
fn reopened(room: &str, held: SharedState) -> Session {
    let mut s = session(room);
    s.open_shared(Tab::Photos);
    feed(&mut s, room, held);
    s.close_shared(scope(room));
    s.open_shared(Tab::Photos);
    s
}

#[test]
fn retry_after_a_failed_refresh_keeps_the_list_and_the_cache() {
    let room = PLAIN;
    let mut s = reopened(room, st_ts(&[("$c", 30), ("$b", 20), ("$a", 10)], MoreHits::Available));
    feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Failed, next: None, jump: None });
    s.more_shared();
    feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Loading, next: None, jump: None });
    assert_eq!((ids(&s), more_of(&s)), (vec!["$c".into(), "$b".into(), "$a".into()], MoreHits::Loading));
    feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Failed, next: None, jump: None });
    s.close_shared(scope(room));
    s.open_shared(Tab::Photos);
    assert_eq!(ids(&s), ["$c", "$b", "$a"], "the cache survived");
}

#[test]
fn an_empty_first_pass_does_not_empty_a_list_found_by_a_later_pass() {
    let room = PLAIN;
    let mut s = reopened(room, st_ts(&[("$b", 20), ("$a", 10)], MoreHits::Available));
    feed(&mut s, room, SharedState { items: vec![], more: MoreHits::Available, next: None, jump: None });
    assert_eq!((ids(&s), more_of(&s)), (vec!["$b".into(), "$a".into()], MoreHits::Available));
}

#[test]
fn a_complete_answer_replaces_the_list_so_a_redacted_item_leaves() {
    let room = PLAIN;
    let mut s = reopened(room, st_ts(&[("$c", 30), ("$b", 20), ("$gone", 10)], MoreHits::None));
    feed(&mut s, room, st_ts(&[("$c", 30), ("$b", 20)], MoreHits::None));
    assert_eq!(ids(&s), ["$c", "$b"]);
    s.close_shared(scope(room));
    s.open_shared(Tab::Photos);
    assert_eq!(ids(&s), ["$c", "$b"], "not back from the cache");
    let mut s = reopened(room, st_ts(&[("$gone2", 20), ("$gone1", 10)], MoreHits::None));
    feed(&mut s, room, st_ts(&[("$new", 40)], MoreHits::None));
    assert_eq!(ids(&s), ["$new"]);
}

// The sync keeps the held lists: news reach them with no list query of the engine.
use matrix_engine::operations::SharedLive;

fn token(mut st: SharedState) -> SharedState { st.next = Some("t_older".into()); st }

/// Commands that make the engine read history: a pass from the newest page, or one more pass.
fn list_queries(s: &Session) -> usize {
    s.op_queue.iter().filter(|c| matches!(c, OperationCommand::SharedMedia { tab: Some(_), resume: None, .. } | OperationCommand::MoreSharedMedia)).count()
}

fn news(s: &mut Session, room: &str, live: SharedLive) { assert!(s.handle_result(OperationResult::SharedMediaLive { scope: scope(room), live })); }

fn added(id: &str, ts: u64) -> SharedLive {
    SharedLive { added: vec![(SharedTab::Media, SharedItem { ts, ..item(id, SharedKind::Image) })], ..Default::default() }
}

fn gone(id: &str) -> SharedLive { SharedLive { redacted: vec![id.into()], ..Default::default() } }

fn held_list(room: &str) -> Session {
    let mut s = session(room);
    s.open_shared(Tab::Photos);
    feed(&mut s, room, token(st_ts(&[("$c", 30), ("$b", 20), ("$a", 10)], MoreHits::Available)));
    s
}

#[test]
fn reopening_after_news_from_the_sync_asks_the_engine_for_no_list() {
    each_room(|room| {
        let mut s = held_list(room);
        s.close_shared(scope(room));
        news(&mut s, room, added("$new", 40));
        news(&mut s, room, gone("$b"));
        s.op_queue.clear();
        s.open_shared(Tab::Photos);
        assert_eq!(ids(&s), ["$new", "$c", "$a"], "{room}");
        assert_eq!(list_queries(&s), 0, "{room}: the list was read again");
        assert!(matches!(&s.op_queue[..], [OperationCommand::SharedMedia { resume: Some(held), .. }] if held.next.as_deref() == Some("t_older")), "{room}: older history must go on from the saved token");
        assert_eq!(more_of(&s), MoreHits::Available);
    });
}

#[test]
fn news_reach_the_open_panel_and_a_redaction_far_back_leaves_it() {
    let room = PLAIN;
    let mut s = session(room);
    let deep = numbered("$e", 90);
    s.open_shared(Tab::Photos);
    feed(&mut s, room, token(state_of(&deep, MoreHits::Available)));
    news(&mut s, room, SharedLive { redacted: vec!["$e085".into()], ..added("$new", 5000) });
    assert_eq!(ids(&s).len(), 90);
    assert_eq!((ids(&s)[0].as_str(), ids(&s).contains(&"$e085".to_owned())), ("$new", false));
    // Another tab's items and another room's news change nothing.
    news(&mut s, room, SharedLive { added: vec![(SharedTab::Files, item("$doc", SharedKind::File))], ..Default::default() });
    news(&mut s, ENCRYPTED, added("$other", 6000));
    assert_eq!(ids(&s).len(), 90);
    assert_eq!(list_queries(&s), 1, "only the first pass");
    s.close_shared(scope(room));
    s.open_shared(Tab::Photos);
    assert_eq!((ids(&s)[0].as_str(), ids(&s).len()), ("$new", 90));
}

#[test]
fn a_gap_in_the_sync_makes_the_next_opening_read_again_and_keeps_the_open_list() {
    each_room(|room| {
        let mut s = held_list(room);
        s.close_shared(scope(room));
        news(&mut s, room, SharedLive { stale: true, ..Default::default() });
        s.op_queue.clear();
        s.open_shared(Tab::Photos);
        assert!(ids(&s).is_empty(), "{room}: a list from before the gap is shown");
        assert_eq!(list_queries(&s), 1, "{room}: no new read after the gap");
        // With the panel open the gap clears the list and reads again.
        let mut s = held_list(room);
        s.op_queue.clear();
        news(&mut s, room, SharedLive { stale: true, ..Default::default() });
        assert!(!ids(&s).is_empty(), "{room}: the open list stays until the new read");
        assert_eq!(list_queries(&s), 1);
    });
}

#[test]
fn a_list_that_was_never_read_to_a_token_is_read_again_on_reopening() {
    let room = PLAIN;
    let mut s = reopened(room, st_ts(&[("$b", 20), ("$a", 10)], MoreHits::Available)); // no `next`: nothing to resume from
    s.op_queue.retain(|c| matches!(c, OperationCommand::SharedMedia { .. }));
    assert_eq!(list_queries(&s), 2, "first opening and the reopening both read");
    assert_eq!(ids(&s), ["$b", "$a"], "still shown at once");
}

#[test]
fn a_new_engine_trusts_no_held_list() {
    let room = PLAIN;
    let mut s = held_list(room);
    s.close_shared(scope(room));
    s.forget_shared_lists();
    s.op_queue.clear();
    s.open_shared(Tab::Photos);
    assert!(!ids(&s).is_empty(), "what was loaded stays on screen");
    assert_eq!(list_queries(&s), 1, "the list was not read again");
}

/// Frames of the panel as the app draws it on a screen `height` points tall, unanswered: how many further passes it asked the engine for,
/// and the texts of the last frame.
fn drawn(s: &mut Session, height: f32) -> (usize, Vec<String>) {
    s.op_queue.clear();
    let ctx = crate::icons::test_context();
    let mut texts = Vec::new();
    for _ in 0..5 {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420., height))), ..Default::default() };
        let mut output = ctx.run_ui(input, |ui| { s.shared_view(ui, 420., false, 5, &matrix_desktop::LIGHT); });
        output.textures_delta.clear();
        texts = output.shapes.iter().filter_map(|c| match &c.shape { egui::Shape::Text(t) => Some(t.galley.text().to_owned()), _ => None }).collect();
    }
    (s.op_queue.iter().filter(|c| matches!(c, OperationCommand::MoreSharedMedia)).count(), texts)
}

fn draw(s: &mut Session) -> usize { drawn(s, 700.).0 }

/// The engine's answer for `tab`: the `n` items of the tab it holds so far.
fn answer(s: &mut Session, tab: Tab, n: usize, more: MoreHits) {
    let kind = match tab { Tab::Photos => SharedKind::Image, Tab::Videos => SharedKind::Video, Tab::Files => SharedKind::File, Tab::Links => SharedKind::Link };
    let items = (0..n).map(|i| item(&format!("$n{i}"), kind)).collect();
    assert!(s.handle_result(OperationResult::SharedMedia { scope: scope(PLAIN), tab: tab.list(), state: SharedState { items, more, next: None, jump: None } }));
}

fn photos(n: usize, more: MoreHits) -> SharedState {
    state_of(&(0..n).map(|i| format!("$p{i}")).collect::<Vec<_>>(), more)
}

#[test]
fn a_page_with_nothing_of_the_tab_asks_for_the_next_one_at_a_time() {
    let mut s = session(PLAIN);
    s.open_shared(Tab::Videos);
    feed(&mut s, PLAIN, photos(40, MoreHits::Available));
    assert_eq!(draw(&mut s), 1, "no video in the page: one request, not one per frame");
    assert_eq!(s.shared.as_ref().unwrap().more, MoreHits::Loading, "the spinner, not «No results»");
    assert_eq!(draw(&mut s), 0, "one is in flight");
    feed(&mut s, PLAIN, photos(70, MoreHits::Available));
    assert_eq!(draw(&mut s), 1, "still no video: the next one");
}

#[test]
fn autoload_stops_on_a_full_screen_at_the_end_and_on_an_error() {
    let clips = |n: usize, more| SharedState { items: (0..n).map(|i| item(&format!("$v{i}"), SharedKind::Video)).collect(), more, next: None, jump: None };
    for (what, answer) in [("screen full", clips(80, MoreHits::Available)), ("history over", photos(40, MoreHits::None)), ("failed", photos(40, MoreHits::Failed))] {
        let mut s = session(PLAIN);
        s.open_shared(Tab::Videos);
        feed(&mut s, PLAIN, answer);
        assert_eq!(draw(&mut s), 0, "{what}");
    }
}

#[test]
fn passes_that_find_nothing_go_on_in_every_tab_with_no_button() {
    for tab in [Tab::Photos, Tab::Videos, Tab::Files, Tab::Links] {
        let mut s = session(PLAIN);
        s.open_shared(tab);
        for pass in 0..30 {
            answer(&mut s, tab, 0, MoreHits::Available);
            let (asked, texts) = drawn(&mut s, 700.);
            assert_eq!(asked, 1, "{tab:?}: pass {pass}");
            assert!(!texts.iter().any(|t| t == i18n::t("More results")), "{tab:?}: {texts:?}");
        }
        answer(&mut s, tab, 0, MoreHits::None);
        let (asked, texts) = drawn(&mut s, 700.);
        assert!(asked == 0 && texts.iter().any(|t| t == i18n::t("No results")), "{tab:?}: the room's start: {texts:?}");
    }
}

#[test]
fn a_round_brings_at_least_twelve_items_even_past_a_full_screen() {
    for (tab, height) in [(Tab::Photos, 200.), (Tab::Videos, 200.), (Tab::Files, 300.), (Tab::Links, 300.)] {
        let mut s = session(PLAIN);
        s.open_shared(tab);
        let mut n = 0;
        answer(&mut s, tab, n, MoreHits::Available);
        while drawn(&mut s, height).0 == 1 && n < 40 {
            n += if n % 3 == 0 { 1 } else { 2 };
            answer(&mut s, tab, n, MoreHits::Available);
        }
        assert!((12..14).contains(&n), "{tab:?}: stopped at {n}");
    }
}

#[test]
fn a_failed_pass_waits_for_retry_and_the_search_goes_on_after_it() {
    let mut s = session(PLAIN);
    s.open_shared(Tab::Videos);
    answer(&mut s, Tab::Videos, 0, MoreHits::Available);
    assert_eq!(draw(&mut s), 1);
    answer(&mut s, Tab::Videos, 0, MoreHits::Failed);
    let (asked, texts) = drawn(&mut s, 700.);
    assert!(asked == 0 && texts.iter().any(|t| t == i18n::t("Retry")), "no loop on an error: {texts:?}");
    s.more_shared(); // what «Retry» does
    answer(&mut s, Tab::Videos, 0, MoreHits::Available);
    assert_eq!(draw(&mut s), 1);
}

#[test]
fn another_tab_starts_its_own_search_and_a_closed_panel_asks_nothing() {
    let mut s = session(PLAIN);
    s.open_shared(Tab::Videos);
    feed(&mut s, PLAIN, photos(3, MoreHits::Available));
    assert_eq!(draw(&mut s), 1);
    s.open_shared(Tab::Photos);
    feed(&mut s, PLAIN, photos(3, MoreHits::Available));
    assert_eq!(draw(&mut s), 1, "three photos do not fill the screen");
    feed(&mut s, PLAIN, photos(3, MoreHits::Available));
    s.close_shared(scope(PLAIN));
    assert_eq!(draw(&mut s), 0);
}

/// What the screen reader finds on the panel.
fn says(s: &mut Session, what: &str) -> bool {
    crate::media_cards::probe::bounds(egui::vec2(420., 700.), |ui| { s.shared_view(ui, 420., false, 5, &matrix_desktop::LIGHT); })
        .iter().any(|(_, name, _)| name == i18n::t(what))
}

#[test]
fn no_results_is_said_only_once_the_room_start_is_reached() {
    for tab in [Tab::Photos, Tab::Videos, Tab::Files, Tab::Links] {
        let mut s = session(PLAIN);
        s.open_shared(tab);
        assert!(!says(&mut s, "No results"), "{tab:?}: before the first answer");
        let answer = |s: &mut Session, more| assert!(s.handle_result(OperationResult::SharedMedia { scope: scope(PLAIN), tab: tab.list(), state: state(&[], SharedKind::Image, more) }));
        answer(&mut s, MoreHits::Available);
        assert!(!says(&mut s, "No results"), "{tab:?}: older history still to read");
        answer(&mut s, MoreHits::None);
        assert!(says(&mut s, "No results"), "{tab:?}");
        assert_eq!(draw(&mut s), 0, "{tab:?}: nothing left to ask");
    }
}

#[test]
fn a_failed_pass_leaves_retry_through_a_switch_of_view_and_retry_asks_once() {
    let mut s = session(PLAIN);
    s.open_shared(Tab::Videos);
    feed(&mut s, PLAIN, photos(3, MoreHits::Failed));
    for tab in [Tab::Photos, Tab::Videos] {
        s.open_shared(tab);
        assert_eq!(draw(&mut s), 0, "{tab:?}: no retry by itself");
        assert!(says(&mut s, "Retry"), "{tab:?}");
    }
    s.op_queue.clear();
    crate::media_cards::probe::press(egui::vec2(420., 700.), Some(i18n::t("Retry")), |ui| { s.shared_view(ui, 420., false, 5, &matrix_desktop::LIGHT); });
    assert_eq!(s.op_queue.iter().filter(|c| matches!(c, OperationCommand::MoreSharedMedia)).count(), 1);
}

#[test]
fn a_late_answer_of_the_list_left_behind_does_not_touch_the_new_tab() {
    let mut s = session(PLAIN);
    s.open_shared(Tab::Videos);
    feed(&mut s, PLAIN, photos(40, MoreHits::Available));
    assert_eq!(draw(&mut s), 1);
    s.open_shared(Tab::Files);
    assert!(!s.handle_result(OperationResult::SharedMedia { scope: scope(PLAIN), tab: Tab::Videos.list(), state: photos(70, MoreHits::Available) }));
    assert!(ids(&s).is_empty());
    assert_eq!(draw(&mut s), 0, "the first read of the files is still in flight");
}

#[test]
fn switching_from_videos_to_photos_starts_a_new_round_even_with_as_many_items() {
    let mut s = session(PLAIN);
    let held = |photos: usize| {
        let mut st = state_of(&(0..10).map(|i| format!("$v{i}")).collect::<Vec<_>>(), MoreHits::Available);
        st.items.iter_mut().for_each(|i| i.kind = SharedKind::Video);
        st.items.extend(state_of(&(0..photos).map(|i| format!("$p{i}")).collect::<Vec<_>>(), MoreHits::Available).items);
        st
    };
    s.open_shared(Tab::Videos);
    feed(&mut s, PLAIN, state(&[], SharedKind::Video, MoreHits::Available));
    assert_eq!(draw(&mut s), 1, "the videos' round, from zero");
    feed(&mut s, PLAIN, held(10));
    s.open_shared(Tab::Photos);
    assert_eq!(draw(&mut s), 1, "ten photos do not fill the screen");
    // A full screen: the photos' round wants twelve more than the ten it began with, not what the videos' one wanted.
    feed(&mut s, PLAIN, held(15));
    assert_eq!(drawn(&mut s, 200.).0, 1);
}

#[test]
fn the_frame_that_asks_for_a_pass_already_draws_the_spinner() {
    let mut s = session(PLAIN);
    s.open_shared(Tab::Videos);
    feed(&mut s, PLAIN, photos(3, MoreHits::Available));
    s.op_queue.clear();
    let ctx = crate::icons::test_context();
    ctx.enable_accesskit();
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420., 700.))), ..Default::default() };
    let mut output = ctx.run_ui(input, |ui| { s.shared_view(ui, 420., false, 5, &matrix_desktop::LIGHT); });
    output.textures_delta.clear();
    assert!(s.op_queue.iter().any(|c| matches!(c, OperationCommand::MoreSharedMedia)), "this frame asks");
    let nodes = output.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes);
    assert!(nodes.into_iter().any(|(_, n)| n.role() == egui::accesskit::Role::ProgressIndicator), "no spinner on the frame of the request");
}
