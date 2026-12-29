//! The translation bar under the room header, only the look: `show` draws a `TopBar` and returns what was pressed,
//! for the caller to hand to `Run::press`. `chat_entry` is the chat menu entry that brings a hidden bar back.
//! Nothing here translates, downloads or saves.
#![cfg_attr(not(any(debug_assertions, test)), expect(dead_code))] // until the bar is wired: only the demo draws it

use super::top_bar::{Action, Phase, TopBar, targets};
use crate::icons::Icon;
use crate::list::rgb;
use crate::transcription::Download;
use eframe::egui::{self, Rect, Sense, pos2, vec2};
use matrix_desktop::{DesignTokens, i18n};

const PAD: f32 = crate::metrics::BAR_MARGIN as f32;
/// Air above and below a label that takes more than one line.
const AIR: f32 = 6.;
const BAR_ID: &str = "translate-bar";
const ROW_ID: &str = "translate-bar-row";
const MORE_ID: &str = "translate-bar-more";
const RETRY_ID: &str = "translate-bar-retry";
const CANCEL_ID: &str = "translate-bar-cancel";

fn translate_to(code: &str) -> String {
    i18n::t("Translate to {language}").replace("{language}", crate::transcription::language_name(code))
}

fn never(code: &str) -> String {
    i18n::t("Don't translate {language}").replace("{language}", crate::transcription::language_name(code))
}

/// A word that is pressed, in the accent colour and as tall as the bar: lit under the pointer, ringed with the keyboard on it.
fn word(ui: &mut egui::Ui, rect: Rect, id: &str, galley: std::sync::Arc<egui::Galley>, spoken: &str, t: &DesignTokens) -> egui::Response {
    let resp = crate::metrics::clickable(ui.interact(rect, egui::Id::unique(id), Sense::click()));
    lit(ui, &resp, t);
    ui.painter().galley(rect.center() - galley.size() / 2., galley, rgb(t.accent));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, spoken));
    resp
}

