//! Voice call of a direct chat, only the look: the button of the chat header (`head_button`), the bar on top of the chat while
//! a call rings out, connects or runs (`bar`) and the card of a call that comes in (`ring`). The caller owns every state and acts
//! on what is returned; nothing here talks to Matrix or to the media.
use crate::avatar::Avatar;
use crate::icons::Icon;
use crate::list::rgb;
use eframe::egui::{self, Color32, Rect, RichText, Sense, pos2, vec2};
pub use matrix_desktop::call_state::{CallError, Phase, Press};
use matrix_desktop::{DesignTokens, i18n};

const PAD: f32 = 12.;
/// The leading icon of the bar.
const LEAD: f32 = 20.;
/// The card of an incoming call in a wide window; a phone takes the width of the screen.
const CARD: f32 = 360.;
const CARD_PAD: f32 = 16.;
const PICTURE: f32 = 40.;
/// Under this width of text «Retry» is an icon.
const TEXT_MIN: f32 = 120.;

pub struct Bar<'a> {
    /// Who is on the other side.
    pub name: &'a str,
    pub phase: Phase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Accept,
    Decline,
}

/// The header button of a direct chat that can call (the caller leaves it out when the server cannot, or a call runs).
pub fn head_button(ui: &mut egui::Ui) -> bool {
    crate::icons::button(ui, Icon::Phone, false, i18n::t("Call")).clicked()
}

/// 05:12, 1:05:12.
fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// The one line of a failure.
fn error_line(e: CallError) -> &'static str {
    match e {
        CallError::NoTransport | CallError::ServerUnsupported => i18n::t("Calls are not available on this server"),
        CallError::Token | CallError::Keys | CallError::Media => i18n::t("Call failed"),
    }
}

/// The red disc that ends the call, in `slot`.
fn end(ui: &mut egui::Ui, slot: Rect, t: &DesignTokens) -> bool {
    let resp = ui.interact(slot, egui::Id::new("call-bar-end"), Sense::click());
    let radius = slot.width().min(slot.height()) / 2. - 2.;
    let hot = resp.hovered() || resp.has_focus();
    let fill = if hot { rgb(t.error).lerp_to_gamma(rgb(t.text), 0.14) } else { rgb(t.error) };
    ui.painter().circle_filled(slot.center(), radius, fill);
    if resp.has_focus() {
        ui.painter().circle_stroke(slot.center(), radius + 1., egui::Stroke::new(2., rgb(t.text)));
    }
    // The bar's own colour on the error colour: the contrast the theme test asks of error on a surface.
    crate::icons::paint(ui.painter(), slot.center(), Icon::PhoneDisconnect, true, crate::metrics::get().icon, crate::list_fill(t));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, i18n::t("End call")));
    crate::metrics::clickable(resp).clicked()
}

/// «Retry» in `rect`.
fn retry(ui: &mut egui::Ui, rect: Rect) -> bool {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight)));
    child.add(egui::Button::new(i18n::t("Retry"))).clicked()
}

