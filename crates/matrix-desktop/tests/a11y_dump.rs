//! GNOBBI_EGUI_A11Y_DUMP format: roles, labels, rects in points, parents; password value never written.
use eframe::egui::{self, Context, RawInput, Rect, pos2, vec2};

#[test]
fn dump_has_rects_parents_and_hides_passwords() {
    let ctx = Context::default();
    ctx.keep_accesskit_update();
    let (mut user, mut pass) = ("alice".to_string(), "hunter2".to_string());
    for _ in 0..2 {
        let input = RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            ui.add(egui::TextEdit::singleline(&mut user));
            ui.add(egui::TextEdit::singleline(&mut pass).password(true));
            ui.add_enabled(false, egui::Button::new("Accedi"));
        });
        out.textures_delta.clear();
    }
    let tree = ctx.last_accesskit_update().expect("tree kept");
    let v = matrix_desktop::a11y_dump::to_json(&tree, 2.0, (400.0, 300.0));
    assert_eq!(v["pixels_per_point"], 2.0);
    assert_eq!(v["window"]["w"], 400.0);
    let nodes = v["nodes"].as_array().unwrap();
    let find = |role: &str| nodes.iter().find(|n| n["role"] == role).unwrap_or_else(|| panic!("no {role}: {v}"));
    let text = find("TextInput");
    assert_eq!(text["value"], "alice");
    assert!(text["rect"]["w"].as_f64().unwrap() > 0.0 && text["rect"]["x"].is_number());
    assert!(text["parent"].is_string() && text["id"].is_string());
    assert!(find("PasswordInput")["value"].is_null());
    assert_eq!(find("Button")["disabled"], true);
    assert!(!v.to_string().contains("hunter2"));
    assert!(nodes.iter().any(|n| n["parent"].is_null()), "root has no parent");
}
