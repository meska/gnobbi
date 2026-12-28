//! The month calendar of «go to a date»: a card over the app in a wide window, the whole screen on a phone. A title that opens the
//! choice of month and year, two arrows, the weekdays, and one disc per day: the picture of that day when the caller has one, the
//! number alone otherwise. Only the look: the caller fills `Calendar`, draws it with `show` and acts on the returned `Action`.
//! Nothing here reads a room or the network.
use crate::avatar::Avatar;
use crate::icons::Icon;
use crate::list::{one_line, rgb};
use chrono::{Datelike, NaiveDate, Weekday};
use eframe::egui::{self, Align, Color32, Rect, Sense, Stroke, Vec2};
use matrix_desktop::{DesignTokens, i18n, time_fmt};

/// Width of the card's content in a wide window: seven columns of 48.
const CARD: f32 = 336.;
/// The row of weekday names.
const WEEK: f32 = 32.;
/// Space between two discs, and around a month of the chooser.
const GAP: f32 = 8.;
/// Between a picture and its number: white on it keeps 4.5:1 whatever the picture.
const VEIL: Color32 = Color32::from_black_alpha(140);
/// What takes no press (outside the range, an arrow at its end) is the text colour at this much, in every theme: `secondary` is
/// too close to `text` on the dark ones, and the `disabled` token is a fill.
const OFF: f32 = 0.35;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    /// The pictures of `month` are on their way: the days can already be pressed.
    Loading,
    Ready,
    /// They did not come: one line with «Retry».
    Failed,
}

pub struct Calendar {
    /// Year and month (1..=12) on screen.
    pub month: (i32, u32),
    /// First and last day that can be pressed: the day the room began and today.
    pub first: NaiveDate,
    pub last: NaiveDate,
    /// The first column.
    pub week_start: Weekday,
    pub selected: Option<NaiveDate>,
    /// Day of `month` -> its picture (`Avatar::Loading`: a plain disc until it arrives). A day without an entry shows its number alone.
    pub thumbs: std::collections::HashMap<u32, Avatar>,
    pub phase: Phase,
    /// The year of the month chooser, while it is open.
    year: Option<i32>,
}

