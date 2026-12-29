//! «Media, files and links» across a trip to the background (items, scroll and viewer stay) and across a termination
//! (room, tab and position come back, from identifiers only).
use super::*;
use crate::shared::Tab;
use eframe::egui;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::operations::{SharedItem, SharedKind, SharedLive, SharedState};
use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};

const ROOM: &str = "!g:t.invalid";

fn scope() -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(ROOM) } }

fn state(from: usize, to: usize, more: MoreHits) -> SharedState {
    let item = |i: usize| SharedItem { event_id: format!("$m{i:03}"), kind: SharedKind::Image, sender: "@a:t.invalid".into(), sender_name: "A".into(), ts: 100_000 - i as u64, name: "secret.png".into(), size: None, duration_ms: None, url: None, thread_root: None };
    SharedState { items: (from..to).map(item).collect(), more, next: Some("t".into()), jump: None }
}

fn session(dir: &std::path::Path) -> Session {
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
    s.account = Some(AccountId::new(1));
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(), name: "G".into(), unread: 0, info: RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() } })));
    s
}

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("gnobbi-shared-resume-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

fn feed(s: &mut Session, st: SharedState) {
    assert!(s.handle_result(OperationResult::SharedMedia { scope: scope(), tab: SharedTab::Media, state: st }));
}

/// Draws the panel on a phone-sized screen; returns the media on screen, first one first.
fn draw(ctx: &egui::Context, s: &mut Session, frames: usize) -> Vec<String> {
    for _ in 0..frames {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(390., 700.))), predicted_dt: 0.1, ..Default::default() };
        let mut more = false;
        let mut out = ctx.run_ui(input, |ui| {
            let Some(st) = s.shared.as_mut() else { return };
            more |= crate::shared::show(ui, st, &Default::default(), None, &Default::default(), 3, &matrix_desktop::LIGHT).more;
        });
        out.textures_delta.clear();
        if more { s.more_shared(); }
    }
    s.shared.as_ref().map(|x| x.visible.iter().map(|e| e.as_str().to_owned()).collect()).unwrap_or_default()
}

/// The panel open on 90 photos, scrolled to the middle.
fn scrolled(s: &mut Session, ctx: &egui::Context) -> Vec<String> {
    s.draft_scope = Some(scope());
    s.info_open = true;
    s.open_shared(Tab::Photos);
    feed(s, state(0, 90, MoreHits::Available));
    draw(ctx, s, 2);
    s.shared.as_mut().unwrap().reveal = Some(EventId::new("$m045"));
    let seen = draw(ctx, s, 30);
    assert!(seen.iter().any(|i| i == "$m045") && !seen.iter().any(|i| i == "$m000"), "scrolled to the middle: {seen:?}");
    seen
}

#[test]
fn back_from_the_background_keeps_the_items_and_the_scroll() {
    let d = dir("suspend");
    let (mut s, ctx) = (session(&d), crate::icons::test_context());
    let before = scrolled(&mut s, &ctx);
    s.reconnect(&AppDirs { config: d.join("c"), data: d.join("d"), cache: d.join("k") }, d.join("root"), None).expect("reconnect");
    assert_eq!(s.shared.as_ref().unwrap().items.len(), 90, "the list is emptied");
    assert_eq!(draw(&ctx, &mut s, 3), before);
    // The new engine reads the newest window: two photos arrived while away.
    let mut news = state(0, 20, MoreHits::Available);
    for (n, id) in ["$n1", "$n0"].into_iter().enumerate() {
        let mut item = news.items[0].clone();
        (item.event_id, item.ts) = (id.into(), 200_000 - n as u64);
        news.items.insert(n, item);
    }
    feed(&mut s, news);
    assert_eq!(s.shared.as_ref().unwrap().items.len(), 92);
    let after = draw(&ctx, &mut s, 3);
    assert!(before.iter().take(3).all(|i| after.contains(i)), "new photos above moved the view: {before:?} {after:?}");
    assert!(!after.iter().any(|i| i == "$n1"), "{after:?}");
}

#[test]
fn a_sync_gap_with_the_panel_open_keeps_the_list_until_the_new_read() {
    let d = dir("gap");
    let (mut s, ctx) = (session(&d), crate::icons::test_context());
    let before = scrolled(&mut s, &ctx);
    s.op_queue.clear();
    assert!(s.handle_result(OperationResult::SharedMediaLive { scope: scope(), live: SharedLive { stale: true, ..Default::default() } }));
    assert_eq!(s.op_queue.iter().filter(|c| matches!(c, OperationCommand::SharedMedia { resume: None, tab: Some(_), .. })).count(), 1);
    feed(&mut s, SharedState { items: Vec::new(), more: MoreHits::Loading, next: None, jump: None });
    assert_eq!(draw(&ctx, &mut s, 3), before);
}

