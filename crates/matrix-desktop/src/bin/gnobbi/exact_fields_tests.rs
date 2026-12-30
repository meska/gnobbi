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

pub(crate) fn context() -> egui::Context {
    let ctx = crate::icons::test_context();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
    ctx
}
