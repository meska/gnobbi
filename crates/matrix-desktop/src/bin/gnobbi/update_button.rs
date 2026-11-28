//! «Nuova versione disponibile · Aggiorna»: full-width button under the room list.
use crate::list::rgb;
use eframe::egui;
use matrix_desktop::i18n::t as tr;
use matrix_desktop::{AppDirs, DesignTokens};

/// Real state and the same action as the «Update» row in settings (`start_update` holds the unsent-message guard).
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "android"))]
pub fn bar(ui: &mut egui::Ui, dirs: Option<&AppDirs>, t: &DesignTokens) {
    use matrix_desktop::update::{self, Status};
    let announced = update::self_updates().then(update::announced).flatten();
    let (working, error) = match update::status() { Status::Working => (true, None), Status::Error(l) => (false, Some(l)), _ => (false, None) };
    show(ui, announced, working, error, t, || {
        if let Some(d) = dirs { update::start_update(d.clone(), matrix_engine::lock_for_update); }
    });
}

/// No updater on this platform (macOS, iOS): nothing to draw.
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "android")))]
pub fn bar(_: &mut egui::Ui, _: Option<&AppDirs>, _: &DesignTokens) {}

/// Injection point for tests: `announced`, `working` and the error line in, `install` called on click. Draws nothing, and takes no space, without `announced`.
/// Call before the list so the bottom panel is reserved first.
pub fn show(ui: &mut egui::Ui, announced: Option<String>, working: bool, error: Option<String>, t: &DesignTokens, install: impl FnOnce()) {
    if announced.is_none() { return; }
    egui::Panel::bottom("update-button").show_separator_line(false).frame(egui::Frame::NONE.inner_margin(egui::Margin::same(4))).show(ui, |ui| {
        if let Some(line) = &error {
            ui.add(egui::Label::new(egui::RichText::new(line).color(ui.visuals().error_fg_color)).wrap());
        }
        let text = tr(if working { "Updating…" } else { "New version available · Update" });
        let button = egui::Button::new(egui::RichText::new(text).color(rgb(t.on_accent))).fill(rgb(t.accent)).truncate()
            .min_size(egui::vec2(ui.available_width(), crate::metrics::button()));
        if ui.add_enabled(!working, button).clicked() { install(); }
        if working { ui.ctx().request_repaint_after(std::time::Duration::from_millis(500)); } // the worker thread cannot wake the UI
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs one frame with a click at the bottom-left; returns install calls.
    fn run(announced: Option<&str>, working: bool) -> u32 {
        let ctx = crate::icons::test_context();
        let mut calls = 0;
        let at = egui::pos2(100., 385.);
        let click = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![], vec![click(true)], vec![click(false)]] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                show(ui, announced.map(String::from), working, None, &matrix_desktop::DARK, || calls += 1);
            });
            out.textures_delta.clear();
        }
        calls
    }

    #[test]
    fn click_installs_once_announced() {
        assert_eq!(run(Some("1.2.3"), false), 1);
    }

    #[test]
    fn nothing_without_announcement() {
        assert_eq!(run(None, false), 0);
    }

    #[test]
    fn disabled_while_working() {
        assert_eq!(run(Some("1.2.3"), true), 0);
    }
}
