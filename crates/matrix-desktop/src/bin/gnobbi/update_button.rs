//! The update control under the room list (and in settings): «Update», download bar, «Restart to update», «Retry».
use crate::list::rgb;
use eframe::egui;
use matrix_desktop::i18n::t as tr;
use matrix_desktop::{AppDirs, DesignTokens};
use matrix_desktop::store_update::Status;

/// Real state and the same action as the «Update» row in settings (`start_update` holds the unsent-message guard).
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos"))]
fn updater_bar(ui: &mut egui::Ui, dirs: Option<&AppDirs>, t: &DesignTokens) {
    use matrix_desktop::update;
    // Test hook (debug/test-hooks builds only): screenshots need an offer, and each state of it, without a signed manifest.
    let fake = matrix_desktop::hooks::var_os("GNOBBI_EGUI_FAKE_UPDATE");
    let status = match fake.as_ref().and_then(|v| v.to_str()) {
        Some("download") => Status::Downloading { received: 45 << 20, total: Some(130 << 20) },
        Some("indeterminate") => Status::Downloading { received: 45 << 20, total: None },
        Some("verify") => Status::Verifying,
        Some("ready") => Status::Ready,
        Some("error") => Status::Error(tr("Update failed: error").into()),
        _ => update::status(),
    };
    let announced = if fake.is_some() { Some("0.3.0".into()) } else { update::self_updates().then(update::announced).flatten() };
    show(ui, announced, status, t, || {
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
    show(ui, a.as_ref().map(|a| a.version.clone()), Status::Idle, t, || {
        if let Some(a) = &a { store_update::open_page(a, cfg!(target_os = "ios"), store_update::system_opener); }
    });
}

/// Android cannot restart into the new build: the system installer takes over.
fn ready_label() -> &'static str {
    if cfg!(target_os = "android") { "Install update" } else { "Restart to update" }
}

/// Injection point for tests: `announced` and `status` in, `press` called on click. Draws nothing, and takes no space, without `announced`.
/// Call before the list so the bottom panel is reserved first.
pub fn show(ui: &mut egui::Ui, announced: Option<String>, status: Status, t: &DesignTokens, press: impl FnOnce()) {
    if announced.is_none() { return; }
    egui::Panel::bottom("update-button").show_separator_line(false).frame(egui::Frame::NONE.inner_margin(egui::Margin::same(4))).show(ui, |ui| {
        if control(ui, &status, true, t) { press(); }
    });
}

/// One control for every state, in the same place and at least as tall as a button. True when pressed.
/// `retry`: an error still has something to repeat.
pub fn control(ui: &mut egui::Ui, status: &Status, retry: bool, t: &DesignTokens) -> bool {
    let full = |ui: &mut egui::Ui, label: &str, enabled: bool| {
        let button = egui::Button::new(egui::RichText::new(tr(label)).color(rgb(t.on_notice))).fill(rgb(t.notice)).wrap()
            .min_size(egui::vec2(ui.available_width(), crate::metrics::button()));
        ui.add_enabled(enabled, button).clicked()
    };
    // The worker thread cannot wake the UI.
    if matches!(status, Status::Downloading { .. } | Status::Verifying | Status::Working) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
    }
    match status {
        Status::Idle | Status::Available { .. } => full(ui, "New version available · Update", true),
        Status::Ready => full(ui, ready_label(), true),
        Status::Working => full(ui, "Updating…", false),
        Status::Downloading { received, total } => {
            let bytes = crate::media_cards::progress_text(*received, *total);
            let text = match crate::media_cards::fraction(*received, *total) {
                Some(f) => format!("{}% · {bytes}", (f * 100.) as u32),
                None => bytes,
            };
            progress(ui, crate::media_cards::upload_fraction(*received, *total), &text, tr("Downloading update"), t);
            false
        }
        Status::Verifying => {
            progress(ui, None, tr("Verifying…"), tr("Verifying…"), t);
            false
        }
        Status::Error(line) => {
            let text = egui::RichText::new(line).color(ui.visuals().error_fg_color);
            let label = tr("Retry");
            let width = if retry { crate::metrics::button_width(ui, label) } else { 0. };
            crate::metrics::action_row(ui, text, width, |ui| retry && ui.button(label).clicked())
        }
    }
}