impl Calendar {
    /// Opens on the month of `last`, nothing chosen, no pictures yet.
    pub fn new(first: NaiveDate, last: NaiveDate) -> Self {
        Self { month: (last.year(), last.month()), first, last, week_start: Weekday::Mon, selected: None, thumbs: Default::default(), phase: Phase::Loading, year: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Close,
    /// A day between `first` and `last` was pressed.
    Day(NaiveDate),
    /// `Calendar::month` changed (arrow or chooser): `thumbs` was emptied and `phase` is `Loading`, the caller fills them again.
    Month(i32, u32),
    Retry,
}

pub fn show(ctx: &egui::Context, s: &mut Calendar, t: &DesignTokens) -> Option<Action> {
    let mut action = None;
    if crate::page::show(ctx, "calendar", t, |ui| action = body(ui, s, t)) {
        return Some(Action::Close);
    }
    action
}

fn body(ui: &mut egui::Ui, s: &mut Calendar, t: &DesignTokens) -> Option<Action> {
    let compact = crate::layout::compact(ui.ctx());
    if !compact {
        ui.set_width(crate::dir::fit(ui, CARD));
    }
    let (side, margin) = (crate::metrics::button(), f32::from(crate::metrics::PAGE_MARGIN));
    ui.spacing_mut().item_spacing.y = GAP;
    let failed = s.phase == Phase::Failed;
    let mut action = head(ui, s, compact, t);
    let width = ui.available_width();
    // A short window: the rows give up height before the card leaves the screen.
    let around = 2. * margin + if compact { 0. } else { 2. * margin + side + GAP };
    let free = ui.ctx().content_rect().height() - around - side - WEEK - 2. * GAP - if failed { side + GAP } else { 0. };
    let cell = Vec2::new(width / 7., (width / 7.).min(free / 6.).max(side));
    let (grid, _) = ui.allocate_exact_size(Vec2::new(width, WEEK + 6. * cell.y), Sense::hover());
    match s.year {
        Some(year) => {
            if let Some(month) = months(ui, grid, s, year, t) {
                s.year = None;
                action = action.or(go(s, (year, month)));
            }
        }
        None => action = action.or(days(ui, grid, cell, s, t).map(Action::Day)),
    }
    if failed && crate::loading::error_line(ui, i18n::t("Couldn't load pictures"), true, rgb(t.error), crate::dir::start()) {
        action = Some(Action::Retry);
    }
    if !compact {
        ui.allocate_ui_with_layout(Vec2::new(width, side), crate::dir::row_rev(Align::Center), |ui| {
            if ui.button(i18n::t("Close")).clicked() {
                action = Some(Action::Close);
            }
        });
    }
    action
}

/// Shows `month`; its pictures are the caller's to bring.
fn go(s: &mut Calendar, month: (i32, u32)) -> Option<Action> {
    if s.month == month {
        return None;
    }
    s.month = month;
    s.thumbs.clear();
    s.phase = Phase::Loading;
    Some(Action::Month(month.0, month.1))
}

/// `month` moved by `by` months.
fn shift((year, month): (i32, u32), by: i32) -> (i32, u32) {
    let n = year * 12 + month as i32 - 1 + by;
    (n.div_euclid(12), n.rem_euclid(12) as u32 + 1)
}

/// «‹» on a phone, the title that opens the chooser and the two arrows: they step the months of the
/// grid, or the years of the chooser.
fn head(ui: &mut egui::Ui, s: &mut Calendar, compact: bool, t: &DesignTokens) -> Option<Action> {
    let mut action = None;
    let (first, last) = ((s.first.year(), s.first.month()), (s.last.year(), s.last.month()));
    let (before, after, text) = match s.year {
        Some(year) => (year > first.0, year < last.0, year.to_string()),
        None => (s.month > first, s.month < last, time_fmt::month_year(s.month.0, s.month.1)),
    };
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), crate::metrics::button()), crate::dir::row(Align::Center), |ui| {
        if compact {
            // The boxes of a phone hold their own margins: the title keeps the room.
            ui.spacing_mut().item_spacing.x = 0.;
        }
        if compact && crate::icons::button(ui, Icon::CaretLeft, false, i18n::t("Back")).clicked() {
            action = Some(Action::Close);
        }
        ui.with_layout(crate::dir::row_rev(Align::Center), |ui| {
            let step = i32::from(arrow(ui, "calendar-next", Icon::CaretDown, i18n::t("Next"), after, t)) - i32::from(arrow(ui, "calendar-previous", Icon::CaretUp, i18n::t("Previous"), before, t));
            if let Some(year) = &mut s.year {
                *year += step;
            } else if step != 0 {
                action = go(s, shift(s.month, step));
            }
            ui.with_layout(crate::dir::row(Align::Center), |ui| {
                if title(ui, &text, s.year.is_some(), s.phase == Phase::Loading, t) {
                    s.year = if s.year.is_some() { None } else { Some(s.month.0) };
                }
            });
        });
    });
    action
}

/// An arrow of the head; quiet and out of the Tab order at the end of the range.
fn arrow(ui: &mut egui::Ui, id: &'static str, icon: Icon, label: &str, on: bool, t: &DesignTokens) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(crate::metrics::button()), Sense::hover());
    crate::icons::button_at(ui, rect, egui::Id::unique(id), icon, false, crate::metrics::get().icon, label, Some(rgb(t.text)), on, if on { 1. } else { OFF }).clicked()
}