/// The bar of a call, a top panel of `ui` (call it right after the header).
pub fn bar(ui: &mut egui::Ui, b: &Bar, t: &DesignTokens) -> Option<Press> {
    let mut press = None;
    let (m, high) = (crate::metrics::get(), crate::metrics::button());
    let (second, ink) = match b.phase {
        Phase::Calling => (i18n::t("Calling…").to_owned(), t.secondary),
        Phase::Connecting => (i18n::t("Connecting…").to_owned(), t.secondary),
        Phase::Talking { unreachable: true, .. } => (i18n::t("Someone can't be reached").to_owned(), t.error),
        Phase::Talking { secs, muted: false, .. } => (clock(secs), t.secondary),
        Phase::Talking { secs, muted: true, .. } => (format!("{} · {}", i18n::t("Microphone off"), clock(secs)), t.secondary),
        Phase::Failed(e) => (error_line(e).to_owned(), t.error),
    };
    let word = egui::WidgetText::from(i18n::t("Retry")).into_galley(ui, None, f32::INFINITY, egui::TextStyle::Button).size().x + 2. * ui.spacing().button_padding.x + 8.;
    let lead = PAD + LEAD + 10.;
    // Large text, a long word («Erneut versuchen»), a narrow phone: the error line keeps the room.
    let word = if ui.available_width() - lead - high - word - 2. * m.gap - PAD < TEXT_MIN { high } else { word };
    // What the buttons at the end take, each with the gap before it.
    let taken = match b.phase {
        Phase::Talking { .. } => 2. * (high + m.gap),
        Phase::Failed(_) => high + word + 2. * m.gap,
        Phase::Calling | Phase::Connecting => high + m.gap,
    };
    let room = (ui.available_width() - lead - taken - PAD).max(20.);
    let title = crate::list::one_line(ui, b.name, m.body, rgb(t.text), room);
    // Wraps (no cap): on a narrow phone or with zoom the state is never cut.
    let under = ui.painter().layout(second.clone(), egui::FontId::proportional(m.secondary + 1.), rgb(ink), room);
    let all = title.size().y + 2. + under.size().y;
    egui::Panel::top("call-bar").exact_size(high.max(all) + 12.).show_separator_line(false).frame(egui::Frame::NONE.fill(crate::list_fill(t))).show(ui, |ui| {
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1., rgb(t.border)));
        // Worked out for LTR; `flip`/`flip_pos`/`place` put each piece on its side.
        let mut right = rect.right() - PAD;
        let mut slot = |w: f32| {
            let r = Rect::from_min_size(pos2(right - w, rect.center().y - high / 2.), vec2(w, high));
            right -= w + m.gap;
            crate::dir::flip(rect, r)
        };
        match b.phase {
            Phase::Talking { muted, .. } => {
                if end(ui, slot(high), t) {
                    press = Some(Press::End);
                }
                let (icon, label) = if muted { (Icon::MicrophoneSlash, i18n::t("Turn microphone on")) } else { (Icon::Microphone, i18n::t("Turn microphone off")) };
                if crate::icons::button_at(ui, slot(high), egui::Id::new("call-bar-mic"), icon, muted, m.icon, label, None, true, 1.).clicked() {
                    press = Some(Press::Mute(!muted));
                }
            }
            Phase::Failed(_) => {
                if crate::icons::button_at(ui, slot(high), egui::Id::new("call-bar-close"), Icon::X, false, m.icon, i18n::t("Close"), None, true, 1.).clicked() {
                    press = Some(Press::Dismiss);
                }
                let again = if word > high { retry(ui, slot(word)) } else { crate::icons::button_at(ui, slot(high), egui::Id::new("call-bar-retry"), Icon::ArrowClockwise, false, m.icon, i18n::t("Retry"), None, true, 1.).clicked() };
                if again {
                    press = Some(Press::Retry);
                }
            }
            Phase::Calling | Phase::Connecting => {
                if end(ui, slot(high), t) {
                    press = Some(Press::End);
                }
            }
        }
        let (icon, tint) = if matches!(b.phase, Phase::Failed(_)) { (Icon::WarningCircle, t.error) } else { (Icon::Phone, t.accent) };
        crate::icons::paint(ui.painter(), crate::dir::flip_pos(rect, pos2(rect.left() + PAD + LEAD / 2., rect.center().y)), icon, true, LEAD, rgb(tint));
        let left = rect.left() + lead;
        let top = rect.center().y - all / 2.;
        let line = top + title.size().y + 2.;
        ui.painter().galley(crate::dir::place(rect, pos2(left, top), title.size().x), title, rgb(t.text));
        ui.painter().galley(crate::dir::place(rect, pos2(left, line), under.size().x), under, rgb(ink));
        let spoken = format!("{}, {second}", b.name);
        ui.interact(crate::dir::flip(rect, Rect::from_min_size(pos2(left, top), vec2(room, all))), egui::Id::new("call-bar-text"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
    });
    // The clock moves once a second, and only while it shows.
    if matches!(b.phase, Phase::Talking { .. }) {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
    press
}

/// Who calls.
pub struct Ring<'a> {
    pub name: &'a str,
    pub picture: &'a Avatar,
    pub initials: &'a str,
    pub color: u32,
}

/// Where the two buttons went: «Decline» first.
pub struct Drawn {
    pub answer: Option<Answer>,
    pub buttons: [Rect; 2],
    pub card: Rect,
}

