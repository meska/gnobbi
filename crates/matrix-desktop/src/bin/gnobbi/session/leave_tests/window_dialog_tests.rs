//! Info panel of a separate window (main window on «Other», window on «Bots»): «Edit», «Report room», «Upgrade room version» open their
//! dialog in that window, for its room, and «Status messages» filters its timeline. The main window stays where it is.
use super::window_shared_tests::{Shown, main_window_is_as_before, window_info};
use super::*;

fn upgradable(s: &mut Session) {
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: bots(), name: "Bots".into(), unread: 0, info: RoomInfo { joined_members: 2, preview: Some("x".into()), upgradable_from: Some("1".into()), room_version: Some("1".into()), ..Default::default() } })));
}

fn entry(shown: &Shown, what: &str) -> egui::Pos2 {
    shown.iter().find(|(t, _)| t.ends_with(what)).map(|(_, p)| *p).unwrap_or_else(|| panic!("{what:?} not drawn: {shown:?}"))
}

/// Clicks `what` in the window's Info panel and returns what the window draws after the dialog had its sizing frame.
fn open(s: &mut Session, ctx: &egui::Context, shown: &Shown, what: &str) -> Shown {
    click_at(ctx, s, entry(shown, what));
    window_frame(ctx, s, vec![])
}

#[test]
fn edit_in_a_window_opens_the_dialog_there_for_the_window_room() {
    let (mut s, ctx, _) = window_info();
    let edit_rights = matrix_engine::EditRights { name: true, ..Default::default() };
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: bots(), name: "Bots".into(), unread: 0, info: RoomInfo { joined_members: 2, preview: Some("x".into()), edit_rights, ..Default::default() } })));
    let shown = window_frame(&ctx, &mut s, vec![]);
    let shown = open(&mut s, &ctx, &shown, &crate::icons::Icon::PencilSimple.ch().to_string());
    assert_eq!(s.edit.as_ref().map(|e| e.scope.clone()), Some(bots()), "BUG: «Edit» clicked in the window does nothing");
    let cancel = entry(&shown, i18n::t("Cancel"));
    entry(&shown, i18n::t("Save"));
    click_at(&ctx, &mut s, cancel);
    assert!(s.edit.is_none(), "«Cancel» in the window does not close the dialog");
    main_window_is_as_before(&s);
}

#[test]
fn report_room_in_a_window_opens_the_dialog_there_for_the_window_room() {
    let (mut s, ctx, shown) = window_info();
    let shown = open(&mut s, &ctx, &shown, i18n::t("Report room"));
    assert_eq!(s.report.as_ref().map(|d| (d.scope.clone(), d.event.clone())), Some((bots(), None)), "BUG: «Report room» clicked in the window does nothing");
    click_at(&ctx, &mut s, entry(&shown, i18n::t("Cancel")));
    assert!(s.report.is_none(), "«Cancel» in the window does not close the dialog");
    main_window_is_as_before(&s);
}

#[test]
fn upgrade_in_a_window_asks_the_version_and_upgrades_without_moving_the_main_window() {
    let (mut s, ctx, _) = window_info();
    upgradable(&mut s);
    window_frame(&ctx, &mut s, vec![]);
    assert!(s.op_queue.iter().any(|c| matches!(c, OperationCommand::RecommendedRoomVersion)), "BUG: the window never asks for the recommended version");
    s.recommended_version = Some("11".into());
    let shown = window_frame(&ctx, &mut s, vec![]);
    let shown = open(&mut s, &ctx, &shown, i18n::t("Upgrade room version"));
    assert_eq!(s.upgrade.as_ref().map(|d| d.scope.clone()), Some(bots()), "BUG: «Upgrade room version» clicked in the window does nothing");
    click_at(&ctx, &mut s, entry(&shown, i18n::t("Upgrade")));
    assert!(s.op_queue.iter().any(|c| matches!(c, OperationCommand::UpgradeRoom { scope } if *scope == bots())), "the window's room is not upgraded");
    s.handle_result(OperationResult::RoomUpgraded { result: Ok(scope("!new:t.invalid")) });
    assert!(s.upgrade.is_none() && s.pending_select.is_none(), "the window's upgrade moves the main window");
    main_window_is_as_before(&s);
}

fn drawn(shown: &Shown, what: &str) -> bool {
    shown.iter().any(|(t, _)| t == what)
}

