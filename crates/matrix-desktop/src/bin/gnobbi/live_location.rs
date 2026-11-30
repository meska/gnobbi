//! Live location, only the look: the buttons of the position dialog with «Share live» and its duration (`actions`), the bar on
//! top of a room while a share runs (`banner`) and the bubble of a share (`bubble`). The caller owns every state and acts on
//! what is returned; nothing here reads a position, starts or stops a share. The map is the still preview of `place`.
#![cfg_attr(not(debug_assertions), allow(dead_code))] // drawn before it is connected: only the dialog's buttons are in use
use crate::icons::Icon;
use crate::list::{one_line, rgb};
use eframe::egui::{self, Rect, RichText, Sense, Vec2, pos2, vec2};
use matrix_desktop::{DesignTokens, SafeWebUrl, i18n};
use matrix_domain::Fix;

const PAD: f32 = 12.;
/// Radius of the state dot.
const DOT: f32 = 5.;

/// How long a live share lasts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Min15,
    Hour1,
    Hours8,
}

impl Span {
    pub const ALL: [Span; 3] = [Span::Min15, Span::Hour1, Span::Hours8];

    pub fn secs(self) -> u64 {
        match self {
            Span::Min15 => 15 * 60,
            Span::Hour1 => 3600,
            Span::Hours8 => 8 * 3600,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Span::Min15 => i18n::t("15 min"),
            Span::Hour1 => i18n::t("1 h"),
            Span::Hours8 => i18n::t("8 h"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Active,
    /// The share runs but no position leaves (the app is not in front).
    Paused,
    /// Stopped or expired.
    Ended,
}

/// What the position dialog was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Cancel,
    /// The point once.
    Send,
    Live(Span),
}

/// The bar of a room in which the user shares.
pub struct Banner<'a> {
    pub state: State,
    /// When the share ends, as the timeline writes a time; empty leaves the line out.
    pub until: &'a str,
    /// «Stop» was pressed and the answer is awaited: the button is off.
    pub stopping: bool,
}

/// One share in the timeline.
pub struct Live<'a> {
    pub state: State,
    /// The last position; none before the first one arrives.
    pub fix: Option<Fix>,
    /// Time of the last position, as the timeline writes a time; empty leaves it out.
    pub updated: &'a str,
    /// The user's own share: it gets «Stop».
    pub own: bool,
    pub stopping: bool,
}

/// The three durations, one row, the chosen one filled.
pub fn spans(ui: &mut egui::Ui, span: &mut Span, t: &DesignTokens) {
    const GAP: f32 = 6.;
    let size = vec2(((ui.available_width() - 2. * GAP) / 3.).floor(), crate::metrics::button());
    ui.horizontal(|ui| {
        calm(ui);
        ui.spacing_mut().item_spacing.x = GAP;
        for s in Span::ALL {
            let on = *span == s;
            let mut button = egui::Button::new(RichText::new(s.label()).color(rgb(if on { t.on_accent } else { t.text }))).selected(on).min_size(size);
            if on {
                button = button.fill(rgb(t.accent));
            }
            if ui.add(button).clicked() {
                *span = s;
            }
        }
    });
}

/// The buttons under the position dialog. `ready` = there is a point to send. `live` = the room and the device can share live:
/// then the buttons stack, «Send current location» first, the duration and «Share live» under a line. Without it, the row of before.
pub fn actions(ui: &mut egui::Ui, ready: bool, live: bool, span: &mut Span, t: &DesignTokens) -> Option<Press> {
    let high = crate::metrics::button();
    let accent = |text: &str| egui::Button::new(RichText::new(text).color(rgb(t.on_accent))).fill(rgb(t.accent));
    let mut press = None;
    if !(live && ready) {
        ui.horizontal_wrapped(|ui| {
            if ui.add(egui::Button::new(i18n::t("Cancel")).min_size(vec2(0., high))).clicked() {
                press = Some(Press::Cancel);
            }
            if ready && ui.add(accent(i18n::t("Send")).min_size(vec2(0., high))).clicked() {
                press = Some(Press::Send);
            }
        });
        return press;
    }
    let wide = vec2(ui.available_width(), high);
    ui.scope(|ui| {
        calm(ui);
        ui.spacing_mut().item_spacing.y = 8.;
        if ui.add_sized(wide, accent(i18n::t("Send current location"))).clicked() {
            press = Some(Press::Send);
        }
        ui.separator();
        spans(ui, span, t);
        if ui.add_sized(wide, egui::Button::new(i18n::t("Share live"))).clicked() {
            press = Some(Press::Live(*span));
        }
        if ui.add_sized(wide, egui::Button::new(i18n::t("Cancel"))).clicked() {
            press = Some(Press::Cancel);
        }
    });
    press
}