/// The card of a call that comes in, over whatever is on screen: at the top, as wide as a phone, a card in a wide window.
pub fn ring(ctx: &egui::Context, r: &Ring, t: &DesignTokens) -> Drawn {
    let (m, high, safe) = (crate::metrics::get(), crate::metrics::button(), ctx.content_rect());
    let edge = if crate::layout::compact(ctx) { 8. } else { PAD };
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(CARD_PAD);
    let inner = (safe.width() - 2. * edge).min(CARD) - frame.total_margin().sum().x;
    let mut drawn = Drawn { answer: None, buttons: [Rect::NOTHING; 2], card: Rect::NOTHING };
    let area = egui::Area::new(egui::Id::new("call-ring")).order(egui::Order::Foreground).pivot(egui::Align2::CENTER_TOP).fixed_pos(pos2(safe.center().x, safe.top() + edge)).show(ctx, |ui| {
        frame.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let (row, _) = ui.allocate_exact_size(vec2(inner, PICTURE), Sense::hover());
            let face = crate::dir::flip(row, Rect::from_min_size(row.min, egui::Vec2::splat(PICTURE)));
            crate::avatar::paint(ui, face.center(), PICTURE, rgb(r.color), r.picture, r.initials, 15., rgb(t.avatar_text));
            let left = row.left() + PICTURE + PAD;
            let room = (inner - PICTURE - PAD).max(20.);
            let name = crate::list::one_line(ui, r.name, m.title, rgb(t.text), room);
            let state = crate::list::one_line(ui, i18n::t("Incoming call"), m.secondary + 1., rgb(t.secondary), room);
            let top = row.center().y - (name.size().y + 2. + state.size().y) / 2.;
            let under = top + name.size().y + 2.;
            ui.painter().galley(crate::dir::place(row, pos2(left, top), name.size().x), name, rgb(t.text));
            ui.painter().galley(crate::dir::place(row, pos2(left, under), state.size().x), state, rgb(t.secondary));
            let spoken = format!("{}, {}", i18n::t("Incoming call"), r.name);
            ui.interact(row, egui::Id::new("call-ring-text"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
            ui.add_space(PAD);
            let (row, _) = ui.allocate_exact_size(vec2(inner, high), Sense::hover());
            let each = (inner - PAD) / 2.;
            drawn.buttons = [row.min, row.min + vec2(each + PAD, 0.)].map(|at| crate::dir::flip(row, Rect::from_min_size(at, vec2(each, high))));
            let (accent, error) = (rgb(t.accent), rgb(t.error));
            // The one that turns the call away first, outlined; the filled one answers.
            if crate::invite::button(ui, drawn.buttons[0], i18n::t("Decline"), Color32::TRANSPARENT, error, error, true, t) {
                drawn.answer = Some(Answer::Decline);
            }
            if crate::invite::button(ui, drawn.buttons[1], i18n::t("Answer"), accent, rgb(t.on_accent), accent, true, t) {
                drawn.answer = Some(Answer::Accept);
            }
        });
    });
    drawn.card = area.response.rect;
    drawn
}