#[test]
fn after_a_termination_the_room_tab_and_position_come_back_from_identifiers_only() {
    let d = dir("killed");
    let (mut s, ctx) = (session(&d), crate::icons::test_context());
    s.restore_or_remember_room();
    assert!(s.open_room(&scope()));
    let before = scrolled(&mut s, &ctx);
    s.shared.as_mut().unwrap().direct = true;
    s.restore_or_remember_room();
    let saved = std::fs::read_to_string(d.join("root/shared_view")).expect("nothing saved");
    assert!(saved.lines().all(|l| l == ROOM || l == "photos" || l == "direct" || l.starts_with('$') || l.parse::<u64>().is_ok()) && !saved.contains("secret"), "{saved}");
    drop(s);

    let (mut s, ctx) = (session(&d), crate::icons::test_context());
    assert!(s.shared.is_none());
    s.restore_or_remember_room();
    s.draft_scope = s.sidebar.selected().map(|r| r.scope.clone());
    s.restore_or_remember_room();
    assert!(s.info_open && s.shared.as_ref().is_some_and(|x| x.tab == Tab::Photos), "panel not reopened");
    assert!(s.direct_gallery(false), "opened from the menu, «back» still goes to the chat");
    // A phone starts on the list, and «back» closes what is above the room: not the panel that has just come back.
    let mut app = crate::App::new(None, d.join("root"), None, None, false);
    app.session = Some(s);
    ctx.run_ui(egui::RawInput::default(), |ui| { app.side_on_top_now(ui, true); }).textures_delta.clear();
    assert!(!app.list_open, "the list covers the restored panel");
    let mut s = app.session.take().unwrap();
    assert!(s.shared.is_some(), "the first frame of a phone closed the restored panel");
    // The newest window only: the anchor is further back, so older pages are asked until it is in.
    feed(&mut s, state(0, 20, MoreHits::Available));
    draw(&ctx, &mut s, 3);
    s.restore_or_remember_room();
    assert_eq!(std::fs::read_to_string(d.join("root/shared_view")).unwrap(), saved, "lost while still loading");
    // A page comes only when it is asked for.
    assert!(serve(&ctx, &mut s, 20) > 0);
    let after = draw(&ctx, &mut s, 1);
    assert_eq!(after.first(), before.first(), "{before:?} {after:?}");
    // Closed by the user: nothing comes back next time.
    s.close_shared(scope());
    s.restore_or_remember_room();
    assert!(!d.join("root/shared_view").exists());
}

const OTHER: &str = "!h:t.invalid";

fn other() -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(OTHER) } }

fn add_other(s: &mut Session) {
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: other(), name: "H".into(), unread: 0, info: RoomInfo { joined_members: 2, preview: Some("x".into()), ..Default::default() } })));
}

/// Draws for a while, answering each `MoreSharedMedia` with 20 items more than the `held` ones; returns the pages asked.
fn serve(ctx: &egui::Context, s: &mut Session, mut held: usize) -> usize {
    let mut pages = 0;
    for _ in 0..60 {
        draw(ctx, s, 1);
        if s.op_queue.iter().any(|c| matches!(c, OperationCommand::MoreSharedMedia)) {
            s.op_queue.clear();
            (pages, held) = (pages + 1, held + 20);
            feed(s, state(0, held, MoreHits::Available));
        }
    }
    pages
}

/// A start with `saved` on disk and `last` as the room on screen at the last run.
fn started(d: &std::path::Path, saved: &str, last: &str) -> (Session, egui::Context) {
    drop(session(d));
    std::fs::write(d.join("root/shared_view"), saved).unwrap();
    std::fs::write(d.join("root/last_room"), last).unwrap();
    let mut s = session(d);
    add_other(&mut s);
    (s, crate::icons::test_context())
}

/// The frames of a start: the room comes back, the composer follows it, then the panel.
fn settle(s: &mut Session) {
    for _ in 0..3 {
        s.restore_or_remember_room();
        s.draft_scope = s.sidebar.selected().map(|r| r.scope.clone());
    }
}

#[test]
fn a_saved_item_that_left_the_list_ends_the_search_at_its_date() {
    // The item was between $m045 and $m046; without a date (older file, broken line) nothing is searched past the first read.
    for (name, date, most) in [("dated", "\n99955", 2), ("undated", "", 0), ("broken", "\nsoon", 0)] {
        let d = dir(&format!("gone-{name}"));
        let (mut s, ctx) = started(&d, &format!("{ROOM}\nphotos\n$gone\n{date}"), ROOM);
        settle(&mut s);
        feed(&mut s, state(0, 20, MoreHits::Available));
        let pages = serve(&ctx, &mut s, 20);
        assert_eq!(pages, most, "{name}: pages asked");
        s.restore_or_remember_room();
        let saved = std::fs::read_to_string(d.join("root/shared_view")).unwrap_or_default();
        assert!(!saved.contains("$gone"), "{name}: {saved}");
    }
}