/// Month and year (the year alone over the chooser) behind a small triangle that turns when the chooser is open; the ring takes the
/// triangle's place while pictures load, so the row never moves. A long name gives up size before letters. True when pressed.
fn title(ui: &mut egui::Ui, text: &str, open: bool, busy: bool, t: &DesignTokens) -> bool {
    let m = crate::metrics::get();
    let (mark, pad) = (12., m.gap / 2.);
    let room = (ui.available_width() - mark - 4. * pad).max(20.);
    let size = if one_line(ui, text, m.title, rgb(t.text), f32::INFINITY).size().x <= room { m.title } else { m.body };
    let galley = one_line(ui, text, size, rgb(t.text), room);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(mark + 4. * pad + galley.size().x, crate::metrics::button()), Sense::click());
    let resp = crate::metrics::clickable(resp);
    crate::rail::lit(ui, &resp, rect, m.radius, t);
    let at = crate::dir::flip_pos(rect, egui::pos2(rect.left() + pad + mark / 2., rect.center().y));
    if busy {
        let time = crate::loading::motion(ui);
        crate::loading::ring(ui, at, mark / 2., 1., time, t);
        if time.is_some() {
            ui.ctx().request_repaint();
        }
        ui.interact(Rect::from_center_size(at, Vec2::splat(mark)), egui::Id::unique("calendar-loading"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, i18n::t("Loading…")));
    } else {
        crate::icons::paint(ui.painter(), at, if open { Icon::CaretDown } else { Icon::CaretRight }, true, mark, rgb(t.secondary));
    }
    let at = egui::pos2(rect.left() + 3. * pad + mark, rect.center().y - galley.size().y / 2.);
    ui.painter().galley(crate::dir::place(rect, at, galley.size().x), galley, rgb(t.text));
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, text));
    resp.clicked()
}

/// The weekday names and the days of `Calendar::month`, each in its column. The day that was pressed.
fn days(ui: &mut egui::Ui, grid: Rect, cell: Vec2, s: &Calendar, t: &DesignTokens) -> Option<NaiveDate> {
    let m = crate::metrics::get();
    let lead = s.week_start.num_days_from_monday();
    for col in 0..7 {
        let rect = crate::dir::flip(grid, Rect::from_min_size(grid.min + Vec2::new(col as f32 * cell.x, 0.), Vec2::new(cell.x, WEEK)));
        let name = &time_fmt::active().weekdays[((col + lead) % 7) as usize];
        let mut rest = name.chars();
        let name: String = rest.next().map_or_else(String::new, |c| c.to_uppercase().chain(rest).collect());
        let galley = one_line(ui, &name, m.body, rgb(t.secondary), cell.x);
        ui.painter().galley(rect.center() - galley.size() / 2., galley, rgb(t.secondary));
    }
    let first = NaiveDate::from_ymd_opt(s.month.0, s.month.1, 1)?;
    let offset = (first.weekday().num_days_from_monday() + 7 - lead) % 7;
    let month = time_fmt::month_year(s.month.0, s.month.1);
    let mut pressed = None;
    for date in first.iter_days().take_while(|d| d.month() == s.month.1) {
        let at = offset + date.day0();
        let rect = Rect::from_min_size(grid.min + Vec2::new((at % 7) as f32 * cell.x, WEEK + (at / 7) as f32 * cell.y), cell);
        let on = (s.first..=s.last).contains(&date);
        let look = Day { number: date.day(), on, chosen: s.selected == Some(date), thumb: s.thumbs.get(&date.day()).filter(|_| on) };
        if day(ui, crate::dir::flip(grid, rect), &look, &month, t) {
            pressed = Some(date);
        }
    }
    pressed
}

struct Day<'a> {
    number: u32,
    /// Inside the range: it can be pressed.
    on: bool,
    chosen: bool,
    thumb: Option<&'a Avatar>,
}

/// One day: the picture under a veil with a white number, or the number alone; an accent disc (or an accent rim on a picture) on the
/// chosen day; a day outside the range is quiet and takes no press. True when pressed.
fn day(ui: &mut egui::Ui, rect: Rect, d: &Day, month: &str, t: &DesignTokens) -> bool {
    let resp = ui.interact(rect, egui::Id::unique(("calendar-day", d.number)), if d.on { Sense::click() } else { Sense::hover() });
    let resp = if d.on { crate::metrics::clickable(resp) } else { resp };
    let (c, r) = (rect.center(), (rect.size().min_elem() - GAP) / 2.);
    let down = resp.is_pointer_button_down_on();
    let hot = d.on && resp.hovered() && crate::mobile::hover(ui.ctx());
    let p = ui.painter();
    let mut ink = rgb(t.text).gamma_multiply(if d.on { 1. } else { OFF });
    let picture = d.thumb.filter(|a| !matches!(a, Avatar::Missing));
    if let Some(thumb) = picture {
        crate::avatar::paint(ui, c, 2. * r, rgb(t.input), thumb, "", 0., ink);
        if matches!(thumb, Avatar::Ready(_)) {
            p.circle_filled(c, r, VEIL);
            ink = Color32::WHITE;
        }
        if down {
            p.circle_filled(c, r, VEIL);
        }
        if d.chosen {
            p.circle_stroke(c, r - 1.5, Stroke::new(3., rgb(t.accent)));
        } else if hot {
            p.circle_stroke(c, r - 1., Stroke::new(2., rgb(t.text)));
        }
    } else if d.chosen {
        p.circle_filled(c, r, rgb(t.accent));
        ink = rgb(t.on_accent);
    } else if down {
        p.circle_filled(c, r, rgb(t.selected));
    } else if hot {
        p.circle_filled(c, r, rgb(t.input));
    }
    if resp.has_focus() {
        p.circle_stroke(c, r + 2.5, Stroke::new(1.5, rgb(t.accent)));
    }
    p.text(c, egui::Align2::CENTER_CENTER, d.number.to_string(), egui::FontId::proportional(crate::metrics::get().body), ink);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, d.on, d.chosen, format!("{} {month}", d.number)));
    resp.clicked()
}

