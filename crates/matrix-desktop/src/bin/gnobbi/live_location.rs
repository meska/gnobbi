//! Live location, only the look: the buttons of the position dialog with «Share live» and its duration (`actions`), the bar on
//! top of a room while a share runs (`banner`) and the bubble of a share (`bubble`). The caller owns every state and acts on
//! what is returned; nothing here reads a position, starts or stops a share. The map is the still preview of `place`.
use crate::icons::Icon;
use crate::list::rgb;
use eframe::egui::{self, Rect, RichText, Sense, Vec2, pos2, vec2};
use matrix_desktop::{DesignTokens, SafeWebUrl, i18n};
use matrix_domain::{Fix, RoomScope};
use matrix_engine::live_location::{LivePosition, PLATFORM_CAN_SEND, Received, ShareState};

/// The room on screen and its shares, as the engine reports them; `mine` is the user's own running share (any room).
#[derive(Default)]
pub struct Shares {
    pub observed: Option<RoomScope>,
    pub can_share: bool,
    own: String,
    rows: Vec<Received>,
    pub stopping: bool,
    /// Room and end (ms) of the share this window started and still runs.
    pub mine: Option<(RoomScope, u64)>,
    pub position: LivePosition,
    pub active: bool,
    last_read: Option<std::time::Instant>,
}

impl Shares {
    pub fn new() -> Self {
        Self { active: true, ..Default::default() }
    }

    /// The engine's answer for the observed room. A share that was running and is gone from it shows as ended.
    pub fn set(&mut self, can_share: bool, own: String, shares: Vec<Received>) {
        let gone: Vec<Received> = self.rows.iter().filter(|r| r.state != ShareState::Ended && !shares.iter().any(|s| s.user_id == r.user_id)).map(|r| Received { state: ShareState::Ended, ..r.clone() }).collect();
        // Over before it was seen live here: not shown (the bar and the bubbles are about what runs now).
        let shares = shares.into_iter().filter(|n| n.state != ShareState::Ended || self.rows.iter().any(|r| r.user_id == n.user_id));
        (self.can_share, self.own, self.rows) = (can_share, own, shares.chain(gone).collect());
        self.stopping &= self.rows.iter().any(|r| r.user_id == self.own && r.state == ShareState::Active);
    }

    /// The room changed: nothing of the old one stays on screen.
    pub fn follow(&mut self, scope: Option<RoomScope>) -> bool {
        if self.observed == scope {
            return false;
        }
        (self.observed, self.rows, self.can_share) = (scope, Vec::new(), false);
        true
    }

    /// The rows as drawn at `now_ms`: a share past its end is ended even before the server says so.
    pub fn rows(&self, now_ms: u64) -> impl Iterator<Item = (&Received, State, bool)> {
        self.rows.iter().map(move |r| {
            let state = if r.state == ShareState::Ended || now_ms >= r.expires_ms { State::Ended } else if r.user_id == self.own && !self.active { State::Paused } else { State::Active };
            (r, state, r.user_id == self.own)
        })
    }

    /// The bar's content: the user's running share in the room on screen.
    pub fn bar(&self, now_ms: u64) -> Option<(State, u64)> {
        self.rows(now_ms).find(|(_, s, own)| *own && *s != State::Ended).map(|(r, s, _)| (s, r.expires_ms))
    }

    /// «Share live» is offered: the device and the room allow it, and no share of the user's runs here already.
    pub fn offer(&self, now_ms: u64) -> bool {
        PLATFORM_CAN_SEND && self.can_share && self.bar(now_ms).is_none()
    }

