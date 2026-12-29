//! «Media, files and links» clicked in a separate window (main window on «Other», window on «Bots»): it must open there, for the window's
//! room, and leave the main window alone. Behaviour only: real `chat_window::show` frames and clicks, no new field named.
//! `main.rs` (what the main window draws, its Esc and Back) is not reachable from here.
use super::*;
use crate::shared::Tab;
use matrix_engine::media::MediaCommand;
use matrix_engine::operations::{SharedItem, SharedKind, SharedState};

pub(super) type Shown = Vec<(String, egui::Pos2)>;

/// The window's Info panel open, the main window's too (on its own room), the queue empty. Returns the last frame.
pub(super) fn window_info() -> (Session, egui::Context, Shown) {
    let (mut s, ctx) = (session(), crate::icons::test_context());
    s.sidebar.select_outside_view(&other());
    s.drive_history();
    s.info_open = true;
    s.open_window(bots());
    window_frame(&ctx, &mut s, vec![]);
    s.windows.iter_mut().next().unwrap().1.info_open = true;
    window_frame(&ctx, &mut s, vec![]);
    let shown = window_frame(&ctx, &mut s, vec![]);
    assert_eq!(s.draft_scope, Some(other()), "setup: the main window is on «Other»");
    s.op_queue.clear();
    (s, ctx, shown)
}

/// The same, after the click on «Media, files and links» of the window. Fails here while the window drops the click.
fn window_media() -> (Session, egui::Context, Shown) {
    let (mut s, ctx, shown) = window_info();
    let entry = i18n::t("Media, files and links");
    let at = shown.iter().find(|(t, _)| t.ends_with(entry)).map(|(_, p)| *p).unwrap_or_else(|| panic!("{entry:?} not drawn: {shown:?}"));
    let shown = click_at(&ctx, &mut s, at);
    assert_eq!(s.shared.as_ref().map(|x| &x.scope), Some(&bots()), "BUG: «Media, files and links» clicked in the window opens nothing for the window's room");
    (s, ctx, shown)
}

/// The `SharedMedia` commands queued: (room, tab), `None` = the engine stops reading.
fn asked(s: &Session) -> Vec<(RoomScope, Option<SharedTab>)> {
    s.op_queue.iter().filter_map(|c| match c { OperationCommand::SharedMedia { scope, tab, .. } => Some((scope.clone(), *tab)), _ => None }).collect()
}

fn feed_picture(s: &mut Session) {
    let item = SharedItem { event_id: "$pic:t.invalid".into(), kind: SharedKind::Image, sender: "@a:t.invalid".into(), sender_name: "A".into(), ts: 1, name: "pic".into(), size: Some(1 << 10), duration_ms: None, url: None, thread_root: None };
    assert!(s.handle_result(OperationResult::SharedMedia { scope: bots(), tab: SharedTab::Media, state: SharedState { items: vec![item], more: MoreHits::None, next: None, jump: None } }));
}

/// The media read waiting to leave: (room, original).
fn download(s: &mut Session) -> Option<(RoomScope, bool)> {
    let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(4).unwrap());
    s.media.flush(&mut tx);
    match rx.try_recv() { Ok(MediaCommand::Download { tag, original, .. }) => Some((tag.scope().clone(), original)), _ => None }
}

pub(super) fn main_window_is_as_before(s: &Session) {
    assert_eq!((s.sidebar.selected().map(|r| r.scope.clone()), s.draft_scope.clone(), s.info_open, s.search_open), (Some(other()), Some(other()), true, false), "the main window changed");
}

#[test]
fn media_in_a_window_opens_the_four_tabs_of_the_window_room_inside_it() {
    let (mut s, ctx, shown) = window_media();
    assert_eq!(asked(&s), [(bots(), Some(SharedTab::Media))]);
    for tab in ["Photos", "Videos", "Files", "Links"] { text_at(&shown, i18n::t(tab)); }
    for (label, tab) in [("Files", Tab::Files), ("Links", Tab::Links), ("Photos", Tab::Photos)] {
        let shown = window_frame(&ctx, &mut s, vec![]);
        s.op_queue.clear();
        click_at(&ctx, &mut s, text_at(&shown, i18n::t(label)));
        assert_eq!(asked(&s), [(bots(), Some(tab.list()))], "tab {label}");
        assert_eq!(s.shared.as_ref().map(|x| (x.scope.clone(), x.tab)), Some((bots(), tab)));
    }
    for (label, tab) in [("Videos", Tab::Videos), ("Photos", Tab::Photos)] {
        let shown = window_frame(&ctx, &mut s, vec![]);
        s.op_queue.clear();
        click_at(&ctx, &mut s, text_at(&shown, i18n::t(label)));
        assert_eq!(asked(&s), [], "tab {label}: a switch asked the engine");
        assert_eq!(s.shared.as_ref().map(|x| (x.tab, x.in_window)), Some((tab, true)), "tab {label}");
    }
    main_window_is_as_before(&s);
}