/// A focused or pressed button keeps the hover fill and its ring: the app's accent fill would hide light or red words.
fn calm(ui: &mut egui::Ui) {
    let w = &mut ui.visuals_mut().widgets;
    w.active.weak_bg_fill = w.hovered.weak_bg_fill;
    w.active.bg_fill = w.hovered.bg_fill;
}

/// The state at a glance: a ringed accent dot while live, the pause sign, an empty ring once ended.
fn dot(painter: &egui::Painter, c: egui::Pos2, state: State, t: &DesignTokens) {
    match state {
        State::Active => {
            painter.circle_filled(c, DOT, rgb(t.accent));
            painter.circle_stroke(c, DOT + 3., egui::Stroke::new(1.5, rgb(t.accent).gamma_multiply(0.45)));
        }
        State::Paused => crate::icons::paint(painter, c, Icon::Pause, true, 2. * DOT + 6., rgb(t.secondary)),
        State::Ended => {
            painter.circle_stroke(c, DOT, egui::Stroke::new(1.5, rgb(t.secondary)));
        }
    }
}

/// «Stop» filling `rect`, off while `stopping`. A screen reader hears what it stops.
fn stop(ui: &mut egui::Ui, rect: Rect, stopping: bool, t: &DesignTokens) -> bool {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight)));
    calm(&mut child);
    if stopping {
        child.disable();
    }
    let resp = child.add(egui::Button::new(RichText::new(i18n::t("Stop")).color(rgb(t.error))));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !stopping, i18n::t("Stop sharing live location")));
    resp.clicked()
}

/// The bar of a room in which the user shares live, a top panel of `ui` (call it right after the header); nothing once ended.
/// True when «Stop» was pressed.
pub fn banner(ui: &mut egui::Ui, b: &Banner, t: &DesignTokens) -> bool {
    if b.state == State::Ended {
        return false;
    }
    let mut stopped = false;
    let (m, high, rtl) = (crate::metrics::get(), crate::metrics::button(), crate::dir::rtl());
    let second = match b.state {
        State::Paused => i18n::t("Paused").to_owned(),
        _ if !b.until.is_empty() => i18n::t("Until {time}").replace("{time}", b.until),
        _ => String::new(),
    };
    // Laid out before the panel: with large text the title takes a second line and the bar grows with it.
    let word = egui::WidgetText::from(i18n::t("Stop")).into_galley(ui, None, f32::INFINITY, egui::TextStyle::Button).size().x;
    let wide = word + 2. * ui.spacing().button_padding.x + 8.;
    let lead = PAD + 2. * (DOT + 3.) + 10.;
    let room = (ui.available_width() - lead - 8. - wide - PAD).max(20.);
    let mut job = egui::text::LayoutJob::simple(i18n::t("Live location").to_owned(), egui::FontId::proportional(m.body), rgb(t.text), room);
    job.wrap.max_rows = 2;
    job.halign = if rtl { egui::Align::RIGHT } else { egui::Align::LEFT };
    let title = ui.painter().layout_job(job);
    let under = (!second.is_empty()).then(|| one_line(ui, &second, m.secondary + 1., rgb(t.secondary), room));
    let all = title.size().y + under.as_ref().map_or(0., |g| 2. + g.size().y);
    egui::Panel::top("live-location-banner").exact_size(high.max(all) + 12.).show_separator_line(false).frame(egui::Frame::NONE.fill(crate::list_fill(t))).show(ui, |ui| {
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1., rgb(t.border)));
        // Worked out for LTR; `flip`/`flip_pos`/`place` put each piece on its side.
        let button = Rect::from_min_size(pos2(rect.right() - PAD - wide, rect.center().y - high / 2.), vec2(wide, high));
        stopped = stop(ui, crate::dir::flip(rect, button), b.stopping, t);
        dot(ui.painter(), crate::dir::flip_pos(rect, pos2(rect.left() + PAD + DOT + 3., rect.center().y)), b.state, t);
        let left = rect.left() + lead;
        let top = rect.center().y - all / 2.;
        let text = Rect::from_min_size(pos2(left, top), vec2(room, all));
        let line = top + title.size().y + 2.;
        // A galley aligned to the end hangs from its right edge.
        let at = crate::dir::place(rect, pos2(left, top), title.size().x) + vec2(if rtl { title.size().x } else { 0. }, 0.);
        ui.painter().galley(at, title, rgb(t.text));
        if let Some(g) = under {
            ui.painter().galley(crate::dir::place(rect, pos2(left, line), g.size().x), g, rgb(t.secondary));
        }
        let spoken = if second.is_empty() { i18n::t("Live location").to_owned() } else { format!("{}, {second}", i18n::t("Live location")) };
        ui.interact(crate::dir::flip(rect, text), egui::Id::unique("live-location-banner-text"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
    });
    stopped
}