#[test]
fn the_info_panel_shows_the_room_version_only_when_it_is_known() {
    let (mut s, ctx, _) = window_info();
    upgradable(&mut s);
    let shown = window_frame(&ctx, &mut s, vec![]);
    assert!(drawn(&shown, i18n::t("Room version")) && drawn(&shown, "1"), "version not in the panel: {shown:?}");
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: bots(), name: "Bots".into(), unread: 0, info: RoomInfo { joined_members: 2, ..Default::default() } })));
    let shown = window_frame(&ctx, &mut s, vec![]);
    assert!(!drawn(&shown, i18n::t("Room version")), "unknown version, yet the row is drawn: {shown:?}");
}

#[test]
fn the_upgrade_confirmation_shows_the_current_and_the_new_version() {
    for (current, shows) in [(Some("1"), true), (None, false)] {
        let (mut s, ctx, _) = window_info();
        upgradable(&mut s);
        window_frame(&ctx, &mut s, vec![]);
        s.recommended_version = Some("11".into());
        let shown = window_frame(&ctx, &mut s, vec![]);
        let at = entry(&shown, i18n::t("Upgrade room version"));
        if current.is_none() {
            // The dialog is open and the version is gone from the list.
            click_at(&ctx, &mut s, at);
            s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: bots(), name: "Bots".into(), unread: 0, info: RoomInfo { joined_members: 2, ..Default::default() } })));
        } else {
            click_at(&ctx, &mut s, at);
        }
        window_frame(&ctx, &mut s, vec![]);
        let shown = window_frame(&ctx, &mut s, vec![]);
        assert!(drawn(&shown, i18n::t("Upgrade")), "setup: the dialog is open: {shown:?}");
        assert_eq!((drawn(&shown, "→"), drawn(&shown, "11")), (shows, shows), "current {current:?}: {shown:?}");
    }
}

#[test]
fn a_dialog_goes_with_its_window() {
    let (mut s, ctx, shown) = window_info();
    open(&mut s, &ctx, &shown, i18n::t("Report room"));
    assert!(s.report.is_some(), "setup");
    s.sidebar.apply_diff(RoomListDiff::Remove(bots()));
    window_frame(&ctx, &mut s, vec![]);
    assert!(s.windows.is_empty() && s.report.is_none(), "a dialog nobody draws is left open");
}

#[test]
fn status_messages_switched_off_filter_the_window_timeline() {
    let (mut s, ctx, _) = window_info();
    let mut row = image_row("$joined:t.invalid");
    (row.media, row.status, row.text) = (None, true, "Ann joined".into());
    s.windows.iter_mut().next().unwrap().1.messages = Some(matrix_desktop::DemoHistory::seeded(bots(), row));
    let rows = |s: &Session| s.windows.iter().next().unwrap().1.messages.as_ref().map(|m| (m.events().len(), m.hidden_status_count()));
    window_frame(&ctx, &mut s, vec![]);
    assert_eq!(rows(&s), Some((1, 0)), "setup: shown by default");
    s.status_choices.set("!bots:t.invalid", matrix_desktop::StatusChoice::Hide);
    window_frame(&ctx, &mut s, vec![]);
    assert_eq!(rows(&s), Some((0, 1)), "BUG: the window's timeline ignores «Status messages»");
    s.status_choices.set("!bots:t.invalid", matrix_desktop::StatusChoice::Show);
    window_frame(&ctx, &mut s, vec![]);
    assert_eq!(rows(&s), Some((1, 0)));
    main_window_is_as_before(&s);
}

#[test]
fn the_main_window_does_not_draw_a_window_dialog() {
    let (mut s, ctx, shown) = window_info();
    open(&mut s, &ctx, &shown, i18n::t("Report room"));
    let mut painted = 0;
    for _ in 0..2 {
        let mut out = ctx.run_ui(Default::default(), |ui| {
            crate::report::window(ui.ctx(), &mut s, None, &matrix_desktop::DARK);
            crate::upgrade::window(ui.ctx(), &mut s, None, &matrix_desktop::DARK);
            crate::roomedit::window(ui.ctx(), &mut s, None, &matrix_desktop::DARK);
        });
        out.textures_delta.clear();
        painted = out.shapes.iter().filter(|c| matches!(c.shape, egui::epaint::Shape::Text(_))).count();
    }
    assert!(s.report.is_some() && painted == 0, "the main window draws the window's dialog");
}