    /// The reading wanted now: the app is in front, a share runs, and the last one is old enough.
    pub fn read_due(&mut self, now_ms: u64) -> bool {
        if self.mine.as_ref().is_some_and(|(_, end)| now_ms >= *end) {
            self.mine = None;
        }
        let due = self.mine.is_some() && self.active && self.last_read.is_none_or(|at| at.elapsed() >= READ_EVERY);
        if due {
            self.last_read = Some(std::time::Instant::now());
        }
        due
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The bar and the bubbles under the room's header: the user's own running share, then every share of the room. True when
/// «Stop» was pressed on one of the user's own.
pub fn room(ui: &mut egui::Ui, sh: &Shares, open: &mut Option<SafeWebUrl>, t: &DesignTokens) -> bool {
    let now = now_ms();
    let mut stopped = false;
    let rows: Vec<_> = sh.rows(now).collect();
    if let Some((state, end)) = sh.bar(now) {
        // The bar says it all for the own share: the time of the last position goes in its second line, not in a line under the map.
        let updated = rows.iter().find(|(_, s, own)| *own && *s != State::Ended).and_then(|(r, _, _)| r.last.as_ref()).map_or(String::new(), |(_, at)| matrix_desktop::time_fmt::clock_time(*at));
        stopped |= banner(ui, &Banner { state, until: &matrix_desktop::time_fmt::clock_time(end), updated: &updated, stopping: sh.stopping }, t);
    }
    if rows.is_empty() {
        return stopped;
    }
    // shortcut: no scrolling, the panel is as tall as its bubbles (a ScrollArea here froze it at the first frame's height); upgrade if rooms get many shares.
    let frame = egui::Frame::NONE.fill(crate::list_fill(t)).inner_margin(egui::Margin::symmetric(PAD as i8, 6));
    egui::Panel::top("live-location-bubbles").show_separator_line(false).frame(frame).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.;
        for (r, state, own) in rows {
            let (fix, updated) = r.last.as_ref().map_or((None, String::new()), |(f, at)| (Some(*f), matrix_desktop::time_fmt::clock_time(*at)));
            let live = Live { state, fix, updated: &updated, line: !own || state == State::Ended };
            // The bubble is as wide as the map allows and sits in the middle of the panel, the name above it on the same edge.
            let (inner, panel) = (ui.available_width(), ui.available_size());
            ui.vertical_centered(|ui| {
                ui.allocate_ui_with_layout(vec2(inner.clamp(120., 300.), panel.y), egui::Layout::top_down(egui::Align::Min), |ui| {
                    if !own {
                        ui.add(egui::Label::new(RichText::new(&r.user_id).size(crate::metrics::get().secondary).color(rgb(t.secondary))).truncate());
                    }
                    bubble(ui, &format!("$live-{}", r.user_id), &live, inner, open, t);
                });
            });
        }
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("bubbles-used"), ui.min_rect()));
    });
    stopped
}

