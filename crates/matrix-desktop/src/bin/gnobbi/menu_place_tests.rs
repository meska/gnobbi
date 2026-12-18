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

/// Right-clicks `at` in a window of `size`; the engine answers; returns (bubble, menu card, pointer) once settled, `None` if no menu opened there.
fn open(size: egui::Vec2, at: egui::Pos2) -> Option<(egui::Rect, egui::Rect)> {
    let ctx = crate::icons::test_context();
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

#[test]
fn the_right_click_menu_opens_beside_the_bubble_and_the_pointer() {
    let mut seen = 0;
    let mut bad = Vec::new();
    for size in [egui::vec2(1280., 800.), egui::vec2(900., 500.)] {
        for fy in [0.12, 0.3, 0.5, 0.7, 0.9] {
            for fx in [0.2, 0.4, 0.6, 0.8, 0.95] {
                let at = egui::pos2(size.x * fx, size.y * fy);
                let Some((bubble, card)) = open(size, at) else { continue };
                seen += 1;
                let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                // A gap of GAP beside the bubble is the design; «near» is: within 24 pt of the bubble (above or below it, or beside it), or of the pointer.
                let near_bubble = card.expand(24.).intersects(bubble);
                let near_pointer = card.expand(24.).contains(at);
                if !(window.contains_rect(card) && near_bubble && near_pointer) {
                    bad.push(format!("{size:?} click {at:?}: bubble {bubble:?} card {card:?} (near bubble {near_bubble}, near pointer {near_pointer})"));
                }
            }
        }
    }
    assert!(seen >= 10, "only {seen} clicks hit a bubble");
    assert!(bad.is_empty(), "{} of {seen} menus open away from the bubble or the pointer:\n{}", bad.len(), bad.join("\n"));
}