fn lit(ui: &egui::Ui, resp: &egui::Response, t: &DesignTokens) {
    if resp.is_pointer_button_down_on() || (resp.hovered() && crate::mobile::hover(ui.ctx())) {
        ui.painter().rect_filled(resp.rect, 0., rgb(t.input));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(resp.rect, 0., ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
}

/// The bar, a top panel of `ui`: call it right after the header and the pinned bar. One line, as tall as a button;
/// a label that does not fit goes on a second line and the bar grows with it.
pub fn show(ui: &mut egui::Ui, bar: &TopBar, t: &DesignTokens) -> Option<Action> {
    let (m, side, rtl) = (crate::metrics::get(), crate::metrics::button(), crate::dir::rtl());
    let original = i18n::t("Show original");
    // The icon, what the row says, its colour, and what a press on the row does.
    let (icon, said, ink, press) = match &bar.phase {
        Phase::Offer => (Some(Icon::Globe), translate_to(bar.to), t.accent, Some(Action::Translate)),
        Phase::Missing(models) => (Some(Icon::DownloadSimple), Download::Translation(models).label(), t.accent, Some(Action::Download)),
        Phase::Downloading(n) => (Some(Icon::DownloadSimple), i18n::t("Download {n} %").replace("{n}", &n.to_string()), t.secondary, None),
        // The ring takes the place of the icon.
        Phase::Translating => (None, original.to_owned(), t.accent, Some(Action::ShowOriginal)),
        Phase::Translated => (Some(Icon::Globe), original.to_owned(), t.accent, Some(Action::ShowOriginal)),
        Phase::Failed => (Some(Icon::WarningCircle), i18n::t("Translation failed").to_owned(), t.error, None),
    };
    let spoken = if bar.phase == Phase::Translating { format!("{}, {said}", i18n::t("In progress")) } else { said.clone() };
    // Laid out before the panel: what stands at the end decides the room of the label, and the label the height of the bar.
    let font = egui::FontId::proportional(m.body);
    let retry = (bar.phase == Phase::Failed).then(|| ui.painter().layout_no_wrap(i18n::t("Retry").to_owned(), font.clone(), rgb(t.accent)));
    let end = match &bar.phase {
        Phase::Missing(_) => 2. * side,
        Phase::Failed => side + retry.as_ref().map_or(0., |g| g.size().x + 2. * m.pad_x),
        _ => side,
    };
    let lead = PAD + m.icon + m.gap;
    let room = (ui.available_width() - lead - m.gap - end - 4.).max(20.);
    let mut job = egui::text::LayoutJob::simple(said, font, rgb(ink), room);
    job.halign = if rtl { egui::Align::RIGHT } else { egui::Align::LEFT };
    let label = ui.painter().layout_job(job);
    let mut action = None;
    egui::Panel::top(BAR_ID).exact_size(side.max(label.size().y + 2. * AIR)).show_separator_line(false).frame(egui::Frame::NONE.fill(crate::list_fill(t))).show(ui, |ui| {
        let rect = ui.max_rect();
        // Worked out for LTR; `flip`/`flip_pos`/`place` put each piece on its side.
        let slot = |n: f32| crate::dir::flip(rect, Rect::from_center_size(pos2(rect.right() - 4. - side * (n + 0.5), rect.center().y), egui::Vec2::splat(side)));
        let row = crate::dir::flip(rect, Rect::from_min_max(rect.min, pos2(rect.right() - 4. - end, rect.bottom())));
        // The row first: what is drawn on it stays above its light.
        if press.is_some() {
            let resp = crate::metrics::clickable(ui.interact(row, egui::Id::unique(ROW_ID), Sense::click()));
            lit(ui, &resp, t);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &spoken));
            if resp.clicked() { action = press; }
        } else {
            ui.interact(row, egui::Id::unique(ROW_ID), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
        }
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1., rgb(t.border)));
        if let Phase::Downloading(n) = bar.phase {
            let done = Rect::from_min_size(pos2(rect.left(), rect.bottom() - 2.), vec2(rect.width() * f32::from(n.min(100)) / 100., 2.));
            ui.painter().rect_filled(crate::dir::flip(rect, done), 0., rgb(t.accent));
        }
        let mark = crate::dir::flip_pos(rect, pos2(rect.left() + PAD + m.icon / 2., rect.center().y));
        match icon {
            Some(icon) => crate::icons::paint(ui.painter(), mark, icon, false, m.icon, rgb(ink)),
            None => {
                let time = crate::loading::motion(ui);
                crate::loading::ring(ui, mark, m.icon / 2. - 2., 1., time, t);
                if time.is_some() { ui.ctx().request_repaint(); }
            }
        }
        // A galley aligned to the end hangs from its right edge.
        let at = crate::dir::place(rect, pos2(rect.left() + lead, rect.center().y - label.size().y / 2.), label.size().x) + vec2(if rtl { label.size().x } else { 0. }, 0.);
        ui.painter().galley(at, label, rgb(ink));

        match &bar.phase {
            Phase::Missing(_) | Phase::Downloading(_) => {
                if crate::icons::button_at(ui, slot(0.), egui::Id::unique(CANCEL_ID), Icon::X, false, m.icon, i18n::t("Cancel"), None, true, 1.).clicked() {
                    action = Some(Action::Cancel);
                }
                if let Phase::Missing(models) = &bar.phase {
                    crate::transcription::info(&mut ui.new_child(egui::UiBuilder::new().max_rect(slot(1.))), &Download::Translation(models));
                }
            }
            _ => {
                if let Some(galley) = retry {
                    let r = Rect::from_min_max(pos2(rect.right() - 4. - end, rect.top()), pos2(rect.right() - 4. - side, rect.bottom()));
                    if word(ui, crate::dir::flip(rect, r), RETRY_ID, galley, i18n::t("Retry"), t).clicked() { action = Some(Action::Retry); }
                }
                let more = crate::icons::button_at(ui, slot(0.), egui::Id::unique(MORE_ID), Icon::CaretDown, false, m.icon, i18n::t("More"), None, true, 1.);
                if let Some(picked) = menu(&more, bar, t) { action = Some(picked); }
            }
        }
    });
    action
}

/// The menu of the caret at the end: the languages to translate into (the one in use checked), then «Don't translate <from>» and «Hide».
fn menu(more: &egui::Response, bar: &TopBar, t: &DesignTokens) -> Option<Action> {
    let mut action = None;
    // The transparent margin keeps the menu 8 pt from the edge of the screen, like the room menu.
    egui::Popup::menu(more).frame(egui::Frame::popup(&more.ctx.global_style()).outer_margin(8)).show(|ui| crate::dir::popup(ui, |ui| {
        crate::list::menu_style(ui);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        crate::list::menu_title(ui, Icon::Globe, i18n::t("Translate to"), t);
        ui.scope(|ui| {
            ui.style_mut().visuals.indent_has_left_vline = false;
            ui.indent("translate-into", |ui| {
                for code in targets(bar.from) {
                    // The check slot is always there (invisible when not chosen), so the names line up.
                    let mut job = crate::list::item_job(Icon::Check, crate::transcription::language_name(code), None, t);
                    if code != bar.to { job.sections[0].format.color = egui::Color32::TRANSPARENT; }
                    let entry = ui.button(job);
                    entry.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, code == bar.to, crate::transcription::language_name(code)));
                    if entry.clicked() { action = Some(Action::Into(code)); }
                }
            });
        });
        crate::list::menu_divider(ui, None, t);
        if crate::list::menu_item(ui, Icon::X, &never(bar.from), None, t).clicked() { action = Some(Action::Never); }
        if crate::list::menu_item(ui, Icon::EyeSlash, i18n::t("Hide"), None, t).clicked() { action = Some(Action::Hide); }
        if action.is_some() { ui.close(); }
    }));
    action
}

