//! What the keyboard is told about secret and exact fields, and that pasted text arrives unchanged. Dummy secrets only.
use eframe::egui;
use egui::IMEPurpose;

/// Capitals, single and double hyphens, both quotes, leading, double and trailing spaces.
pub(crate) const PASTED: &str = " Zz-Test--\"Aa\" 'bB'  ... -- x ";

/// The purpose sent for each text field of the screen, walking it with Tab.
pub(crate) fn purposes(ctx: &egui::Context, mut draw: impl FnMut(&mut egui::Ui)) -> Vec<IMEPurpose> {
    let mut frame = |events: Vec<egui::Event>| {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, &mut draw);
        out.textures_delta.clear();
        out.platform_output.ime.map(|ime| ime.purpose)
    };
    frame(vec![]);
    let (mut seen, mut found) = (Vec::new(), Vec::new());
    for _ in 0..32 {
        frame([true, false].map(|pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: Default::default() }).into());
        let purpose = frame(vec![]);
        if let (Some(id), Some(purpose)) = (ctx.memory(|m| m.focused()), purpose)
            && !seen.contains(&id)
        {
            seen.push(id);
            found.push(purpose);
        }
    }
    found
}

/// What Android is told once Tab has focused the first field of the screen.
pub(crate) fn keyboard_told(ctx: &egui::Context, mut draw: impl FnMut(&mut egui::Ui)) -> Option<i32> {
    let mut focus = crate::autofill::KeyboardFocus::default();
    let tab = [true, false].map(|pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: Default::default() });
    for events in [vec![], tab.into(), vec![], vec![]] {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            draw(ui);
            focus.tell(ui.ctx());
        });
        out.textures_delta.clear();
    }
    focus.told()
}

pub(crate) fn context() -> egui::Context {
    let ctx = crate::icons::test_context();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
    ctx
}

fn session(name: &str) -> (std::path::PathBuf, crate::App) {
    let dir = std::env::temp_dir().join(format!("gnobbi-exact-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let app = crate::App::new(Some(&dirs), dir.join("root"), None, None, false);
    (dir, app)
}

#[test]
fn the_address_of_a_room_to_join_is_an_exact_field() {
    let (dir, mut app) = session("join");
    let (s, ctx) = (app.session.as_mut().expect("session"), context());
    let mut form = crate::newchat::Form::default();
    form.prefill_join("#room:t.invalid");
    let found = purposes(&ctx, |ui| crate::newchat::show(ui.ctx(), s, &mut form, &matrix_desktop::LIGHT));
    assert_eq!(found, [IMEPurpose::Terminal]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_name_typed_to_delete_a_space_is_an_exact_field() {
    use matrix_domain::{AccountId, RoomId, RoomScope};
    let (dir, mut app) = session("space");
    let (s, ctx) = (app.session.as_mut().expect("session"), context());
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!space:t.invalid") };
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    let info = matrix_engine::RoomInfo { is_space: true, ..Default::default() };
    s.sidebar.apply_diff(matrix_engine::RoomListDiff::Upsert(Box::new(matrix_engine::RoomSummary { scope: scope.clone(), name: "Orto".into(), unread: 0, info })));
    s.space_delete = Some((scope, String::new()));
    let found = purposes(&ctx, |ui| crate::space::delete_window(ui.ctx(), s, &matrix_desktop::LIGHT));
    assert_eq!(found, [IMEPurpose::Terminal]);
    let _ = std::fs::remove_dir_all(dir);
}
