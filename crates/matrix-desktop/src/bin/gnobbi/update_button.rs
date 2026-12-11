//! «Nuova versione disponibile · Aggiorna»: full-width button under the room list.
use crate::list::rgb;
use eframe::egui;
use matrix_desktop::i18n::t as tr;
use matrix_desktop::{AppDirs, DesignTokens};

/// Real state and the same action as the «Update» row in settings (`start_update` holds the unsent-message guard).
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos"))]
fn updater_bar(ui: &mut egui::Ui, dirs: Option<&AppDirs>, t: &DesignTokens) {
    use matrix_desktop::update::{self, Status};
    // Test hook (debug/test-hooks builds only): screenshots need an offer without a signed manifest.
    let fake = matrix_desktop::hooks::var_os("GNOBBI_EGUI_FAKE_UPDATE").is_some();
    let announced = if fake { Some("0.3.0".into()) } else { update::self_updates().then(update::announced).flatten() };
    let (working, error) = match update::status() { Status::Working => (true, None), Status::Error(l) => (false, Some(l)), _ => (false, None) };
    show(ui, announced, working, error, t, || {
        if let Some(d) = dirs { update::start_update(d.clone(), matrix_engine::lock_for_update); }
    });
}

/// macOS: the Developer ID app updates itself; a store build (receipt) keeps the store button.
#[cfg(target_os = "macos")]
pub fn bar(ui: &mut egui::Ui, dirs: Option<&AppDirs>, t: &DesignTokens) {
    if matrix_desktop::update::self_updates() { updater_bar(ui, dirs, t) } else { store_bar(ui, t) }
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "android"))]
pub fn bar(ui: &mut egui::Ui, dirs: Option<&AppDirs>, t: &DesignTokens) { updater_bar(ui, dirs, t) }

#[cfg(target_os = "ios")]
pub fn bar(ui: &mut egui::Ui, _: Option<&AppDirs>, t: &DesignTokens) { store_bar(ui, t) }

/// Store builds (macOS, iOS): same button, the tap opens the store page and installs nothing.
#[cfg(any(target_os = "macos", target_os = "ios"))]
fn store_bar(ui: &mut egui::Ui, t: &DesignTokens) {
    use matrix_desktop::store_update::{self, announced};
    let a = announced();
    show(ui, a.as_ref().map(|a| a.version.clone()), false, None, t, || {
        if let Some(a) = &a { store_update::open_page(a, cfg!(target_os = "ios"), store_update::system_opener); }
    });
}