/// The entry of the chat menu («⋮» of the header) that brings a hidden bar back; true when picked.
/// Draw it only when `translate_hidden` has the room, after «Media, files and links».
pub fn chat_entry(ui: &mut egui::Ui, t: &DesignTokens) -> bool {
    crate::list::menu_item(ui, Icon::Globe, i18n::t("Show translation bar"), None, t).clicked()
}

/// Debug builds, GNOBBI_EGUI_VIEW=translate-bar-<offer|missing|missing2|downloading|translating|translated|failed>[-pinned][-menu],
/// or translate-bar-chat-menu: a made-up room with the bar under its header (and under the pinned bar), for screenshots without an
/// account. English into the language of the interface. The bar answers presses and walks through its states.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    use matrix_desktop::models::MODELS;
    thread_local!(static BAR: std::cell::RefCell<Option<Option<TopBar>>> = const { std::cell::RefCell::new(None) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("translate-bar-") else { return };
    let has = |word: &str| state.split('-').any(|w| w == word);
    let pair = |ids: &[&str]| MODELS.iter().filter(|m| ids.contains(&m.id)).collect::<Vec<_>>();
    BAR.with_borrow_mut(|bar| {
        let bar = bar.get_or_insert_with(|| {
            let to = crate::msg_translate::served(i18n::current()).filter(|to| *to != "en").unwrap_or("it");
            let phase = match state.split('-').next().unwrap_or_default() {
                "missing" => Phase::Missing(pair(&["opus-mt-en-it"])),
                "missing2" => Phase::Missing(pair(&["opus-mt-fr-en", "opus-mt-en-it"])),
                "downloading" => Phase::Downloading(42),
                "translating" => Phase::Translating,
                "translated" => Phase::Translated,
                "failed" => Phase::Failed,
                "chat" => return None,
                _ => Phase::Offer,
            };
            Some(TopBar { from: "en", to, phase })
        });
        let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
        egui::Area::new(egui::Id::unique("translate-bar-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
            egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
            ui.allocate_rect(all, Sense::hover());
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
            let mut chat_menu = None;
            egui::Panel::top("translate-bar-demo-header").exact_size(t.header).show_separator_line(false).frame(egui::Frame::NONE.fill(crate::list_fill(t))).show(&mut ui, |ui| {
                let r = ui.max_rect();
                crate::avatar::paint(ui, pos2(r.left() + 32., r.center().y), 32., rgb(0x4a7fb5), &crate::avatar::Avatar::Missing, "J", 13., rgb(t.avatar_text));
                ui.painter().text(pos2(r.left() + 60., r.center().y), egui::Align2::LEFT_CENTER, "John Miller", egui::FontId::proportional(14.), rgb(t.text));
                let side = crate::metrics::button();
                let dots = Rect::from_center_size(pos2(r.right() - 4. - side / 2., r.center().y), egui::Vec2::splat(side));
                chat_menu = Some(crate::icons::button_at(ui, dots, egui::Id::unique("translate-bar-demo-dots"), Icon::DotsThreeVertical, false, crate::metrics::get().icon, i18n::t("More"), None, true, 1.));
            });
            if has("pinned") {
                let (pins, current) = crate::pinned::fixture("", None);
                crate::pinned::bar(&mut ui, &pins, current, t);
            }
            if let Some(chat_menu) = chat_menu.filter(|_| bar.is_none()) {
                if has("menu") { egui::Popup::open_id(ctx, egui::Popup::default_response_id(&chat_menu)); }
                let mut back = false;
                egui::Popup::menu(&chat_menu).frame(egui::Frame::popup(&ctx.global_style()).outer_margin(8)).show(|ui| crate::dir::popup(ui, |ui| {
                    crate::list::menu_style(ui);
                    crate::list::menu_item(ui, Icon::Paperclip, i18n::t("Media, files and links"), None, t);
                    back = chat_entry(ui, t);
                    crate::list::menu_divider(ui, None, t);
                    crate::list::menu_item(ui, Icon::SignOut, i18n::t("Leave"), Some(rgb(t.error)), t);
                    if back { ui.close(); }
                }));
                if back { *bar = Some(TopBar { from: "en", to: "it", phase: Phase::Offer }); }
            }
            let Some(shown) = bar else { return };
            let action = show(&mut ui, shown, t);
            if has("menu") && ctx.cumulative_pass_nr() < 3 { egui::Popup::open_id(ctx, egui::Id::unique(MORE_ID).with("popup")); }
            match action {
                Some(Action::Translate | Action::Retry) => shown.phase = Phase::Translating,
                Some(Action::ShowOriginal | Action::Cancel) => shown.phase = Phase::Offer,
                Some(Action::Download) => shown.phase = Phase::Downloading(42),
                Some(Action::Into(to)) => (shown.to, shown.phase) = (to, Phase::Translated),
                Some(Action::Never | Action::Hide) => *bar = None,
                None => {}
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_desktop::models::MODELS;

    fn context() -> egui::Context {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx
    }

    /// A few frames of the bar, the last ones with `events`: what was pressed.
    fn run(ctx: &egui::Context, screen: egui::Vec2, bar: &TopBar, events: Vec<Vec<egui::Event>>) -> Option<Action> {
        let mut action = None;
        for frame in std::iter::repeat_n(Vec::new(), 3).chain(events) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, screen)), events: frame, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                action = action.or(show(ui, bar, &matrix_desktop::DARK));
                crate::icons::assert_no_overlap(ui.ctx(), ui.layer_id(), ui.ctx().content_rect());
            });
            out.textures_delta.clear();
        }
        action
    }

    fn tap(at: egui::Pos2) -> Vec<Vec<egui::Event>> {
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        vec![vec![egui::Event::PointerMoved(at)], vec![press(true)], vec![press(false)], vec![]]
    }

    #[test]
    fn every_state_fits_from_a_narrow_phone_to_a_desktop_and_each_press_is_its_own() {
        let rect = |ctx: &egui::Context, id: &str| ctx.read_response(egui::Id::unique(id)).map(|r| r.rect);
        let models = || MODELS.iter().filter(|m| ["opus-mt-fr-en", "opus-mt-en-it"].contains(&m.id)).collect::<Vec<_>>();
        for touch in [false, true] {
            crate::mobile::FORCE_TOUCH.set(touch);
            // 291 pt is a 436 pt phone at zoom 150.
            for screen in [vec2(291., 520.), vec2(436., 860.), vec2(1280., 800.)] {
                for (phase, row, end) in [
                    (Phase::Offer, Some(Action::Translate), None),
                    (Phase::Missing(models()), Some(Action::Download), Some((CANCEL_ID, Action::Cancel))),
                    (Phase::Downloading(42), None, Some((CANCEL_ID, Action::Cancel))),
                    (Phase::Translating, Some(Action::ShowOriginal), None),
                    (Phase::Translated, Some(Action::ShowOriginal), None),
                    (Phase::Failed, None, Some((RETRY_ID, Action::Retry))),
                ] {
                    let what = format!("touch {touch} {screen:?} {phase:?}");
                    let (ctx, bar) = (context(), TopBar { from: "en", to: "it", phase });
                    assert_eq!(run(&ctx, screen, &bar, vec![]), None, "{what}");
                    let words = rect(&ctx, ROW_ID).unwrap();
                    let whole = Rect::from_x_y_ranges(0.0..=screen.x, words.y_range());
                    assert!(words.left() == 0. && whole.height() >= crate::metrics::button(), "{what}: {whole:?}");
                    assert_eq!(run(&ctx, screen, &bar, tap(words.left_center() + vec2(60., 0.))), row, "row, {what}");
                    if let Some((id, action)) = end {
                        let r = rect(&ctx, id).unwrap();
                        assert!(r.width() >= crate::metrics::button().min(r.height()) && whole.contains_rect(r), "{what}: {r:?}");
                        assert_eq!(run(&ctx, screen, &bar, tap(r.center())), Some(action), "end, {what}");
                    }
                    // The menu or the X: always one, 4 pt from the edge.
                    let last = rect(&ctx, MORE_ID).or(rect(&ctx, CANCEL_ID)).unwrap();
                    assert!(last.right() == screen.x - 4. && last.width() == crate::metrics::button(), "{what}: {last:?}");
                }
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }
}