/// The chooser: the twelve months of `year` in place of the days; the ones outside the range are quiet. The month that was pressed.
fn months(ui: &mut egui::Ui, grid: Rect, s: &Calendar, year: i32, t: &DesignTokens) -> Option<u32> {
    let m = crate::metrics::get();
    let cell = Vec2::new(grid.width() / 3., grid.height() / 4.);
    let range = (s.first.year(), s.first.month())..=(s.last.year(), s.last.month());
    let mut pressed = None;
    for i in 0..12u32 {
        let slot = Rect::from_min_size(grid.min + Vec2::new((i % 3) as f32 * cell.x, (i / 3) as f32 * cell.y), cell);
        let rect = crate::dir::flip(grid, Rect::from_center_size(slot.center(), Vec2::new(cell.x - GAP, crate::mobile::target(40.).min(cell.y - GAP))));
        let (on, chosen) = (range.contains(&(year, i + 1)), s.month == (year, i + 1));
        let resp = ui.interact(rect, egui::Id::unique(("calendar-month", i + 1)), if on { Sense::click() } else { Sense::hover() });
        let resp = if on { crate::metrics::clickable(resp) } else { resp };
        let mut ink = rgb(t.text).gamma_multiply(if on { 1. } else { OFF });
        if chosen {
            ui.painter().rect_filled(rect, m.radius, rgb(t.accent));
            ink = rgb(t.on_accent);
            if resp.has_focus() {
                ui.painter().rect_stroke(rect.expand(2.5), m.radius + 2.5, Stroke::new(1.5, rgb(t.accent)), egui::StrokeKind::Inside);
            }
        } else if resp.is_pointer_button_down_on() {
            ui.painter().rect_filled(rect, m.radius, rgb(t.selected));
        } else if on && (resp.has_focus() || crate::mobile::hover(ui.ctx())) {
            crate::rail::lit(ui, &resp, rect, m.radius, t);
        }
        let name = time_fmt::month_name(i + 1);
        let galley = one_line(ui, name, m.body, ink, rect.width() - GAP);
        ui.painter().galley(rect.center() - galley.size() / 2., galley, ink);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, on, chosen, format!("{name} {year}")));
        if resp.clicked() {
            pressed = Some(i + 1);
        }
    }
    pressed
}

/// Debug builds, GNOBBI_EGUI_VIEW=calendar[-plain|-selected|-loading|-error|-months|-edge|-search]: the calendar alone with made-up
/// pictures, for screenshots without an account; `-search` is the room search with its calendar button. Days and arrows answer.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    thread_local!(static DEMO: std::cell::RefCell<Option<Calendar>> = const { std::cell::RefCell::new(None) });
    thread_local!(static TERM: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("calendar") else { return };
    if state == "-search" {
        let (all, compact) = (ctx.content_rect(), crate::layout::compact(ctx));
        let rect = if compact { all } else { crate::dir::flip(all, all.with_min_x(all.right() - 300.)) };
        egui::Area::new(egui::Id::unique("calendar-search")).fixed_pos(rect.min).show(ctx, |ui| {
            ui.painter().rect_filled(rect, 0., crate::list_fill(t));
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            TERM.with_borrow_mut(|term| crate::dir::scope(&mut ui, |ui| crate::info::search(ui, term, &matrix_engine::operations::MessageSearchState::Idle, &mut false, compact.then_some(&mut false), Some(&mut false), t)));
        });
        return;
    }
    DEMO.with_borrow_mut(|d| {
        let s = d.get_or_insert_with(|| fixture(ctx, state.trim_start_matches('-')));
        match show(ctx, s, t) {
            Some(Action::Day(date)) => s.selected = Some(date),
            Some(Action::Month(..)) => s.phase = Phase::Ready,
            _ => {}
        }
    });
}