#[test]
fn the_other_view_of_a_held_list_goes_to_whoever_asks_for_it() {
    let (mut s, _, _) = window_media();
    s.op_queue.clear();
    for (tab, in_window) in [(Tab::Videos, false), (Tab::Photos, true)] {
        s.open_shared_in(bots(), tab, in_window);
        assert_eq!(s.shared.as_ref().map(|x| (x.tab, x.in_window)), Some((tab, in_window)));
    }
    assert_eq!(asked(&s), []);
}

#[test]
fn media_in_a_window_survives_what_the_main_window_does() {
    let (mut s, ctx, _) = window_media();
    s.queue_lookups();
    main_window_is_as_before(&s);
    s.info_open = false;
    s.queue_lookups();
    assert_eq!(s.shared.as_ref().map(|x| x.scope.clone()), Some(bots()), "closing the main window's Info closed the window's view");
    row(&mut s, "!third:t.invalid");
    s.sidebar.select_outside_view(&scope("!third:t.invalid"));
    s.drive_history();
    s.queue_lookups();
    assert_eq!(s.shared.as_ref().map(|x| x.scope.clone()), Some(bots()), "a room change in the main window closed the window's view");
    let shown = window_frame(&ctx, &mut s, vec![]);
    text_at(&shown, i18n::t("Links"));
}

/// Nothing left open, the engine told to stop, nothing queued after that.
fn nothing_left(s: &mut Session, how: &str) {
    s.queue_lookups();
    assert!(s.shared.is_none() && s.viewer.is_none(), "{how}: an orphan view stays open");
    assert_eq!(asked(s).last(), Some(&(bots(), None)), "{how}: the engine is not told to stop");
    assert!(!s.op_queue.iter().any(|c| matches!(c, OperationCommand::MoreSharedMedia)), "{how}: a read stays queued");
}

#[test]
fn closing_the_window_info_or_the_window_leaves_nothing_behind() {
    // Info closed with the header's button.
    let (mut s, ctx, shown) = window_media();
    let info = shown.iter().find(|(t, _)| t.chars().eq([crate::icons::Icon::Info.ch()])).map(|(_, p)| *p).expect("header Info button");
    click_at(&ctx, &mut s, info);
    nothing_left(&mut s, "Info closed");
    // «‹» of the view: back to the window's Info panel.
    let (mut s, ctx, shown) = window_media();
    let back = shown.iter().find(|(t, _)| t.chars().eq([crate::icons::Icon::CaretLeft.ch()])).map(|(_, p)| *p).expect("«‹» of the view");
    let shown = click_at(&ctx, &mut s, back);
    nothing_left(&mut s, "Back");
    assert!(shown.iter().any(|(t, _)| t.ends_with(i18n::t("Media, files and links"))), "«‹» does not go back to the window's Info: {shown:?}");
    // The window itself goes away (its room left the list: the headless context sends no close request).
    let (mut s, ctx, _) = window_media();
    s.sidebar.apply_diff(RoomListDiff::Remove(bots()));
    window_frame(&ctx, &mut s, vec![]);
    assert!(s.windows.is_empty());
    nothing_left(&mut s, "window closed");
    main_window_is_as_before(&s);
}

