//! Offline: one line over the list and as the chat header's second line, gone on its own when the sync is back.
//! Drawn as `shell` draws it, headless.
use super::*;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};

const LINE: &str = "Waiting for network…";

fn app() -> App {
    let dir = std::env::temp_dir().join(format!("gnobbi-offline-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
    let mut app = App::new(None, dir.join("root"), None, None, false);
    let _ = std::fs::remove_dir_all(&dir);
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:t.invalid") };
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope.clone(), name: "Recipes".into(), unread: 0, info: RoomInfo { joined_members: 2, ..Default::default() } })));
    s.rest_in(&scope, 3);
    s.draft_scope = Some(scope);
    app.session = Some(s);
    app
}

/// How many times the offline line is on screen once the frames have settled.
fn lines(ctx: &egui::Context, app: &mut App, width: f32) -> usize {
    fn walk(shape: &egui::Shape, n: &mut usize) {
        match shape {
            egui::Shape::Text(t) => *n += usize::from(t.galley.text() == LINE),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, n)),
            _ => {}
        }
    }
    let t = app.tokens.clone();
    let mut n = 0;
    // Past the slide between list and chat, where both pages are drawn.
    for _ in 0..6 {
        std::thread::sleep(std::time::Duration::from_millis(80));
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| app.shell(ui, &t));
        out.textures_delta.clear();
        n = 0;
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut n));
    }
    n
}

fn offline_then_back(width: f32, list_open: bool, shown: usize) {
    let ctx = crate::icons::test_context();
    let mut app = app();
    lines(&ctx, &mut app, width);
    app.list_open = list_open;
    for (status, want) in [(RoomSyncStatus::Ready, 0), (RoomSyncStatus::SyncFailed, shown), (RoomSyncStatus::Ready, 0)] {
        app.session.as_mut().unwrap().sync = Some(status);
        assert_eq!(lines(&ctx, &mut app, width), want, "width {width}, list_open {list_open}, after {}", if status == RoomSyncStatus::Ready { "Ready" } else { "SyncFailed" });
    }
}

#[test]
fn phone_list_says_offline_until_the_sync_is_back() {
    offline_then_back(436., true, 1);
}

#[test]
fn phone_chat_says_offline_until_the_sync_is_back() {
    offline_then_back(436., false, 1);
}

#[test]
fn desktop_says_offline_over_the_list_and_in_the_chat() {
    offline_then_back(1280., false, 2);
}