/// The line under the map: the dot, the state and the time of the last position; «Live location · Ended» once over.
fn status(ui: &mut egui::Ui, live: &Live, side: f32, t: &DesignTokens) {
    ui.set_max_width(ui.available_width().min(side));
    let m = crate::metrics::get();
    let (first, second) = match live.state {
        State::Active => (i18n::t("Live"), live.updated),
        State::Paused => (i18n::t("Paused"), live.updated),
        State::Ended => (i18n::t("Live location"), ""),
    };
    let more = if live.state == State::Ended { i18n::t("Ended").to_owned() } else if second.is_empty() { String::new() } else { i18n::t("Updated {time}").replace("{time}", second) };
    let mut job = egui::text::LayoutJob::default();
    job.append(first, 0., egui::TextFormat::simple(egui::FontId::proportional(m.body), rgb(t.text)));
    if !more.is_empty() {
        job.append(&more, 6., egui::TextFormat::simple(egui::FontId::proportional(m.secondary + 1.), rgb(t.secondary)));
    }
    // One label: it wraps under itself on a narrow bubble and the bubble stays as wide as its words.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.;
        let (r, _) = ui.allocate_exact_size(vec2(2. * (DOT + 3.), m.body + 4.), Sense::hover());
        dot(ui.painter(), r.center(), live.state, t);
        ui.add(egui::Label::new(job).wrap().selectable(false));
    });
}

/// The bubble's content. `id` is the event of the share, `inner` the room the bubble allows. While the share runs: the map
/// on its last position (shown after a tap, as every map), the state line and, on the user's own share, «Stop». Once ended
/// only the line: no map is asked for a share that is over. True when «Stop» was pressed.
pub fn bubble(ui: &mut egui::Ui, id: &str, live: &Live, inner: f32, open: &mut Option<SafeWebUrl>, t: &DesignTokens) -> bool {
    let side = inner.clamp(120., 300.);
    if live.state == State::Ended {
        ui.scope(|ui| status(ui, live, side, t));
        return false;
    }
    let shown = match &live.fix {
        Some(fix) => crate::place::preview(ui, id, fix, inner, open, t),
        None => {
            let (rect, resp) = ui.allocate_exact_size(vec2(side, side * 0.6), Sense::hover());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, i18n::t("Waiting for location")));
            ui.painter().rect_filled(rect, 8., rgb(t.selected));
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, i18n::t("Waiting for location"), egui::FontId::proportional(13.), rgb(t.secondary));
            false
        }
    };
    ui.scope(|ui| status(ui, live, side, t));
    if shown && let Some(url) = crate::tiles::credit(ui, 11.) {
        *open = Some(url);
    }
    if !live.own {
        return false;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(side, crate::metrics::button()), Sense::hover());
    stop(ui, rect, live.stopping, t)
}