/// How often a position is read while a share runs and the app is in front.
pub const READ_EVERY: std::time::Duration = std::time::Duration::from_secs(15);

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

    pub fn duration(self) -> matrix_engine::live_location::ShareDuration {
        use matrix_engine::live_location::ShareDuration as D;
        match self {
            Span::Min15 => D::Min15,
            Span::Hour1 => D::Hour1,
            Span::Hours8 => D::Hour8,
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
    /// Time of the last position, as the timeline writes a time; empty leaves it out.
    pub updated: &'a str,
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
    /// The state line under the map; the own share in the room has none (the bar says it).
    pub line: bool,
}

/// The three durations, one row, the chosen one filled.
pub fn spans(ui: &mut egui::Ui, span: &mut Span, t: &DesignTokens) {
    const GAP: f32 = 6.;
    let size = vec2(((ui.available_width() - 2. * GAP) / 3.).floor(), crate::metrics::button());
    ui.horizontal(|ui| {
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
    let mut button = egui::Button::new(RichText::new(i18n::t("Stop")).color(rgb(if stopping { t.secondary } else { t.error })));
    if stopping {
        button = button.fill(rgb(t.input));
    }
    let resp = crate::metrics::legible(&mut child, !stopping, |ui| ui.add(button));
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
    let mut second = match b.state {
        State::Paused => i18n::t("Paused").to_owned(),
        _ if !b.until.is_empty() => i18n::t("Until {time}").replace("{time}", b.until),
        _ => String::new(),
    };
    if !b.updated.is_empty() {
        let updated = i18n::t("Updated {time}").replace("{time}", b.updated);
        second = if second.is_empty() { updated } else { format!("{second} · {updated}") };
    }
    // Laid out before the panel: with large text the title takes a second line and the bar grows with it.
    let word = egui::WidgetText::from(i18n::t("Stop")).into_galley(ui, None, f32::INFINITY, egui::TextStyle::Button).size().x;
    let wide = word + 2. * ui.spacing().button_padding.x + 8.;
    let lead = PAD + 2. * (DOT + 3.) + 10.;
    let room = (ui.available_width() - lead - 8. - wide - PAD).max(20.);
    let mut job = egui::text::LayoutJob::simple(i18n::t("Live location").to_owned(), egui::FontId::proportional(m.body), rgb(t.text), room);
    job.wrap.max_rows = 2;
    job.halign = if rtl { egui::Align::RIGHT } else { egui::Align::LEFT };
    let title = ui.painter().layout_job(job);
    // Wraps (no cap): on a narrow phone or with zoom neither time may be cut.
    let under = (!second.is_empty()).then(|| ui.painter().layout(second.clone(), egui::FontId::proportional(m.secondary + 1.), rgb(t.secondary), room));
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
/// on its last position (shown after a tap, as every map) and the state line. Once ended only the line: no map is asked for a
/// share that is over. «Stop» is the bar's alone: the bubbles only show up in the room, under the bar.
pub fn bubble(ui: &mut egui::Ui, id: &str, live: &Live, inner: f32, open: &mut Option<SafeWebUrl>, t: &DesignTokens) {
    let side = inner.min(300.);
    if live.state == State::Ended {
        ui.scope(|ui| status(ui, live, side, t));
        return;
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
    let lines = |ui: &mut egui::Ui, open: &mut Option<SafeWebUrl>| {
        if live.line {
            ui.scope(|ui| status(ui, live, side, t));
        }
        if shown && let Some(url) = crate::tiles::credit(ui) {
            *open = Some(url);
        }
    };
    match &live.fix {
        Some(fix) => drop(crate::place::foot(ui, id, fix, inner, open, lines)),
        None => lines(ui, open),
    }
}

/// Debug builds, GNOBBI_EGUI_VIEW=live-location[-paused|-ended]: a made-up room with the bar and bubbles in every state, for
/// screenshots without an account (the dialog is `location-live`). GNOBBI_EGUI_MAP=1 shows the maps without the tap.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("live-location") else { return };
    let fix = Fix::new(45.4642, 9.19, Some(12.));
    let live = |state, fix, updated| Live { state, fix, updated, line: true };
    // The bar, then (outgoing, time, share).
    let (bar, bubbles) = match state {
        "-paused" => (Some(Banner { state: State::Paused, until: "18:30", updated: "17:58", stopping: false }), vec![(true, "17:31", live(State::Paused, fix, "17:58")), (false, "17:40", live(State::Paused, fix, "17:52"))]),
        "-ended" => (Some(Banner { state: State::Active, until: "", updated: "", stopping: true }), vec![(false, "16:02", live(State::Ended, None, "")), (true, "16:10", live(State::Ended, fix, "16:25")), (true, "17:31", live(State::Active, fix, "18:04")), (false, "17:40", live(State::Active, None, ""))]),
        _ => (Some(Banner { state: State::Active, until: "18:30", updated: "18:04", stopping: false }), vec![(false, "17:40", live(State::Active, fix, "18:03")), (true, "17:31", live(State::Active, fix, "18:04"))]),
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
            // The plain view also has a sent point (made up), above the shares.
            let spot = Fix::new(12.345678, -9.87, Some(12.)).filter(|_| state.is_empty());
            for (i, (outgoing, time, share)) in spot.iter().map(|_| &bubbles[0]).chain(&bubbles).enumerate() {
                ui.with_layout(egui::Layout::top_down(if *outgoing { egui::Align::Max } else { egui::Align::Min }), |ui| {
                    egui::Frame::NONE.fill(rgb(if *outgoing { t.outgoing } else { t.surface })).corner_radius(14).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
                        ui.set_max_width((ui.available_width() - 24.).min(300.));
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.y = 5.;
                            let share = Live { line: !*outgoing || share.state == State::Ended, ..*share };
                            match spot.filter(|_| i == 0) {
                                Some(spot) => crate::place::show(ui, "$place-demo", &spot, "Punto di prova", ui.available_width(), &mut open, t),
                                None => bubble(ui, &format!("$live-demo-{i}"), &share, ui.available_width(), &mut open, t),
                            }
                            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| ui.add(egui::Label::new(RichText::new(*time).size(crate::metrics::get().secondary).color(rgb(t.secondary))).selectable(false)));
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
    fn stop_answers_on_the_bar_unless_it_is_stopping_or_over() {
        for touch in [false, true] {
            crate::mobile::FORCE_TOUCH.set(touch);
            for (state, stopping) in [(State::Active, false), (State::Paused, false), (State::Active, true), (State::Ended, false)] {
                let what = format!("touch {touch} {state:?} stopping {stopping}");
                let live = state != State::Ended && !stopping;
                let row = (0..44).map(|i| pos2(5. + 10. * i as f32, 28.));
                let bar = taps(row, |ui| banner(ui, &Banner { state, until: "18:30", updated: "", stopping }, &matrix_desktop::DARK).then_some(()));
                assert_eq!(!bar.is_empty(), live, "bar, {what}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    fn share(user: &str, state: ShareState, end: u64) -> Received {
        Received { user_id: user.into(), last: Fix::new(45., 9., None).map(|f| (f, 1_000)), expires_ms: end, state }
    }

    fn drawn(sh: &Shares, now: u64) -> Vec<(String, State, bool)> {
        sh.rows(now).map(|(r, s, own)| (r.user_id.clone(), s, own)).collect()
    }

    #[test]
    fn a_share_that_vanishes_or_expires_ends_and_one_never_seen_live_is_not_shown() {
        let mut sh = Shares::new();
        sh.set(true, "@me:x".into(), vec![share("@a:x", ShareState::Active, 5_000), share("@b:x", ShareState::Active, 9_000), share("@old:x", ShareState::Ended, 10)]);
        assert_eq!(drawn(&sh, 1_000), [("@a:x".into(), State::Active, false), ("@b:x".into(), State::Active, false)]);
        assert_eq!(drawn(&sh, 5_000)[0].1, State::Ended, "past its end before the server says so");
        sh.set(true, "@me:x".into(), vec![share("@b:x", ShareState::Active, 9_000)]);
        assert_eq!(drawn(&sh, 1_000), [("@b:x".into(), State::Active, false), ("@a:x".into(), State::Ended, false)]);
    }

    #[test]
    fn the_own_share_gets_the_bar_pauses_with_the_app_and_hides_the_offer() {
        let mut sh = Shares::new();
        assert!(!sh.offer(0) && sh.bar(0).is_none());
        sh.set(true, "@me:x".into(), vec![share("@me:x", ShareState::Active, 9_000)]);
        assert_eq!(sh.bar(0), Some((State::Active, 9_000)));
        assert!(!sh.offer(0), "one running share per room");
        sh.active = false;
        assert_eq!(sh.bar(0), Some((State::Paused, 9_000)));
        assert_eq!(sh.bar(9_000), None, "over");
        sh.set(true, "@me:x".into(), vec![]);
        assert_eq!(sh.offer(0), PLATFORM_CAN_SEND, "the desktop never offers it");
        sh.set(false, "@me:x".into(), vec![]);
        assert!(!sh.offer(0), "power levels forbid beacons");
    }

    #[test]
    fn a_reading_is_due_only_while_a_share_runs_in_front_and_not_after_its_end() {
        let mut sh = Shares::new();
        assert!(!sh.read_due(0));
        sh.mine = Some((RoomScope { account_id: matrix_domain::AccountId::new(0), room_id: matrix_domain::RoomId::new("!r:x") }, 10_000));
        assert!(sh.read_due(0));
        assert!(!sh.read_due(1), "not again before READ_EVERY");
        sh.last_read = None;
        sh.active = false;
        assert!(!sh.read_due(2), "not in the background");
        sh.active = true;
        assert!(!sh.read_due(10_000) && sh.mine.is_none());
    }

    /// The panel of the bubbles, drawn as the room does: (its height, the height the bubbles need).
    fn panel_and_bubbles(ctx: &egui::Context, sh: &Shares) -> (f32, f32) {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(436., 900.))), ..Default::default() };
        let mut high = 0.;
        let mut out = ctx.run_ui(input, |ui| {
            let top = ui.available_rect_before_wrap().top();
            room(ui, sh, &mut None, &matrix_desktop::DARK);
            high = ui.available_rect_before_wrap().top() - top;
        });
        out.textures_delta.clear();
        let used: Rect = ctx.data(|d| d.get_temp(egui::Id::new("bubbles-used"))).unwrap();
        (high, used.height())
    }

    #[test]
    fn the_panel_of_the_bubbles_holds_every_bubble_from_the_first_frame_and_as_shares_and_maps_come() {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let end = now_ms() + 3_600_000;
        let mut sh = Shares::new();
        let mut waiting = |user: &str| Received { last: None, ..share(user, ShareState::Active, end) };
        // First frame with one share still without a position, then the position (the map), then three shares.
        let steps = [vec![waiting("@me:x")], vec![share("@me:x", ShareState::Active, end)], vec![share("@me:x", ShareState::Active, end), waiting("@a:x"), share("@b:x", ShareState::Active, end)]];
        for (i, rows) in steps.into_iter().enumerate() {
            sh.set(true, "@me:x".into(), rows);
            for frame in 0..3 {
                let (panel, bubbles) = panel_and_bubbles(&ctx, &sh);
                assert!(panel >= bubbles && bubbles > 100., "step {i} frame {frame}: panel {panel} bubbles {bubbles}");
            }
        }
    }

    /// The room with the user's own share and another's running (made-up points): the labels (texts for labels) and bounds of the buttons and texts, from AccessKit.
    fn buttons(width: f32) -> Vec<(String, Rect)> {
        room_labels(width, true)
    }

    fn room_labels(width: f32, with_other: bool) -> Vec<(String, Rect)> {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx.enable_accesskit();
        let mut sh = Shares::new();
        sh.set(true, "@me:x".into(), vec![share("@me:x", ShareState::Active, now_ms() + 3_600_000), share("@b:x", ShareState::Active, now_ms() + 3_600_000)].into_iter().take(if with_other { 2 } else { 1 }).collect());
        let mut found = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 900.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                room(ui, &sh, &mut None, &matrix_desktop::DARK);
            });
            out.textures_delta.clear();
            found = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter(|(_, n)| matches!(format!("{:?}", n.role()).as_str(), "Button" | "Label")).filter_map(|(_, n)| Some((n.label().or(n.value())?.to_owned(), n.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))?))).collect();
        }
        found
    }

    #[test]
    fn the_own_share_has_one_stop_and_its_map_sits_in_the_middle_of_the_panel() {
        for width in [436., 1280.] {
            let found = buttons(width);
            let stops: Vec<_> = found.iter().filter(|(l, _)| l == i18n::t("Stop sharing live location")).collect();
            assert_eq!(stops.len(), 1, "width {width}: {found:?}");
            let maps: Vec<Rect> = found.iter().filter(|(l, _)| l.starts_with(i18n::t("Location"))).map(|(_, r)| *r).collect();
            assert_eq!(maps.len(), 2, "width {width}: {found:?}");
            for map in &maps {
                assert!((map.left() - (width - map.right())).abs() <= 1., "width {width}: map {map:?}");
            }
            // The name of another's share starts on the left edge of its map, as it did before the map moved to the middle.
            let name = found.iter().find(|(l, _)| l == "@b:x").map(|(_, r)| *r).expect("the name");
            let below = maps.iter().filter(|m| m.top() >= name.top()).min_by(|a, b| a.top().total_cmp(&b.top())).expect("its map");
            assert!((name.left() - below.left()).abs() <= 1., "width {width}: name {name:?} map {below:?}");
        }
    }

    /// The status line as painted: (glyphs on show, the whole text, elided), read from the shapes.
    fn painted_status(width: f32) -> (String, String, bool) {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut sh = Shares::new();
        sh.set(true, "@me:x".into(), vec![share("@me:x", ShareState::Active, now_ms() + 3_600_000)]);
        let mut found = None;
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 900.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                room(ui, &sh, &mut None, &matrix_desktop::DARK);
            });
            out.textures_delta.clear();
            found = out.shapes.iter().find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.job.text.contains(&i18n::t("Updated {time}").replace("{time}", "")) => {
                    let shown: String = t.galley.rows.iter().flat_map(|r| r.glyphs.iter().map(|g| g.chr)).collect();
                    Some((shown, t.galley.job.text.clone(), t.galley.elided))
                }
                _ => None,
            });
        }
        found.expect("the status line is painted")
    }

    #[test]
    fn both_times_of_the_status_line_are_painted_whole_on_narrow_phones_in_italian() {
        i18n::apply(i18n::Preference::Fixed("it"), None);
        let seen: Vec<_> = [291., 353., 363., 436., 1280.].map(|w| (w, painted_status(w))).into();
        i18n::apply(i18n::Preference::Fixed("en"), None);
        for (width, (shown, whole, elided)) in seen {
            let strip = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
            assert!(!elided && strip(&shown) == strip(&whole) && whole.contains("Aggiornata"), "width {width}: {shown:?} of {whole:?}");
        }
    }

    #[test]
    fn the_own_share_has_one_stop_and_one_status_line_with_both_times() {
        for width in [436., 1280., 291.] {
            let found = room_labels(width, false);
            let stops = found.iter().filter(|(l, _)| l == i18n::t("Stop sharing live location")).count();
            assert_eq!(stops, 1, "width {width}: {found:?}");
            // The «Live» line under the map is gone: the one line left is the bar's, with «Until» and «Updated».
            let lines: Vec<_> = found.iter().filter(|(l, _)| l.starts_with(i18n::t("Live"))).collect();
            assert_eq!(lines.len(), 1, "width {width}: {found:?}");
            let (line, _) = lines[0];
            assert!(line.starts_with(i18n::t("Live location")) && line.contains(&i18n::t("Until {time}").replace("{time}", "")) && line.contains(&i18n::t("Updated {time}").replace("{time}", "")), "width {width}: {line}");
            assert_eq!(found.iter().filter(|(l, _)| l.contains(&i18n::t("Updated {time}").replace("{time}", ""))).count(), 1, "width {width}: {found:?}");
        }
    }

    #[test]
    fn durations_are_fifteen_minutes_one_hour_and_eight_hours() {
        assert_eq!(Span::ALL.map(Span::secs), [900, 3600, 28_800]);
    }
}