#[test]
fn news_above_leave_the_first_photo_on_screen_in_every_frame() {
    for news in [3usize, 6] {
        let d = dir(&format!("news-{news}"));
        let (mut s, ctx) = (session(&d), crate::icons::test_context());
        let before = scrolled(&mut s, &ctx);
        s.reconnect(&AppDirs { config: d.join("c"), data: d.join("d"), cache: d.join("k") }, d.join("root"), None).expect("reconnect");
        draw(&ctx, &mut s, 3);
        let mut window = state(0, 20, MoreHits::Available);
        for n in 0..news {
            let mut item = window.items[n].clone();
            (item.event_id, item.ts) = (format!("$n{n}"), 200_000 - n as u64);
            window.items.insert(n, item);
        }
        feed(&mut s, window);
        for frame in 0..5 {
            assert_eq!(draw(&ctx, &mut s, 1).first(), before.first(), "{news} new, frame {frame}");
        }
    }
}

/// One frame of the links tab; returns where each of its names is painted inside the list's clip.
fn links_frame(ctx: &egui::Context, s: &mut Session) -> Vec<(String, f32)> {
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(390., 700.))), predicted_dt: 0.1, ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| {
        let Some(st) = s.shared.as_mut() else { return };
        crate::shared::show(ui, st, &Default::default(), None, &Default::default(), 3, &matrix_desktop::LIGHT);
    });
    out.textures_delta.clear();
    out.shapes.iter().filter_map(|c| match &c.shape {
        egui::Shape::Text(t) if t.galley.text().starts_with("link ") && c.clip_rect.contains(t.pos) => Some((t.galley.text().to_owned(), t.pos.y)),
        _ => None,
    }).collect()
}

#[test]
fn news_above_leave_the_links_where_they_are_in_every_frame() {
    let link = |id: String, ts: u64| SharedItem { name: format!("link {id}"), event_id: id, kind: SharedKind::Link, sender: "@a:t.invalid".into(), sender_name: "A".into(), ts, size: None, duration_ms: None, url: None, thread_root: None };
    let page = |ids: Vec<SharedItem>| SharedState { items: ids, more: MoreHits::Available, next: None, jump: None };
    let old = |to: usize| (0..to).map(|i| link(format!("$m{i:03}"), 100_000 - i as u64)).collect::<Vec<_>>();
    let d = dir("links");
    let (mut s, ctx) = (session(&d), crate::icons::test_context());
    s.draft_scope = Some(scope());
    s.info_open = true;
    s.open_shared(Tab::Links);
    let put = |s: &mut Session, st| assert!(s.handle_result(OperationResult::SharedMedia { scope: scope(), tab: SharedTab::Links, state: st }));
    put(&mut s, page(old(60)));
    links_frame(&ctx, &mut s);
    s.shared.as_mut().unwrap().restore("$m030", None);
    for _ in 0..4 { links_frame(&ctx, &mut s); }
    let before = links_frame(&ctx, &mut s);
    assert!(before.iter().any(|(n, _)| n == "link $m030"), "{before:?}");
    let mut window: Vec<_> = (0..3).map(|n| link(format!("$n{n}"), 200_000 - n as u64)).collect();
    window.extend(old(20));
    put(&mut s, page(window));
    for frame in 0..5 {
        assert_eq!(links_frame(&ctx, &mut s), before, "frame {frame}");
    }
}

#[test]
fn a_panel_saved_for_one_room_never_opens_over_another() {
    let saved = format!("{ROOM}\nphotos\n$m045\n\n99955");
    // The last room is another one; the user opens another before the restore; the user leaves and comes back to it.
    for (name, last, picks) in [("last-is-other", OTHER, vec![]), ("user-opens-other", ROOM, vec![other()]), ("user-went-elsewhere", ROOM, vec![other(), scope()])] {
        let d = dir(name);
        let (mut s, _) = started(&d, &saved, last);
        for pick in picks { assert!(s.open_room(&pick)); }
        settle(&mut s);
        assert!(s.shared.is_none() && !s.info_open, "{name}: panel opened");
        assert!(!d.join("root/shared_view").exists(), "{name}: file kept");
    }
}

#[test]
fn the_panel_of_a_room_no_longer_on_screen_is_not_saved() {
    let d = dir("left");
    let (mut s, ctx) = (session(&d), crate::icons::test_context());
    add_other(&mut s);
    s.restore_or_remember_room();
    assert!(s.open_room(&scope()));
    scrolled(&mut s, &ctx);
    s.restore_or_remember_room();
    assert!(d.join("root/shared_view").exists());
    assert!(s.sidebar.select_outside_view(&other()));
    s.restore_or_remember_room();
    assert!(s.shared.is_some(), "the check below is about a panel still held");
    assert!(!d.join("root/shared_view").exists());
}