/// Bar (moving while there is no fraction) with its line under it; `name` is what the screen reader says.
fn progress(ui: &mut egui::Ui, fraction: Option<f32>, text: &str, name: &str, t: &DesignTokens) {
    let size = egui::vec2(ui.available_width(), crate::metrics::button());
    ui.allocate_ui_with_layout(size, crate::dir::col(), |ui| {
        ui.set_min_size(size);
        ui.spacing_mut().item_spacing.y = 2.;
        match fraction {
            Some(f) => {
                let bar = ui.add(egui::ProgressBar::new(f).desired_height(6.).fill(rgb(t.accent)));
                bar.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ProgressIndicator, true, name));
            }
            None => crate::media_cards::indeterminate_bar(ui, rgb(t.accent)),
        }
        ui.label(egui::RichText::new(text).small().color(rgb(t.secondary)));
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
                show(ui, announced.map(String::from), if working { Status::Working } else { Status::Idle }, &matrix_desktop::DARK, || calls += 1);
            });
            out.textures_delta.clear();
        }
        calls
    }

    #[derive(Default)]
    struct World { announced: Option<String>, working: bool, error: Option<String>, status: Option<Status>, calls: u32, skip: bool, store: bool }

    /// Rows of the chat list (list, last row), the bottom bar and the text drawn in the frame.
    struct Frame { list: egui::Rect, last_row: egui::Rect, texts: Vec<String> }

    const SCREEN: egui::Vec2 = egui::vec2(300., 400.);
    const BARS: f32 = 30.;

    /// Same order as the real list panel: bottom bars, then the update button, then the rows. Install = what `start_update` does first (working on).
    fn frame(ctx: &egui::Context, w: &mut World, events: Vec<egui::Event>) -> Frame {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN)), events, ..Default::default() };
        let (mut list, mut last_row) = (egui::Rect::NOTHING, egui::Rect::NOTHING);
        let announced = w.announced.clone();
        let status = w.status.clone().unwrap_or_else(|| match (&w.error, w.working) { (_, true) => Status::Working, (Some(l), _) => Status::Error(l.clone()), _ => Status::Idle });
        let (calls, now_working) = (&mut w.calls, &mut w.working);
        let (skip, store) = (w.skip, w.store);
        let mut out = ctx.run_ui(input, |ui| {
            egui::Panel::bottom("bars").exact_size(BARS).show(ui, |_| {});
            if store { bar_store(ui); } else if !skip { show(ui, announced.clone(), status.clone(), &matrix_desktop::DARK, || { *calls += 1; *now_working = true; }); }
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
        show(ui, announced, Status::Idle, &matrix_desktop::DARK, || panic!("installed from a store build"));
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

    fn in_state(status: Status) -> World { World { status: Some(status), ..announced() } }
    fn has(f: &Frame, text: &str) -> bool { f.texts.iter().any(|t| t == text) }

    #[test]
    fn a_failure_is_one_row_with_retry() {
        let line = "Update failed: error";
        let mut w = in_state(Status::Error(tr(line).to_string()));
        let (ctx, f) = settled(&mut w);
        assert!(has(&f, tr(line)) && has(&f, tr("Retry")), "{:?}", f.texts);
        assert!(!has(&f, tr("New version available · Update")), "{:?}", f.texts);
        // One row: the panel is as tall as with the plain button.
        assert_eq!(f.list, settled(&mut announced()).1.list);
        frame(&ctx, &mut w, click(egui::pos2(SCREEN.x - 24., SCREEN.y - BARS - 4. - crate::metrics::button() / 2.)));
        assert_eq!(w.calls, 1);
    }

    #[test]
    fn download_shows_percent_and_bytes_in_the_place_of_the_button() {
        let mut w = in_state(Status::Downloading { received: 45 << 20, total: Some(100 << 20) });
        let (ctx, f) = settled(&mut w);
        assert!(has(&f, "45% · 45.0 MB / 100.0 MB"), "{:?}", f.texts);
        assert!(!has(&f, tr("New version available · Update")));
        assert_eq!(f.list, settled(&mut announced()).1.list, "the list does not jump");
        frame(&ctx, &mut w, click(on_button(&f)));
        assert_eq!(w.calls, 0);
    }

    #[test]
    fn download_of_unknown_size_shows_the_bytes_alone() {
        let (_, f) = settled(&mut in_state(Status::Downloading { received: 3 << 20, total: None }));
        assert!(has(&f, "3.0 MB"), "{:?}", f.texts);
        assert!(f.texts.iter().all(|t| !t.contains('%')), "{:?}", f.texts);
    }

    #[test]
    fn verifying_says_so() {
        let (_, f) = settled(&mut in_state(Status::Verifying));
        assert!(has(&f, tr("Verifying…")), "{:?}", f.texts);
    }

    #[test]
    fn ready_offers_the_restart_and_one_press_asks_it() {
        let mut w = in_state(Status::Ready);
        let (ctx, f) = settled(&mut w);
        assert!(has(&f, tr(ready_label())), "{:?}", f.texts);
        frame(&ctx, &mut w, click(on_button(&f)));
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