#[test]
fn a_thumbnail_clicked_in_a_window_opens_the_viewer_there_with_the_window_room() {
    let (mut s, ctx, _) = window_media();
    s.media_route = None; // the reads stay here to be looked at
    feed_picture(&mut s);
    window_frame(&ctx, &mut s, vec![]);
    let shown = window_frame(&ctx, &mut s, vec![]);
    s.drive_media(&ctx);
    assert_eq!(download(&mut s), Some((bots(), false)), "the grid's thumbnail is asked with the window's room");
    // The first cell of the grid sits under the first tab.
    let tab = text_at(&shown, i18n::t("Photos"));
    click_at(&ctx, &mut s, tab + egui::vec2(-20., 60.));
    assert!(s.viewer.is_some(), "the click on the thumbnail opens no viewer");
    let shown = window_frame(&ctx, &mut s, vec![]);
    assert!(shown.iter().any(|(t, _)| t.chars().eq([crate::icons::Icon::DownloadSimple.ch()])), "the viewer is not drawn in the window: {shown:?}");
    assert_eq!(download(&mut s), Some((bots(), true)), "the original is asked with the window's room");
    main_window_is_as_before(&s);
}

#[test]
fn the_window_viewer_thumbnail_is_asked_with_the_window_room_never_the_main_one() {
    for room_change in [false, true] {
        let (mut s, ctx, _) = window_media();
        s.media_route = None;
        feed_picture(&mut s);
        window_frame(&ctx, &mut s, vec![]);
        let shown = window_frame(&ctx, &mut s, vec![]);
        click_at(&ctx, &mut s, text_at(&shown, i18n::t("Photos")) + egui::vec2(-20., 60.));
        assert!(s.viewer_in_window(), "setup: the viewer is the window's");
        assert_eq!(download(&mut s), Some((bots(), true)), "setup: the original leaves first");
        if room_change {
            row(&mut s, "!third:t.invalid");
            s.sidebar.select_outside_view(&scope("!third:t.invalid"));
            s.drive_history();
            s.queue_lookups();
        }
        // A cell never painted in the grid: only the viewer wants its thumbnail.
        s.shared.as_mut().unwrap().visible.clear();
        while download(&mut s).is_some() {}
        s.drive_media(&ctx);
        let reads: Vec<_> = std::iter::from_fn(|| download(&mut s)).collect();
        assert_eq!(reads, [(bots(), false)], "room change in the main window: {room_change}");
    }
}

// Regression, green before the fix: the main window's view works as it did and a window closing does not take it away.
#[test]
fn media_of_the_main_window_works_as_before_beside_a_window() {
    let (mut s, ctx, _) = window_info();
    s.open_shared(Tab::Photos);
    window_frame(&ctx, &mut s, vec![]);
    s.queue_lookups();
    assert_eq!(s.shared.as_ref().map(|x| x.scope.clone()), Some(other()));
    assert_eq!(asked(&s), [(other(), Some(SharedTab::Media))]);
    s.sidebar.apply_diff(RoomListDiff::Remove(bots()));
    window_frame(&ctx, &mut s, vec![]);
    assert!(s.windows.is_empty());
    s.queue_lookups();
    assert_eq!(s.shared.as_ref().map(|x| x.scope.clone()), Some(other()), "the window closing took the main window's view");
    s.info_open = false;
    s.queue_lookups();
    assert!(s.shared.is_none());
    assert_eq!(asked(&s).last(), Some(&(other(), None)));
}

/// «⋮» of the window: the entry opens the window's own gallery at once, and «‹» goes back to its chat, not to Info.
#[test]
fn the_menu_of_a_window_opens_its_gallery_and_back_returns_to_its_chat() {
    let (mut s, ctx, _) = window_info();
    s.windows.iter_mut().next().unwrap().1.info_open = false;
    let shown = window_frame(&ctx, &mut s, vec![]);
    let glyph = |shown: &Shown, icon: crate::icons::Icon| shown.iter().find(|(t, _)| t.chars().eq([icon.ch()])).map(|(_, p)| *p).unwrap_or_else(|| panic!("icon not drawn: {shown:?}"));
    let shown = click_at(&ctx, &mut s, glyph(&shown, crate::icons::Icon::DotsThreeVertical));
    let at = shown.iter().find(|(t, _)| t.ends_with(i18n::t("Media, files and links"))).map(|(_, p)| *p).unwrap_or_else(|| panic!("not in the menu: {shown:?}"));
    let shown = click_at(&ctx, &mut s, at);
    assert_eq!(s.window_view(), Some(&bots()));
    click_at(&ctx, &mut s, glyph(&shown, crate::icons::Icon::CaretLeft));
    assert!(s.shared.is_none(), "gallery closed");
    assert!(!s.windows.iter().next().unwrap().1.info_open, "back to the chat, not to Info");
    main_window_is_as_before(&s);
}