/// Debug builds, `GNOBBI_EGUI_VIEW=call[-out|-connecting|-muted|-failed|-unsupported|-in|-long|-in-long]`: a made-up direct chat
/// with the header button, the bar in every state and the card of an incoming call, for screenshots without an account.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("call") else { return };
    let phase = match state {
        "" => Some(Phase::Talking { secs: 312, muted: false, unreachable: false }),
        "-out" => Some(Phase::Calling),
        "-connecting" => Some(Phase::Connecting),
        "-muted" => Some(Phase::Talking { secs: 3912, muted: true, unreachable: false }),
        "-unreachable" => Some(Phase::Talking { secs: 12, muted: false, unreachable: true }),
        "-long" => Some(Phase::Talking { secs: 3912, muted: true, unreachable: false }),
        "-failed" => Some(Phase::Failed(CallError::Media)),
        "-unsupported" => Some(Phase::Failed(CallError::ServerUnsupported)),
        "-in" | "-in-long" => None,
        _ => return,
    };
    let name = if state.ends_with("-long") { "Maria Antonietta Degli Esposti Venturini (parrocchia di San Giovanni)" } else { "Anna Bianchi" };
    let initials = matrix_desktop::initials(name);
    let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
    egui::Area::new(egui::Id::new("call-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
        egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
        ui.allocate_rect(all, Sense::hover());
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
        egui::Panel::top("call-demo-header").exact_size(t.header).show_separator_line(false).frame(crate::bar(t)).show(&mut ui, |ui| crate::dir::scope(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(16.);
                let heading = crate::Heading { badge: Some((&initials, 0x4a7fb5)), pic: None, title: name, status: None, status_short: None };
                crate::head(ui, &heading, t, |ui| {
                    ui.add_space(12.);
                    crate::icons::button(ui, Icon::DotsThreeVertical, false, "");
                    crate::icons::button(ui, Icon::Info, false, "");
                    crate::icons::button(ui, Icon::MagnifyingGlass, false, "");
                    // No button while a call runs: the bar is the call.
                    if !matches!(phase, Some(Phase::Calling | Phase::Connecting | Phase::Talking { .. })) {
                        head_button(ui);
                    }
                });
            });
        }));
        if let Some(phase) = phase {
            bar(&mut ui, &Bar { name, phase }, t);
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 10))).show(&mut ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.;
            for (outgoing, text) in [(false, "Ciao, ci sentiamo dopo pranzo?"), (true, "Va bene, ti chiamo io"), (false, "Perfetto")] {
                ui.with_layout(egui::Layout::top_down(if outgoing { egui::Align::Max } else { egui::Align::Min }), |ui| {
                    egui::Frame::NONE.fill(rgb(if outgoing { t.outgoing } else { t.surface })).corner_radius(14).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text).color(rgb(t.text))).selectable(false));
                    });
                });
            }
        });
    });
    if phase.is_none() {
        ring(ctx, &Ring { name, picture: &Avatar::Missing, initials: &initials, color: 0x4a7fb5 }, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton};

    fn context() -> egui::Context {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx
    }

    fn frame(ctx: &egui::Context, size: egui::Vec2, events: Vec<Event>, draw: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), events, ..Default::default() }, draw);
        out.textures_delta.clear();
        out
    }

    fn click(at: egui::Pos2) -> [Vec<Event>; 4] {
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]]
    }

    /// Taps along the middle of the bar from its start to its end and collects what it answered.
    fn presses(width: f32, phase: Phase) -> Vec<Press> {
        let ctx = context();
        let mut seen = Vec::new();
        for i in 0..(width as usize / 10) {
            for events in click(pos2(5. + 10. * i as f32, 28.)) {
                frame(&ctx, vec2(width, 500.), events, |ui| {
                    if let Some(p) = bar(ui, &Bar { name: "Anna", phase }, &matrix_desktop::DARK)
                        && seen.last() != Some(&p)
                    {
                        seen.push(p);
                    }
                });
            }
        }
        seen
    }

    #[test]
    fn each_state_of_the_bar_has_its_own_buttons_and_no_other() {
        use Phase::*;
        for (touch, width) in [(false, 1280.), (true, 436.), (true, 291.)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            for (phase, want) in [
                (Calling, vec![Press::End]),
                (Connecting, vec![Press::End]),
                (Talking { secs: 5, muted: false, unreachable: false }, vec![Press::Mute(true), Press::End]),
                (Talking { secs: 5, muted: true, unreachable: false }, vec![Press::Mute(false), Press::End]),
                (Failed(CallError::Media), vec![Press::Retry, Press::Dismiss]),
                (Failed(CallError::NoTransport), vec![Press::Retry, Press::Dismiss]),
            ] {
                assert_eq!(presses(width, phase), want, "touch {touch} width {width} {phase:?}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// Every text painted in one frame.
    fn texts(size: egui::Vec2, mut draw: impl FnMut(&mut egui::Ui)) -> Vec<String> {
        let ctx = context();
        let mut out = vec![];
        for _ in 0..3 {
            let full = frame(&ctx, size, vec![], &mut draw);
            out = full.shapes.iter().filter_map(|s| if let egui::epaint::Shape::Text(t) = &s.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
        }
        out
    }

    #[test]
    fn the_bar_shows_the_name_and_one_line_of_state() {
        use Phase::*;
        for (phase, line) in [
            (Calling, i18n::t("Calling…").to_owned()),
            (Connecting, i18n::t("Connecting…").to_owned()),
            (Talking { secs: 312, muted: false, unreachable: false }, "05:12".to_owned()),
            (Talking { secs: 312, muted: true, unreachable: true }, i18n::t("Someone can't be reached").to_owned()),
            (Talking { secs: 3912, muted: true, unreachable: false }, format!("{} · 1:05:12", i18n::t("Microphone off"))),
            (Failed(CallError::Keys), i18n::t("Call failed").to_owned()),
            (Failed(CallError::ServerUnsupported), i18n::t("Calls are not available on this server").to_owned()),
        ] {
            let seen = texts(vec2(436., 500.), |ui| {
                bar(ui, &Bar { name: "Anna", phase }, &matrix_desktop::DARK);
            });
            // Name, state, and the word of «Retry» after a failure: nothing explains anything.
            let words: Vec<_> = seen.iter().filter(|s| s.chars().count() > 1).collect();
            assert!(seen.contains(&"Anna".to_owned()) && seen.contains(&line), "{phase:?}: {seen:?}");
            assert_eq!(words.len(), if matches!(phase, Failed(_)) { 3 } else { 2 }, "{phase:?}: {seen:?}");
        }
    }

    #[test]
    fn on_the_narrowest_phone_the_buttons_keep_their_size_and_a_long_name_stays_on_one_line() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = context();
        let screen = vec2(291., 500.);
        let name = "Maria Antonietta Degli Esposti Venturini";
        for phase in [Phase::Talking { secs: 3912, muted: true, unreachable: false }, Phase::Failed(CallError::ServerUnsupported), Phase::Calling] {
            let mut rows = 0;
            for _ in 0..3 {
                let full = frame(&ctx, screen, vec![], |ui| {
                    bar(ui, &Bar { name, phase }, &matrix_desktop::DARK);
                    let bounds = Rect::from_min_size(egui::Pos2::ZERO, screen).shrink2(vec2(PAD - 0.5, 0.));
                    crate::icons::assert_no_overlap(ui.ctx(), ui.layer_id(), bounds);
                    let rects = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
                    assert_eq!(rects.len(), if matches!(phase, Phase::Calling) { 1 } else { 2 }, "{phase:?}");
                    assert!(rects.iter().all(|r| r.height() == crate::metrics::button() && r.width() >= crate::metrics::button()), "{phase:?}: {rects:?}");
                    assert!(rects.windows(2).all(|w| (w[0].left() - w[1].right()).abs() >= crate::metrics::get().gap), "{phase:?}: {rects:?}");
                });
                rows = full.shapes.iter().find_map(|s| if let egui::epaint::Shape::Text(t) = &s.shape { t.galley.text().starts_with("Maria").then(|| t.galley.rows.len()) } else { None }).unwrap_or(0);
            }
            assert_eq!(rows, 1, "{phase:?}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    fn rung(width: f32, at: impl Fn(&Drawn) -> egui::Pos2) -> (Drawn, Option<Answer>) {
        let ctx = context();
        let who = Ring { name: "Anna", picture: &Avatar::Missing, initials: "AN", color: 0 };
        let size = vec2(width, 800.);
        let mut last = Drawn { answer: None, buttons: [Rect::NOTHING; 2], card: Rect::NOTHING };
        let mut answer = None;
        for _ in 0..3 {
            frame(&ctx, size, vec![], |ui| last = ring(ui.ctx(), &who, &matrix_desktop::DARK));
        }
        for events in click(at(&last)) {
            frame(&ctx, size, events, |ui| last = ring(ui.ctx(), &who, &matrix_desktop::DARK));
            answer = answer.or(last.answer);
        }
        (last, answer)
    }

    #[test]
    fn an_incoming_call_has_two_equal_buttons_that_decline_and_answer() {
        for (touch, width) in [(false, 1280.), (true, 436.), (true, 291.)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let (d, answer) = rung(width, |d| d.buttons[0].center());
            let [no, yes] = d.buttons;
            assert_eq!(answer, Some(Answer::Decline), "{width}");
            assert_eq!(rung(width, |d| d.buttons[1].center()).1, Some(Answer::Accept), "{width}");
            assert_eq!(rung(width, |d| pos2(d.card.center().x, d.card.top() + 20.)).1, None, "the card itself answers nothing");
            assert_eq!((no.size(), no.height()), (yes.size(), crate::metrics::button()), "{width}");
            assert!(yes.left() - no.right() >= crate::metrics::get().gap && no.left() < yes.left(), "{width}: {no:?} {yes:?}");
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 800.));
            assert!(screen.shrink(7.5).contains_rect(d.card) && d.card.width() <= CARD, "{width}: {:?}", d.card);
            assert!((d.card.center().x - screen.center().x).abs() <= 1. && d.card.top() <= 16., "{width}: {:?}", d.card);
            assert!(d.card.shrink(CARD_PAD).contains_rect(no.union(yes)), "{width}: {:?} in {:?}", no.union(yes), d.card);
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_failure_keeps_room_for_its_line_when_the_word_of_retry_would_take_it() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = context();
        let mut text = Rect::NOTHING;
        for _ in 0..2 {
            frame(&ctx, vec2(260., 500.), vec![], |ui| {
                bar(ui, &Bar { name: "Anna", phase: Phase::Failed(CallError::Media) }, &matrix_desktop::DARK);
                text = ui.ctx().read_response(egui::Id::new("call-bar-text")).map_or(Rect::NOTHING, |r| r.rect);
                assert_eq!(crate::icons::interactive_rects(ui.ctx(), ui.layer_id()).len(), 2);
            });
        }
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(text.width() >= 100., "{text:?}");
        assert_eq!(presses(260., Phase::Failed(CallError::Media)), [Press::Retry, Press::Dismiss]);
    }

    #[test]
    fn the_clock_counts_minutes_and_shows_hours_only_when_there_are() {
        assert_eq!([clock(0), clock(59), clock(312), clock(3599), clock(3912)], ["00:00", "00:59", "05:12", "59:59", "1:05:12"]);
    }
}