#[cfg(any(debug_assertions, test))]
fn fixture(ctx: &egui::Context, state: &str) -> Calendar {
    let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
    // The room began on the 3rd and today is the 27th: both ends of the range are in the month on screen.
    let mut s = Calendar::new(if state == "months" { date(2025, 3, 10) } else { date(2026, 10, 3) }, date(2026, 10, 27));
    s.phase = Phase::Ready;
    // Four blurred colours each; the 9th is white, the hardest picture for the number over it.
    let looks: [[u8; 12]; 5] = [
        [0xd9, 0xc0, 0x7a, 0xc8, 0x7a, 0x5a, 0x6a, 0x9f, 0xc8, 0x3f, 0x7a, 0x55],
        [0xe8, 0x8a, 0x9a, 0xf2, 0xc2, 0x6b, 0x9a, 0x6a, 0xc8, 0xe8, 0x6a, 0x6a],
        [0x1c, 0x2a, 0x3a, 0x3f, 0x6a, 0x8f, 0x10, 0x14, 0x1c, 0x7a, 0x9a, 0xb0],
        [0x2a, 0x1c, 0x12, 0xb5, 0x65, 0x4a, 0x4a, 0x2a, 0x1a, 0xe0, 0xa0, 0x60],
        [0xff; 12],
    ];
    let textures: Vec<_> = looks.iter().enumerate().map(|(i, rgb)| ctx.load_texture(format!("calendar-demo-{i}"), egui::ColorImage::from_rgb([2, 2], rgb), egui::TextureOptions::LINEAR)).collect();
    if state != "plain" && state != "error" {
        for day in (1..=31).filter(|d| d % 6 != 0) {
            let thumb = if state == "loading" && day % 2 == 0 { Avatar::Loading } else { Avatar::Ready(textures[if day == 9 { 4 } else { day as usize % 4 }].clone()) };
            s.thumbs.insert(day, thumb);
        }
    }
    match state {
        "selected" => s.selected = Some(date(2026, 10, 14)),
        "plain" => s.selected = Some(date(2026, 10, 12)),
        "loading" => s.phase = Phase::Loading,
        "error" => s.phase = Phase::Failed,
        "months" => s.year = Some(2026),
        "edge" => { s.month = (2026, 2); s.first = date(2026, 2, 1); s.week_start = Weekday::Sun; s.thumbs.clear(); }
        _ => {}
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the calendar for a few frames, the last ones with `events`; the action it returned.
    fn run(ctx: &egui::Context, s: &mut Calendar, screen: Vec2, events: Vec<Vec<egui::Event>>) -> Option<Action> {
        let mut action = None;
        for frame in std::iter::repeat_n(Vec::new(), 3).chain(events) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, screen)), events: frame, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| action = action.or(show(ui.ctx(), s, &matrix_desktop::DARK)));
            out.textures_delta.clear();
        }
        action
    }

    fn tap(at: egui::Pos2) -> Vec<Vec<egui::Event>> {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        vec![vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]]
    }

    fn rect(ctx: &egui::Context, id: impl std::hash::Hash + std::fmt::Debug) -> Rect {
        ctx.read_response(egui::Id::unique(id)).unwrap().rect
    }

    fn context() -> egui::Context {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx
    }

    #[test]
    fn months_step_over_the_year() {
        assert_eq!(shift((2026, 1), -1), (2025, 12));
        assert_eq!(shift((2025, 12), 1), (2026, 1));
        assert_eq!(shift((2026, 10), -1), (2026, 9));
    }

    #[test]
    fn the_first_day_sits_under_its_weekday() {
        // 1 February 2026 is a Sunday: last column of a week from Monday, first of a week from Sunday. Four rows of seven either way.
        let ctx = context();
        let mut s = fixture(&ctx, "edge");
        for (start, first, last) in [(Weekday::Mon, 6., 5.), (Weekday::Sun, 0., 6.)] {
            s.week_start = start;
            run(&ctx, &mut s, Vec2::new(1280., 800.), vec![]);
            let cells: Vec<Rect> = (1..=28u32).map(|d| rect(&ctx, ("calendar-day", d))).collect();
            let left = cells.iter().map(|r| r.left()).fold(f32::INFINITY, f32::min);
            let column = |r: Rect| ((r.left() - left) / r.width()).round();
            assert_eq!((column(cells[0]), column(cells[27])), (first, last), "{start}");
            assert_eq!(cells[1].top() > cells[0].top(), start == Weekday::Mon, "{start}");
        }
    }

    #[test]
    fn days_fit_every_width_and_only_the_range_answers() {
        // 291 = a 436 pt phone at zoom 150; 1280x360 = a short desktop window.
        for (screen, touch) in [(Vec2::new(291., 573.), true), (Vec2::new(436., 860.), true), (Vec2::new(1280., 800.), false), (Vec2::new(1280., 360.), false)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let ctx = context();
            let mut s = fixture(&ctx, "");
            run(&ctx, &mut s, screen, vec![]);
            let safe = Rect::from_min_size(egui::Pos2::ZERO, screen);
            let cells: Vec<Rect> = (1..=31u32).map(|d| rect(&ctx, ("calendar-day", d))).collect();
            for (i, a) in cells.iter().enumerate() {
                assert!(safe.shrink(8.).contains_rect(*a), "{screen:?}: day {} at {a:?}", i + 1);
                assert!(a.height() >= crate::metrics::button(), "{screen:?}: day {} is {} high", i + 1, a.height());
                assert!(cells[i + 1..].iter().all(|b| !a.shrink(0.5).intersects(*b)), "{screen:?}: day {} overlaps", i + 1);
            }
            for id in ["calendar-previous", "calendar-next"] {
                assert!(safe.contains_rect(rect(&ctx, id)), "{screen:?}: {id}");
            }
            // The 2nd is before the room, the 28th is tomorrow; the 14th opens.
            assert_eq!(run(&ctx, &mut s, screen, tap(cells[1].center())), None, "{screen:?}");
            assert_eq!(run(&ctx, &mut s, screen, tap(cells[27].center())), None, "{screen:?}");
            assert_eq!(run(&ctx, &mut s, screen, tap(cells[13].center())), NaiveDate::from_ymd_opt(2026, 10, 14).map(Action::Day), "{screen:?}");
            // October is the last month and the first: neither arrow moves it.
            assert_eq!(run(&ctx, &mut s, screen, tap(rect(&ctx, "calendar-next").center())), None, "{screen:?}");
            assert_eq!(run(&ctx, &mut s, screen, tap(rect(&ctx, "calendar-previous").center())), None, "{screen:?}");
            assert_eq!(s.month, (2026, 10));
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_month_of_the_chooser_empties_the_pictures_and_asks_for_new_ones() {
        let ctx = context();
        let mut s = fixture(&ctx, "months");
        s.thumbs.insert(4, Avatar::Loading);
        let screen = Vec2::new(436., 860.);
        run(&ctx, &mut s, screen, vec![]);
        // November 2026 is after today.
        assert_eq!(run(&ctx, &mut s, screen, tap(rect(&ctx, ("calendar-month", 11u32)).center())), None);
        assert_eq!(run(&ctx, &mut s, screen, tap(rect(&ctx, ("calendar-month", 6u32)).center())), Some(Action::Month(2026, 6)));
        assert!(s.month == (2026, 6) && s.thumbs.is_empty() && s.phase == Phase::Loading && s.year.is_none());
        // The arrow before June is May; 2025 stops at March, where the room began.
        assert_eq!(run(&ctx, &mut s, screen, tap(rect(&ctx, "calendar-previous").center())), Some(Action::Month(2026, 5)));
        s.month = (2025, 3);
        assert_eq!(run(&ctx, &mut s, screen, tap(rect(&ctx, "calendar-previous").center())), None);
    }

    /// WCAG contrast of two opaque colours.
    fn contrast(a: Color32, b: Color32) -> f64 {
        let lum = |c: Color32| [(c.r(), 0.2126), (c.g(), 0.7152), (c.b(), 0.0722)].into_iter().map(|(v, w)| {
            let v = f64::from(v) / 255.;
            w * if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        }).sum::<f64>();
        let (a, b) = (lum(a), lum(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// The colour of the one text or icon painted inside the widget `id`, as it looks over `under`.
    fn ink(ctx: &egui::Context, s: &mut Calendar, t: &DesignTokens, id: impl std::hash::Hash + std::fmt::Debug, under: Color32) -> Color32 {
        fn find(shape: &egui::Shape, area: Rect, out: &mut Vec<Color32>) {
            match shape {
                egui::Shape::Vec(all) => all.iter().for_each(|s| find(s, area, out)),
                egui::Shape::Text(text) if area.contains(text.visual_bounding_rect().center()) => {
                    let own = text.galley.job.sections[0].format.color;
                    out.push(text.override_text_color.unwrap_or(if own == Color32::PLACEHOLDER { text.fallback_color } else { own }));
                }
                _ => {}
            }
        }
        let mut shapes = Vec::new();
        // Enough frames for the page to finish fading in.
        for _ in 0..30 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(436., 860.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { show(ui.ctx(), s, t); });
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        let area = rect(ctx, id);
        let mut inks = Vec::new();
        shapes.iter().for_each(|c| find(&c.shape, area, &mut inks));
        assert_eq!(inks.len(), 1, "{area:?}: {inks:?}");
        let c = inks[0];
        let over = |fg: u8, bg: u8| fg.saturating_add((u16::from(bg) * u16::from(255 - c.a()) / 255) as u8);
        Color32::from_rgb(over(c.r(), under.r()), over(c.g(), under.g()), over(c.b(), under.b()))
    }

    #[test]
    fn what_is_outside_the_range_is_grey_and_takes_no_press_in_every_theme() {
        let mut failures = vec![];
        for theme in matrix_desktop::Theme::ALL {
            let t = theme.tokens();
            let ctx = context();
            ctx.set_visuals(crate::visuals(&t, theme.is_dark()));
            let under = rgb(t.surface);
            // (what, id on, id off) of the month chooser and then of the days.
            let mut pairs = vec![];
            let mut s = fixture(&ctx, "months");
            pairs.push(("month", ink(&ctx, &mut s, &t, ("calendar-month", 6u32), under), ink(&ctx, &mut s, &t, ("calendar-month", 11u32), under)));
            assert!(!ctx.read_response(egui::Id::unique(("calendar-month", 11u32))).unwrap().sense.senses_click());
            // 2026 is the last year: the arrow to the next one is off, the one to 2025 is on.
            pairs.push(("arrow", ink(&ctx, &mut s, &t, "calendar-previous", under), ink(&ctx, &mut s, &t, "calendar-next", under)));
            assert!(!ctx.read_response(egui::Id::unique("calendar-next")).unwrap().sense.senses_click());
            let mut s = fixture(&ctx, "plain");
            let on = ink(&ctx, &mut s, &t, ("calendar-day", 14u32), under);
            for day in [2u32, 28] {
                pairs.push(("day", on, ink(&ctx, &mut s, &t, ("calendar-day", day), under)));
                assert!(!ctx.read_response(egui::Id::unique(("calendar-day", day))).unwrap().sense.senses_click());
            }
            for (what, on, off) in pairs {
                let (apart, seen) = (contrast(on, off), contrast(off, under));
                if apart < 3. || seen < 1.5 {
                    failures.push(format!("{theme:?} {what}: {apart:.2} from the active ones (>= 3), {seen:.2} from the page (>= 1.5)"));
                }
            }
        }
        assert!(failures.is_empty(), "not grey enough:\n{}", failures.join("\n"));
    }

    #[test]
    fn the_number_reads_on_a_white_picture() {
        let veil = f64::from(VEIL.a()) / 255.;
        let lum = |c: f64| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        assert!(1.05 / (lum(1. - veil) + 0.05) >= 4.5, "white on the veil over white");
    }
}