/// Injection point for tests: `announced`, `working` and the error line in, `install` called on click. Draws nothing, and takes no space, without `announced`.
/// Call before the list so the bottom panel is reserved first.
pub fn show(ui: &mut egui::Ui, announced: Option<String>, working: bool, error: Option<String>, t: &DesignTokens, install: impl FnOnce()) {
    if announced.is_none() { return; }
    egui::Panel::bottom("update-button").show_separator_line(false).frame(egui::Frame::NONE.inner_margin(egui::Margin::same(4))).show(ui, |ui| {
        if let Some(line) = &error {
            ui.add(egui::Label::new(egui::RichText::new(line).color(ui.visuals().error_fg_color)).wrap());
        }
        let text = tr(if working { "Updating…" } else { "New version available · Update" });
        let button = egui::Button::new(egui::RichText::new(text).color(rgb(t.on_notice))).fill(rgb(t.notice)).truncate()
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

    #[derive(Default)]
    struct World { announced: Option<String>, working: bool, error: Option<String>, calls: u32, skip: bool, store: bool }

    /// Rows of the chat list (list, last row), the bottom bar and the text drawn in the frame.
    struct Frame { list: egui::Rect, last_row: egui::Rect, texts: Vec<String> }

    const SCREEN: egui::Vec2 = egui::vec2(300., 400.);
    const BARS: f32 = 30.;

    /// Same order as the real list panel: bottom bars, then the update button, then the rows. Install = what `start_update` does first (working on).
    fn frame(ctx: &egui::Context, w: &mut World, events: Vec<egui::Event>) -> Frame {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)), events, ..Default::default() };
        let (mut list, mut last_row) = (egui::Rect::NOTHING, egui::Rect::NOTHING);
        let (announced, error, working) = (w.announced.clone(), w.error.clone(), w.working);
        let (calls, now_working) = (&mut w.calls, &mut w.working);
        let (skip, store) = (w.skip, w.store);
        let mut out = ctx.run_ui(input, |ui| {
            egui::Panel::bottom("bars").exact_size(BARS).show(ui, |_| {});
            if store { bar_store(ui); } else if !skip { show(ui, announced.clone(), working, error.clone(), &matrix_desktop::DARK, || { *calls += 1; *now_working = true; }); }
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                list = ui.max_rect();
                for _ in 0..3 { last_row = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.), egui::Sense::hover()).0; }
            });
        });
        out.textures_delta.clear();
        let mut texts = vec![];
        for c in &out.shapes { collect(&c.shape, &mut texts); }
        Frame { list, last_row, texts }
    }

    fn collect(s: &egui::Shape, texts: &mut Vec<String>) {
        match s {
            egui::Shape::Text(t) => texts.push(t.galley.text().to_string()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, texts)),
            _ => {}
        }
    }

    /// A build from a store: the updater is off, so `announced` never reaches `show` (the gate in `bar`).
    fn bar_store(ui: &mut egui::Ui) {
        let announced = Some("0.3.0".to_string()).filter(|_| false);
        show(ui, announced, false, None, &matrix_desktop::DARK, || panic!("installed from a store build"));
    }

    fn click(at: egui::Pos2) -> Vec<egui::Event> {
        let b = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        vec![egui::Event::PointerMoved(at), b(true), b(false)]
    }

    fn settled(w: &mut World) -> (egui::Context, Frame) {
        let ctx = crate::icons::test_context();
        let mut f = frame(&ctx, w, vec![]);
        for _ in 0..3 { f = frame(&ctx, w, vec![]); }
        (ctx, f)
    }

    fn announced() -> World { World { announced: Some("0.3.0".into()), ..Default::default() } }
    fn on_button(f: &Frame) -> egui::Pos2 { egui::pos2(100., f.list.bottom() + 4. + crate::metrics::button() / 2.) }

    #[test]
    fn button_sits_under_the_last_row_above_the_bars_and_a_click_installs() {
        let mut w = announced();
        let (ctx, f) = settled(&mut w);
        let h = crate::metrics::button() + 8.;
        assert!(f.last_row.bottom() <= f.list.bottom() + 0.5, "last row {:?} below list {:?}", f.last_row, f.list);
        assert!((f.list.bottom() + h - (SCREEN.y - BARS)).abs() < 1., "button must end where the bars start: list bottom {} h {h}", f.list.bottom());
        assert!(f.texts.contains(&tr("New version available · Update").to_string()), "{:?}", f.texts);
        frame(&ctx, &mut w, click(on_button(&f)));
        assert_eq!(w.calls, 1);
    }

    #[test]
    fn a_click_on_the_rows_does_not_install() {
        let mut w = announced();
        let (ctx, f) = settled(&mut w);
        frame(&ctx, &mut w, click(egui::pos2(100., f.list.bottom() - 10.)));
        assert_eq!(w.calls, 0);
    }

    #[test]
    fn without_announcement_the_list_height_is_the_one_without_the_feature() {
        let (_, none) = settled(&mut World::default());
        let (_, without) = settled(&mut World { skip: true, ..Default::default() });
        assert_eq!(none.list, without.list);
        assert_eq!(none.last_row, without.last_row);
        assert!((none.list.bottom() - (SCREEN.y - BARS)).abs() < 0.5, "empty band under the list: {:?}", none.list);
        assert!(none.texts.iter().all(|t| !t.contains(tr("Update"))), "{:?}", none.texts);
        let (_, with) = settled(&mut announced());
        assert!(with.list.height() < none.list.height(), "the button takes room only when announced");
    }

    #[test]
    fn a_double_click_during_the_install_calls_it_once() {
        let mut w = announced();
        let (ctx, f) = settled(&mut w);
        let at = on_button(&f);
        // two presses in one frame, then a second click once the state says «working»
        let mut twice = click(at);
        twice.extend(click(at));
        frame(&ctx, &mut w, twice);
        assert_eq!(w.calls, 1);
        let f2 = frame(&ctx, &mut w, vec![]);
        frame(&ctx, &mut w, click(on_button(&f2)));
        frame(&ctx, &mut w, click(on_button(&f2)));
        assert_eq!(w.calls, 1, "working: {}", w.working);
    }

    #[test]
    fn while_working_the_button_says_so_and_does_not_install() {
        let mut w = World { working: true, ..announced() };
        let (ctx, f) = settled(&mut w);
        assert!(f.texts.contains(&tr("Updating…").to_string()), "{:?}", f.texts);
        assert!(!f.texts.contains(&tr("New version available · Update").to_string()));
        frame(&ctx, &mut w, click(on_button(&f)));
        assert_eq!(w.calls, 0);
    }

    #[test]
    fn the_existing_error_line_is_shown_above_the_button_and_retry_works() {
        let line = "Update failed: error";
        let mut w = World { error: Some(tr(line).to_string()), ..announced() };
        let (ctx, f) = settled(&mut w);
        assert!(f.texts.contains(&tr(line).to_string()), "{:?}", f.texts);
        assert!(f.last_row.bottom() <= f.list.bottom() + 0.5);
        assert!((f.list.bottom() + crate::metrics::button() + 8. - (SCREEN.y - BARS)).abs() > 1., "the error line must take room too");
        frame(&ctx, &mut w, click(egui::pos2(100., SCREEN.y - BARS - 4. - crate::metrics::button() / 2.)));
        assert_eq!(w.calls, 1);
    }

    #[test]
    fn a_store_build_draws_no_button_and_keeps_the_list_height() {
        let (ctx, with_store) = settled(&mut World { store: true, ..announced() });
        let (_, plain) = settled(&mut World::default());
        assert_eq!(with_store.list, plain.list);
        assert!(with_store.texts.iter().all(|t| !t.contains(tr("Update"))));
        frame(&ctx, &mut World { store: true, ..announced() }, click(egui::pos2(100., SCREEN.y - BARS - 20.)));
    }

    /// The real `bar` on a platform with an updater: with the offer in the shared state but `self_updates()` false (no AppImage/portable build here), it must stay silent.
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "android"))]
    #[test]
    fn bar_stays_silent_when_the_build_does_not_self_update() {
        use matrix_desktop::update;
        if update::self_updates() { return; }
        let state = update::shared_state();
        state.lock().unwrap().available = Some(update::check::Offer { version: "0.3.0".into(), build: 1, url: String::new(), sha256: String::new(), size: 0 });
        let ctx = crate::icons::test_context();
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)), ..Default::default() };
        let mut list = egui::Rect::NOTHING;
        for _ in 0..3 {
            let mut out = ctx.run_ui(input.clone(), |ui| { bar(ui, None, &matrix_desktop::DARK); egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| list = ui.max_rect()); });
            out.textures_delta.clear();
        }
        state.lock().unwrap().available = None;
        assert_eq!(list, egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN), "no space taken: {list:?}");
    }
}
