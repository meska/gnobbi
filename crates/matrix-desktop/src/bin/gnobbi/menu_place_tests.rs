//! The right-click menu of a message, drawn by the real `shell` (timeline, `message_menu`): where it opens against the bubble and the pointer.
use super::*;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::operations::{MessageDetails, MessagePermissions, OperationCommand, OperationResult};

fn app() -> App {
    let dir = std::env::temp_dir().join(format!("gnobbi-menuplace-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut app = App::new(Some(&dirs), dir.join("root"), None, None, false);
    let _ = std::fs::remove_dir_all(&dir);
    let s = app.session.as_mut().expect("session");
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!room:t.invalid") };
    s.messages = Some(matrix_desktop::DemoHistory::new(scope, 40));
    app
}

fn frame(ctx: &egui::Context, app: &mut App, size: egui::Vec2, events: Vec<egui::Event>) {
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), events, ..Default::default() };
    let t = app.tokens.clone();
    ctx.run_ui(input, |ui| app.shell(ui, &t)).textures_delta.clear();
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() }
}

/// Right-clicks `at` (in points of the window) in a window of `size` points at text zoom `zoom`; the engine answers; returns (bubble, menu card)
/// in the points the app draws in, once settled, `None` if no menu opened there.
fn open(size: egui::Vec2, at: egui::Pos2, zoom: f32) -> Option<(egui::Rect, egui::Rect)> {
    let ctx = crate::icons::test_context();
    ctx.set_zoom_factor(zoom);
    let mut app = app();
    for _ in 0..6 { frame(&ctx, &mut app, size, vec![]); }
    frame(&ctx, &mut app, size, vec![egui::Event::PointerMoved(at)]);
    frame(&ctx, &mut app, size, vec![button(at, true)]);
    frame(&ctx, &mut app, size, vec![button(at, false)]);
    let s = app.session.as_mut()?;
    s.menu?;
    let Some(OperationCommand::Inspect { tag, target }) = s.ops.take_command() else { return None };
    s.ops.apply(OperationResult::Inspected { tag, target, details: Ok(MessageDetails { body: "x".into(), permissions: MessagePermissions { edit: true, reply: true, react: true, redact: true, forward: true } }) });
    for _ in 0..6 { frame(&ctx, &mut app, size, vec![]); }
    let bubble = app.session.as_ref()?.lift.as_ref()?.rect;
    let card = ctx.data(|d| d.get_temp::<egui::Rect>(crate::touch_menu::hull_id()))?;
    Some((bubble, card))
}

/// Over the bubble the block is placed for the reserved height (the emoji grid open), so the closed card sits up to that much higher.
const GRID_SLACK: f32 = 100.;

/// Zoom 1.0, 1.2, 1.5 and the smallest and largest the preferences allow (`SCALE_RANGE`): the window is `size / zoom` points.
#[test]
fn the_right_click_menu_opens_under_or_over_the_bubble_and_across_at_the_pointer() {
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    let mut bad = Vec::new();
    for zoom in [1., 1.2, 1.5, 0.8, 3.2] {
        // 3840x2160 is 1200x675 pt at zoom 3.2: the narrower windows have no timeline there.
        for native in [egui::vec2(1280., 800.), egui::vec2(900., 500.), egui::vec2(3840., 2160.)] {
            let size = native / zoom;
            for fy in [0.12, 0.3, 0.5, 0.7, 0.9] {
                for fx in [0.2, 0.4, 0.6, 0.8, 0.95] {
                    let at = egui::pos2(size.x * fx, size.y * fy);
                    let Some((bubble, card)) = open(size, at, zoom) else { continue };
                    *seen.entry(zoom.to_string()).or_default() += 1;
                    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                    let across = card.x_range().expand(24.).contains(at.x);
                    // Room under or over the bubble for the card: the card does not touch the bubble and is within 24 pt of its edge.
                    let room = window.bottom() - bubble.bottom() >= card.height() + 16. || bubble.top() - window.top() >= card.height() + 16.;
                    let beside = !room || (!card.intersects(bubble) && (card.top() - bubble.bottom()).abs().min((bubble.top() - card.bottom()).abs() - GRID_SLACK) <= 24.);
                    if !(window.contains_rect(card) && across && beside) {
                        bad.push(format!("zoom {zoom} {size:?} click {at:?}: bubble {bubble:?} card {card:?} (across {across}, beside {beside})"));
                    }
                }
            }
        }
    }
    let total: usize = seen.values().sum();
    assert!(total >= 40, "only {total} clicks hit a bubble");
    for zoom in [1., 1.2, 1.5, 0.8, 3.2] {
        assert!(seen.get(&zoom.to_string()).copied().unwrap_or(0) > 0, "no click opened a menu at zoom {zoom}: {seen:?}");
    }
    assert!(bad.is_empty(), "{} of {total} menus open away from the bubble or the pointer:\n{}", bad.len(), bad.join("\n"));
}