/// Debug builds, GNOBBI_EGUI_VIEW=live-location[-paused|-ended]: a made-up room with the bar and bubbles in every state, for
/// screenshots without an account (the dialog is `location-live`). GNOBBI_EGUI_MAP=1 shows the maps without the tap.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("live-location") else { return };
    let fix = Fix::new(45.4642, 9.19, Some(12.));
    let live = |state, fix, updated, own, stopping| Live { state, fix, updated, own, stopping };
    // The bar, then (outgoing, time, share).
    let (bar, bubbles) = match state {
        "-paused" => (Some(Banner { state: State::Paused, until: "18:30", stopping: false }), vec![(true, "17:31", live(State::Paused, fix, "17:58", true, false)), (false, "17:40", live(State::Paused, fix, "17:52", false, false))]),
        "-ended" => (Some(Banner { state: State::Active, until: "", stopping: true }), vec![(false, "16:02", live(State::Ended, None, "", false, false)), (true, "16:10", live(State::Ended, fix, "16:25", true, false)), (true, "17:31", live(State::Active, fix, "18:04", true, true)), (false, "17:40", live(State::Active, None, "", false, false))]),
        _ => (Some(Banner { state: State::Active, until: "18:30", stopping: false }), vec![(false, "17:40", live(State::Active, fix, "18:03", false, false)), (true, "17:31", live(State::Active, fix, "18:04", true, false))]),
    };
    let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
    egui::Area::new(egui::Id::unique("live-location-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
        egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
        ui.allocate_rect(all, Sense::hover());
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
        egui::Panel::top("live-location-demo-header").exact_size(t.header).show_separator_line(false).frame(egui::Frame::NONE.fill(crate::list_fill(t))).show(&mut ui, |ui| {
            let r = ui.max_rect();
            crate::avatar::paint(ui, pos2(r.left() + 32., r.center().y), 32., rgb(0x4a7fb5), &crate::avatar::Avatar::Missing, "F", 13., rgb(t.avatar_text));
            ui.painter().text(pos2(r.left() + 60., r.center().y), egui::Align2::LEFT_CENTER, "Famiglia", egui::FontId::proportional(14.), rgb(t.text));
        });
        if let Some(b) = &bar {
            banner(&mut ui, b, t);
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 10))).show(&mut ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.;
            let mut open = None;
            for (i, (outgoing, time, share)) in bubbles.iter().enumerate() {
                ui.with_layout(egui::Layout::top_down(if *outgoing { egui::Align::Max } else { egui::Align::Min }), |ui| {
                    egui::Frame::NONE.fill(rgb(if *outgoing { t.outgoing } else { t.surface })).corner_radius(14).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
                        ui.set_max_width((ui.available_width() - 24.).min(300.));
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 5.;
                            bubble(ui, &format!("$live-demo-{i}"), share, ui.available_width(), &mut open, t);
                            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| ui.add(egui::Label::new(RichText::new(*time).size(11.).color(rgb(t.secondary))).selectable(false)));
                        });
                    });
                });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton};

    const SCREEN: Vec2 = Vec2::new(436., 500.);

    /// Taps every point of `points` in turn (move, press, release) and collects what `draw` answered.
    fn taps<R: PartialEq>(points: impl Iterator<Item = egui::Pos2>, mut draw: impl FnMut(&mut egui::Ui) -> Option<R>) -> Vec<R> {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut seen = Vec::new();
        for at in points {
            let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            for events in [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]] {
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, SCREEN)), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    if let Some(r) = draw(ui)
                        && seen.last() != Some(&r)
                    {
                        seen.push(r);
                    }
                });
                out.textures_delta.clear();
            }
        }
        seen
    }

    /// Down the screen, in its last third: every full-width button and the third duration.
    fn column() -> impl Iterator<Item = egui::Pos2> {
        (0..50).map(|i| pos2(SCREEN.x * 5. / 6., 5. + 10. * i as f32))
    }

    #[test]
    fn the_dialog_sends_once_or_shares_live_for_the_chosen_duration() {
        let mut span = Span::Min15;
        let seen = taps(column(), |ui| actions(ui, true, true, &mut span, &matrix_desktop::DARK));
        assert_eq!(seen, [Press::Send, Press::Live(Span::Hours8), Press::Cancel]);
    }

    #[test]
    fn without_live_or_without_a_point_the_dialog_never_shares_live() {
        for (ready, live) in [(true, false), (false, true), (false, false)] {
            let mut span = Span::Min15;
            let row = (0..44).map(|i| pos2(5. + 10. * i as f32, 16.));
            let seen = taps(row, |ui| actions(ui, ready, live, &mut span, &matrix_desktop::DARK));
            assert!(seen.contains(&Press::Cancel) && seen.contains(&Press::Send) == ready && !seen.iter().any(|p| matches!(p, Press::Live(_))), "ready {ready} live {live}: {seen:?}");
        }
    }

    #[test]
    fn stop_answers_on_the_bar_and_the_own_bubble_unless_it_is_stopping_or_over() {
        for touch in [false, true] {
            crate::mobile::FORCE_TOUCH.set(touch);
            for (state, own, stopping) in [(State::Active, true, false), (State::Paused, true, false), (State::Active, true, true), (State::Active, false, false), (State::Ended, true, false)] {
                let what = format!("touch {touch} {state:?} own {own} stopping {stopping}");
                let live = state != State::Ended && !stopping;
                let row = (0..44).map(|i| pos2(5. + 10. * i as f32, 28.));
                let bar = taps(row, |ui| banner(ui, &Banner { state, until: "18:30", stopping }, &matrix_desktop::DARK).then_some(()));
                assert_eq!(!bar.is_empty(), live, "bar, {what}");
                // No position yet: no map, so no tile is asked for in a test.
                let down = (0..50).map(|i| pos2(150., 5. + 10. * i as f32));
                let mut open = None;
                let bubble = taps(down, |ui| bubble(ui, "$live-test", &Live { state, fix: None, updated: "18:04", own, stopping }, 300., &mut open, &matrix_desktop::DARK).then_some(()));
                assert_eq!(!bubble.is_empty(), own && live, "bubble, {what}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn durations_are_fifteen_minutes_one_hour_and_eight_hours() {
        assert_eq!(Span::ALL.map(Span::secs), [900, 3600, 28_800]);
    }
}
