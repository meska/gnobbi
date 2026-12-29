//! «Go to date» in «Media, files and links»: what the session asks for, which answers it takes and what it keeps.
use super::*;
use crate::shared::Tab;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::operations::{SharedItem, SharedJump, SharedKind, SharedLive, SharedState};

fn scope() -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:t.invalid") } }

fn item(id: &str, ts: u64) -> SharedItem {
    SharedItem { event_id: id.into(), kind: SharedKind::Image, sender: "@a:t.invalid".into(), sender_name: "A".into(), ts, name: id.into(), size: None, duration_ms: None, url: None, thread_root: None }
}

fn session() -> Session {
    let dir = std::env::temp_dir().join(format!("gnobbi-shared-jump-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    s.draft_scope = Some(scope());
    s
}

fn state(ids: &[&str], more: MoreHits, jump: Option<(u64, MoreHits)>) -> SharedState {
    let jump = jump.map(|(before_ms, newer_more)| SharedJump { before_ms, newer: (newer_more != MoreHits::None).then(|| "t_newer".into()), newer_more, anchor: None });
    SharedState { items: ids.iter().enumerate().map(|(i, id)| item(id, 1000 - i as u64)).collect(), more, next: None, jump }
}

fn feed(s: &mut Session, state: SharedState) {
    s.handle_result(OperationResult::SharedMedia { scope: scope(), tab: SharedTab::Media, state });
}

fn ids(s: &Session) -> Vec<String> { s.shared.as_ref().map(|x| x.items.iter().map(|i| i.event_id.clone()).collect()).unwrap_or_default() }

/// The gallery open on its newest page, the calendar answered and today picked; the instant asked for.
fn jumped() -> (Session, u64) {
    let mut s = session();
    s.open_shared(Tab::Photos);
    feed(&mut s, state(&["$new"], MoreHits::Available, None));
    // The per-frame lookups, as the running app does them, with the panel that holds the gallery open.
    s.info_open = true;
    s.queue_lookups();
    assert!(s.op_queue.iter().any(|c| matches!(c, OperationCommand::DateRange { .. })), "the gallery asks whether the server can");
    assert!(!s.gallery_calendar_ready());
    s.handle_result(OperationResult::DateRange { scope: scope(), result: Ok(1_000) });
    assert!(s.gallery_calendar_ready());
    s.open_gallery_calendar();
    let today = s.date.calendar.as_ref().expect("the calendar of the search").last;
    s.op_queue.clear();
    s.calendar_action(crate::calendar::Action::Day(today), false);
    let before = matrix_desktop::calendar::day_start_ms(&chrono::Local, today.succ_opt().unwrap());
    (s, before)
}

#[test]
fn a_day_picked_in_the_gallery_opens_its_list_at_the_end_of_that_day() {
    let (s, before) = jumped();
    assert!(s.date.calendar.is_none() && !s.date_view(), "the chat under the gallery stays as it was");
    assert!(s.op_queue.iter().any(|c| matches!(c, OperationCommand::JumpSharedMedia { tab: SharedTab::Media, before_ms, .. } if *before_ms == before)));
    let shared = s.shared.as_ref().unwrap();
    assert_eq!((shared.jump, shared.more, shared.tab, ids(&s).len()), (Some(before), MoreHits::Loading, Tab::Photos, 0), "the viewer can tell how the list was entered");
}

#[test]
fn only_answers_of_the_jump_are_taken_and_they_are_not_kept_for_the_next_opening() {
    let (mut s, before) = jumped();
    feed(&mut s, state(&["$late"], MoreHits::Available, None));
    assert!(ids(&s).is_empty(), "a page of the list left behind");
    feed(&mut s, state(&["$p2", "$p1"], MoreHits::None, Some((before, MoreHits::Available))));
    assert_eq!(ids(&s), ["$p2", "$p1"]);
    assert_eq!(s.shared.as_ref().unwrap().newer, MoreHits::Available);
    s.close_shared(scope());
    s.open_shared(Tab::Photos);
    assert_eq!((ids(&s), s.shared.as_ref().unwrap().jump), (vec!["$new".to_owned()], None));
}

#[test]
fn newer_pages_are_asked_one_at_a_time_and_reach_the_viewer() {
    let (mut s, before) = jumped();
    feed(&mut s, state(&["$p2", "$p1"], MoreHits::None, Some((before, MoreHits::Available))));
    s.op_queue.clear();
    s.newer_shared();
    s.newer_shared();
    assert_eq!(s.op_queue.iter().filter(|c| matches!(c, OperationCommand::NewerSharedMedia)).count(), 1);
    // The viewer on the newest picture held: the next page is asked for too.
    feed(&mut s, state(&["$p2", "$p1"], MoreHits::None, Some((before, MoreHits::Available))));
    s.op_queue.clear();
    s.open_shared_viewer(EventId::new("$p2"), false, "a".into());
    assert_eq!(s.op_queue.iter().filter(|c| matches!(c, OperationCommand::NewerSharedMedia)).count(), 1);
}

#[test]
fn a_message_that_arrives_does_not_go_on_top_of_a_list_short_of_the_live_end() {
    let (mut s, before) = jumped();
    feed(&mut s, state(&["$p2", "$p1"], MoreHits::None, Some((before, MoreHits::Available))));
    s.op_queue.clear();
    let live = SharedLive { added: vec![(SharedTab::Media, item("$live", 5000))], redacted: vec!["$p1".into()], stale: false };
    s.handle_result(OperationResult::SharedMediaLive { scope: scope(), live });
    assert_eq!(ids(&s), ["$p2"]);
    s.handle_result(OperationResult::SharedMediaLive { scope: scope(), live: SharedLive { stale: true, ..Default::default() } });
    assert!(s.op_queue.iter().all(|c| !matches!(c, OperationCommand::SharedMedia { .. })), "a gap at the live end does not throw the date away");
}

#[test]
fn a_new_engine_is_given_the_event_at_the_date_unless_it_was_redacted() {
    let (mut s, before) = jumped();
    let mut landed = state(&["$p2", "$p1"], MoreHits::None, Some((before, MoreHits::Available)));
    landed.jump.as_mut().unwrap().anchor = Some(item("$at", before));
    let held = |s: &mut Session| {
        s.op_queue.clear();
        s.forget_shared_lists();
        s.op_queue.iter().find_map(|c| match c { OperationCommand::SharedMedia { resume: Some(held), .. } => held.jump.as_ref().map(|j| j.anchor.as_ref().map(|i| i.event_id.clone())), _ => None })
    };
    feed(&mut s, landed);
    assert_eq!(held(&mut s), Some(Some("$at".into())));
    s.handle_result(OperationResult::SharedMediaLive { scope: scope(), live: SharedLive { redacted: vec!["$at".into()], ..Default::default() } });
    assert_eq!(held(&mut s), Some(None));
}

#[test]
fn a_new_engine_goes_on_from_the_tokens_of_the_jump() {
    let (mut s, before) = jumped();
    feed(&mut s, state(&["$p2", "$p1"], MoreHits::None, Some((before, MoreHits::Available))));
    s.op_queue.clear();
    s.forget_shared_lists();
    assert!(s.op_queue.iter().any(|c| matches!(c, OperationCommand::SharedMedia { resume: Some(held), .. } if held.jump.as_ref().is_some_and(|j| j.before_ms == before && j.newer.as_deref() == Some("t_newer")) && held.items.len() == 2)));
}
