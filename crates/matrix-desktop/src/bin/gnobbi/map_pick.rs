//! The map that chooses the point to send: the whole screen on a phone, a large card in a wide window. The point is the centre of
//! the map, under a fixed pin; the reading of the position stays where it is, as a dot. Only the look: the caller owns the map
//! (projection, tiles, pan and zoom), fills `Picker`, paints the tiles into the rect `show` hands it, and acts on `Out`
//! (`action`, and `map`: the response of the map itself, sensing click and drag). Nothing here projects, loads or sends.
use crate::icons::Icon;
use crate::list::{one_line, rgb};
use eframe::egui::{self, Pos2, Rect, Sense, Vec2, pos2, vec2};
use matrix_desktop::{DesignTokens, SafeWebUrl, i18n};
use matrix_domain::Fix;

const PAD: f32 = 12.;
/// The card of a wide window.
const CARD: Vec2 = Vec2::new(960., 680.);
/// The round mark of the send row.
const MARK: f32 = 40.;
/// The pin: radius of its head and how far over the point the head's centre is.
const HEAD: f32 = 13.;
const STEM: f32 = 30.;

/// The reading of the device's position.
#[derive(Clone, Copy, PartialEq)]
pub enum Gps {
    Reading,
    Unavailable,
    /// `offset`: from the centre of the map to the reading, in points; `halo`: the accuracy as a radius in points (0 = none);
    /// `distance`: metres from the reading to the centre.
    At { offset: Vec2, halo: f32, distance: f64 },
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tiles {
    /// «Load maps automatically» is off and the user has not asked for this map: nothing is loaded, the view offers «Show map».
    Off,
    Loading,
    Ready,
}

pub struct Picker {
    /// The centre of the map: what «Send» sends. Carries the accuracy only while it is the reading.
    pub center: Fix,
    /// The centre is no longer the reading.
    pub moved: bool,
    pub zoom: f64,
    pub gps: Gps,
    pub tiles: Tiles,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Back to the panel, nothing sent.
    Close,
    Send,
    /// Centre the map on the reading again.
    Locate,
    /// The consent to load this map.
    ShowMap,
    /// One level in (1) or out (-1).
    Zoom(i8),
}

pub struct Out {
    pub action: Option<Action>,
    /// The map: its rect is where the tiles go (the pin is on its centre), its drags and clicks are the caller's.
    pub map: egui::Response,
    /// The credit's page, when it was clicked.
    pub link: Option<SafeWebUrl>,
}

/// The centre is the reading itself.
fn on_gps(s: &Picker) -> bool {
    !s.moved && matches!(s.gps, Gps::At { .. })
}

fn title(s: &Picker) -> &'static str {
    if on_gps(s) { i18n::t("Send current location") } else { i18n::t("Send this location") }
}

/// Whole metres up to 10 km, whole kilometres after: no decimals, so no decimal separator to localise.
fn distance_label(metres: f64) -> String {
    if metres < 10_000. { i18n::t("{n} m").replace("{n}", &format!("{}", metres.round())) } else { i18n::t("{n} km").replace("{n}", &format!("{}", (metres / 1000.).round())) }
}

/// The second line of the send row: the coordinates, then the accuracy of the reading or how far the chosen point is from it.
fn detail(s: &Picker) -> String {
    let extra = match (s.gps, s.moved, s.center.accuracy) {
        (Gps::At { distance, .. }, true, _) => Some(distance_label(distance)),
        (Gps::At { .. }, false, Some(u)) => Some(i18n::t("±{n} m").replace("{n}", &u.ceil().to_string())),
        _ => None,
    };
    extra.map_or_else(|| s.center.body(), |e| format!("{} · {e}", s.center.body()))
}

pub fn show(ctx: &egui::Context, s: &Picker, tiles: impl FnOnce(&egui::Ui, Rect), t: &DesignTokens) -> Out {
    let mut out = if crate::layout::compact(ctx) {
        let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
        egui::Area::new(egui::Id::unique("map-pick")).order(egui::Order::Foreground).fixed_pos(all.min).show(ctx, |ui| {
            ui.set_clip_rect(all); // the map runs under the status bar and the home indicator
            ui.allocate_rect(all, Sense::click()); // nothing under the map gets the taps
            body(ui, all, safe, s, tiles, false, t)
        }).inner
    } else {
        let size = CARD.min(ctx.content_rect().size() - Vec2::splat(48.));
        let frame = egui::Frame::popup(&ctx.style_of(ctx.theme())).fill(rgb(t.surface)).stroke(egui::Stroke::NONE).corner_radius(12).inner_margin(0);
        let modal = egui::Modal::new(egui::Id::unique("map-pick")).frame(frame).show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.set_clip_rect(rect);
            body(ui, rect, rect, s, tiles, true, t)
        });
        let close = modal.should_close();
        let mut out = modal.inner;
        if close {
            out.action = Some(Action::Close);
        }
        out
    };
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        out.action = Some(Action::Close);
    }
    out
}

/// `rect` is everything, `safe` where the controls may be. `head`: the card's title row with «Close» (the map of a card is square:
/// the card's round corners are the row's and the bar's); without it the map starts at the top and «Back» floats on it.
fn body(ui: &mut egui::Ui, rect: Rect, safe: Rect, s: &Picker, tiles: impl FnOnce(&egui::Ui, Rect), head: bool, t: &DesignTokens) -> Out {
    let mut action = None;
    let side = crate::metrics::button();
    let row_h = (side + 12.).max(56.);
    let head_h = if head { 8. + side + 8. } else { 0. };
    let bar = Rect::from_min_max(pos2(rect.left(), safe.bottom() - 8. - row_h - 8.), rect.max);
    let map = Rect::from_min_max(pos2(rect.left(), rect.top() + head_h), pos2(rect.right(), bar.top()));
    let centre = map.center();
    // What floats on the map: at least a finger wide, also with a mouse.
    let fab = side.max(44.);

    let map_resp = ui.interact(map, egui::Id::unique("map-pick-map"), Sense::click_and_drag());
    let spoken = format!("{}, {}, {}", i18n::t("Location"), s.center.body(), i18n::t("Zoom {n}").replace("{n}", &format!("{}", s.zoom.round())));
    map_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &spoken));
    ui.painter().rect_filled(map, 0., rgb(t.selected));
    tiles(ui, map);
    if map_resp.has_focus() {
        ui.painter().rect_stroke(map, 0., ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }

    let on_map = ui.painter_at(map);
    if let Gps::At { offset, halo, .. } = s.gps {
        if halo > 9. {
            on_map.circle_filled(centre + offset, halo, rgb(t.accent).gamma_multiply(0.18));
        }
        crate::place::marker(&on_map, centre + offset, t);
    }
    // The pin rises while the map is dragged; the small dot under it is the point.
    let lift = 10. * ui.ctx().animate_bool_with_time(egui::Id::unique("map-pick-lift"), map_resp.dragged(), 0.12);
    on_map.circle_filled(centre, 3., egui::Color32::from_black_alpha(110));
    let tip = centre - vec2(0., lift);
    teardrop(&on_map, tip + vec2(0., 2.5), HEAD + 2., STEM + 2.5, rgb(t.on_accent));
    teardrop(&on_map, tip, HEAD, STEM, rgb(t.accent));
    on_map.circle_filled(tip - vec2(0., STEM), 5., rgb(t.on_accent));

    // The status bar's band: its text is the theme's, the map under it is not.
    if safe.top() > rect.top() {
        ui.painter().rect_filled(Rect::from_min_max(rect.min, pos2(rect.right(), safe.top())), 0., rgb(t.surface).gamma_multiply(0.72));
    }
    let top = safe.top().max(map.top());
    match s.tiles {
        Tiles::Off => {
            let label = i18n::t("Show map");
            let text = one_line(ui, label, 15., rgb(t.text), (map.width() - 4. * PAD).max(20.));
            let r = Rect::from_center_size(pos2(centre.x, centre.y + 24. + fab / 2.), vec2(text.size().x + 2. * 18., fab));
            let resp = float(ui, r, egui::Id::unique("map-pick-show"), true, label, t);
            ui.painter().galley(r.center() - text.size() / 2., text, rgb(t.text));
            if resp.clicked() {
                action = Some(Action::ShowMap);
            }
        }
        Tiles::Loading => {
            let r = Rect::from_center_size(pos2(centre.x, top + PAD + fab / 2.), Vec2::splat(32.));
            float(ui, r, egui::Id::unique("map-pick-loading"), false, "", t).widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, i18n::t("Loading…")));
            spin(ui, r.center(), t);
        }
        Tiles::Ready => {}
    }

    if !head {
        let r = crate::dir::flip(map, Rect::from_min_size(pos2(map.left() + PAD, top + PAD), Vec2::splat(fab)));
        if float(ui, r, egui::Id::unique("map-pick-back"), true, i18n::t("Back"), t).clicked() {
            action = Some(Action::Close);
        }
        crate::icons::paint(ui.painter(), r.center(), Icon::CaretLeft, false, 20., rgb(t.text));
    }

    // «Current location», over the bar's end.
    let r = crate::dir::flip(map, Rect::from_min_size(pos2(map.right() - PAD - fab, map.bottom() - PAD - fab), Vec2::splat(fab)));
    let id = egui::Id::unique("map-pick-locate");
    match s.gps {
        Gps::At { .. } => {
            if float(ui, r, id, true, i18n::t("Current location"), t).clicked() {
                action = Some(Action::Locate);
            }
            target(ui.painter(), r.center(), rgb(if s.moved { t.text } else { t.accent }), !s.moved);
        }
        Gps::Reading => {
            float(ui, r, id, false, "", t).widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, i18n::t("Waiting for location")));
            spin(ui, r.center(), t);
        }
        Gps::Unavailable => {
            float(ui, r, id, false, "", t).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, false, i18n::t("Location not available")));
            let ink = rgb(t.secondary);
            target(ui.painter(), r.center(), ink, false);
            // The stroke that crosses it out, on a gap of the disc's colour so it reads over the rings.
            let d = Vec2::splat(9.);
            ui.painter().line_segment([r.center() - d + vec2(1.6, -1.6), r.center() + d + vec2(1.6, -1.6)], egui::Stroke::new(2.4, rgb(t.surface)));
            ui.painter().line_segment([r.center() - d, r.center() + d], egui::Stroke::new(1.8, ink));
        }
    }

    // With a mouse there is no pinch: the two zoom buttons, stacked over «Current location».
    if !crate::mobile::touch() {
        for (step, up, icon, name, id) in [(1, 2., Icon::Plus, i18n::t("Zoom in"), "map-pick-zoom-in"), (-1, 1., Icon::Minus, i18n::t("Zoom out"), "map-pick-zoom-out")] {
            let r = r.translate(vec2(0., -up * (fab + 8.)));
            if float(ui, r, egui::Id::unique(id), true, name, t).clicked() {
                action = Some(Action::Zoom(step));
            }
            crate::icons::paint(ui.painter(), r.center(), icon, false, 20., rgb(t.text));
        }
    }

    // The licence wants the credit next to the map.
    let mut link = None;
    if s.tiles != Tiles::Off {
        let slot = Rect::from_min_max(pos2(map.left() + PAD, map.bottom() - PAD - 20.), pos2(map.right() - PAD - fab - PAD, map.bottom() - PAD));
        ui.scope_builder(egui::UiBuilder::new().max_rect(crate::dir::flip(map, slot)), |ui| crate::dir::scope(ui, |ui| {
            egui::Frame::NONE.fill(rgb(t.surface).gamma_multiply(0.86)).corner_radius(6).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| link = crate::tiles::credit(ui, 11.));
        }));
    }

    if head {
        let inner = Rect::from_min_max(rect.min, pos2(rect.right(), map.top())).shrink2(vec2(PAD, 8.));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| crate::dir::scope(ui, |ui| {
            ui.allocate_ui_with_layout(vec2(ui.available_width(), side), crate::dir::row_rev(egui::Align::Center), |ui| {
                if crate::icons::button(ui, Icon::X, false, i18n::t("Close")).clicked() {
                    action = Some(Action::Close);
                }
                ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(i18n::t("Location")).size(crate::metrics::get().title).strong().color(rgb(t.text))).truncate().selectable(false));
                });
            });
        }));
    } else {
        ui.painter().rect_filled(bar, 0., rgb(t.surface));
    }
    ui.painter().hline(bar.x_range(), bar.top(), egui::Stroke::new(1., rgb(t.border)));
    let row = Rect::from_min_size(pos2(safe.left().max(rect.left()) + PAD, bar.top() + 8.), vec2(safe.width().min(rect.width()) - 2. * PAD, row_h));
    if send(ui, row, s, t) {
        action = Some(Action::Send);
    }
    Out { action, map: map_resp, link }
}

/// The send row: the round mark, what is sent and where. The whole row is the button. True when pressed.
fn send(ui: &mut egui::Ui, row: Rect, s: &Picker, t: &DesignTokens) -> bool {
    let resp = crate::metrics::clickable(ui.interact(row, egui::Id::unique("map-pick-send"), Sense::click()));
    let radius = crate::metrics::get().radius.max(10.);
    if resp.hovered() && crate::mobile::hover(ui.ctx()) || resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(row, radius, rgb(t.input));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(row, radius, ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
    // Worked out for LTR; `flip_pos`/`place` put each piece on its side.
    let c = pos2(row.left() + 6. + MARK / 2., row.center().y);
    ui.painter().circle_filled(crate::dir::flip_pos(row, c), MARK / 2., rgb(t.accent));
    crate::icons::paint(ui.painter(), crate::dir::flip_pos(row, c), Icon::PaperPlaneRight, true, 20., rgb(t.on_accent));
    let left = c.x + MARK / 2. + PAD;
    let width = (row.right() - PAD - left).max(20.);
    let (what, r#where) = (title(s), detail(s));
    let name = one_line(ui, what, 16., rgb(t.text), width);
    let data = one_line(ui, &r#where, 13., rgb(t.secondary), width);
    let y = row.center().y - (name.size().y + 2. + data.size().y) / 2.;
    let under = y + name.size().y + 2.;
    ui.painter().galley(crate::dir::place(row, pos2(left, y), name.size().x), name, rgb(t.text));
    ui.painter().galley(crate::dir::place(row, pos2(left, under), data.size().x), data, rgb(t.secondary));
    let spoken = format!("{what}, {where}");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &spoken));
    resp.clicked()
}

/// Something that floats on the map: a round-ended plate of the surface colour, readable on any tile. `active` = a button named `label`.
fn float(ui: &mut egui::Ui, rect: Rect, id: egui::Id, active: bool, label: &str, t: &DesignTokens) -> egui::Response {
    let resp = crate::metrics::clickable(ui.interact(rect, id, if active { Sense::click() } else { Sense::hover() }));
    let radius = egui::CornerRadius::same((rect.height() / 2.) as u8);
    let hot = active && (resp.hovered() && crate::mobile::hover(ui.ctx()) || resp.is_pointer_button_down_on());
    ui.painter().add(egui::Shadow { offset: [0, 2], blur: 8, spread: 0, color: egui::Color32::from_black_alpha(70) }.as_shape(rect, radius));
    ui.painter().rect(rect, radius, rgb(if hot { t.input } else { t.surface }), egui::Stroke::new(1., rgb(t.border)), egui::StrokeKind::Inside);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.), egui::CornerRadius::same((rect.height() / 2. + 2.) as u8), ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
    if active {
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    }
    resp
}

fn spin(ui: &egui::Ui, at: Pos2, t: &DesignTokens) {
    let time = crate::loading::motion(ui);
    crate::loading::ring(ui, at, 9., 1., time, t);
    if time.is_some() {
        ui.ctx().request_repaint();
    }
}

/// The «where I am» sign: a ring with four ticks; its heart is full while the map is on the reading.
fn target(p: &egui::Painter, c: Pos2, ink: egui::Color32, full: bool) {
    let stroke = egui::Stroke::new(1.8, ink);
    p.circle_stroke(c, 7., stroke);
    for d in [vec2(1., 0.), vec2(-1., 0.), vec2(0., 1.), vec2(0., -1.)] {
        p.line_segment([c + d * 7., c + d * 10.5], stroke);
    }
    if full {
        p.circle_filled(c, 3.2, ink);
    }
}

/// A pin with its point on `tip`: a round head of radius `r`, its centre `stem` over the point.
fn teardrop(p: &egui::Painter, tip: Pos2, r: f32, stem: f32, ink: egui::Color32) {
    let head = tip - vec2(0., stem);
    // Where the two sides touch the head.
    let a = (r / stem).acos();
    let touch = |sign: f32| head + r * vec2(sign * a.sin(), a.cos());
    p.circle_filled(head, r, ink);
    p.add(egui::Shape::convex_polygon(vec![touch(-1.), touch(1.), tip], ink, egui::Stroke::NONE));
}

/// Debug builds, GNOBBI_EGUI_VIEW=map-pick[-moved|-loading|-off|-nogps|-reading]: the view alone with made-up points, no account and no
/// reading. GNOBBI_EGUI_MAP=1 paints real tiles around the centre.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("map-pick") else { return };
    let s = fixture(state.trim_start_matches('-'));
    let real = s.tiles == Tiles::Ready && matrix_desktop::hooks::var_os("GNOBBI_EGUI_MAP").is_some();
    show(ctx, &s, |ui, rect| if real { demo_tiles(ui, rect, &s.center) }, t);
}

/// The demo's map: the tiles of `place`'s fixed zoom around `fix`.
#[cfg(debug_assertions)]
fn demo_tiles(ui: &egui::Ui, rect: Rect, fix: &Fix) {
    let (cx, cy) = crate::place::world_px(fix);
    let (w, h) = (f64::from(rect.width()) / 2., f64::from(rect.height()) / 2.);
    for ty in ((cy - h) / 256.).floor() as i64..=((cy + h) / 256.).floor() as i64 {
        for tx in ((cx - w) / 256.).floor() as i64..=((cx + w) / 256.).floor() as i64 {
            let min = rect.center() + vec2(((tx * 256) as f64 - cx) as f32, ((ty * 256) as f64 - cy) as f32);
            if let Some(tex) = crate::tiles::get(ui.ctx(), (15, tx as u32, ty as u32)) {
                ui.painter_at(rect).image(tex.id(), Rect::from_min_size(min, Vec2::splat(256.)), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), egui::Color32::WHITE);
            }
        }
    }
}

#[cfg(any(debug_assertions, test))]
fn fixture(state: &str) -> Picker {
    let gps = Fix { lat: 45.4642, lon: 9.19, accuracy: Some(12.) };
    let chosen = Fix { lat: 45.4668, lon: 9.1869, accuracy: None };
    let (a, b) = (crate::place::world_px(&gps), crate::place::world_px(&chosen));
    let away = Gps::At { offset: vec2((a.0 - b.0) as f32, (a.1 - b.1) as f32), halo: 22., distance: 377. };
    let here = Gps::At { offset: Vec2::ZERO, halo: 22., distance: 0. };
    let (center, moved, gps, tiles) = match state {
        "moved" => (chosen, true, away, Tiles::Ready),
        "off" => (chosen, true, away, Tiles::Off),
        "loading" => (gps, false, here, Tiles::Loading),
        "nogps" => (chosen, false, Gps::Unavailable, Tiles::Ready),
        "reading" => (chosen, false, Gps::Reading, Tiles::Ready),
        _ => (gps, false, here, Tiles::Ready),
    };
    Picker { center, moved, zoom: 15., gps, tiles }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few frames of the view, the last ones with `events`: the action, and the rect of the widget with `id`.
    fn run(ctx: &egui::Context, s: &Picker, screen: Vec2, events: Vec<Vec<egui::Event>>) -> (Option<Action>, Rect) {
        let mut action = None;
        let mut map = Rect::NOTHING;
        for frame in std::iter::repeat_n(Vec::new(), 3).chain(events) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)), events: frame, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let out = show(ui.ctx(), s, |_, _| {}, &matrix_desktop::DARK);
                action = action.or(out.action);
                map = out.map.rect;
            });
            out.textures_delta.clear();
        }
        (action, map)
    }

    fn tap(at: Pos2) -> Vec<Vec<egui::Event>> {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        vec![vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]]
    }

    #[test]
    fn the_second_line_says_the_accuracy_on_the_reading_and_the_distance_off_it() {
        assert_eq!(detail(&fixture("")), "45.464200, 9.190000 · ±12 m");
        assert_eq!(detail(&fixture("moved")), "45.466800, 9.186900 · 377 m");
        assert_eq!(detail(&fixture("nogps")), "45.466800, 9.186900");
        assert_eq!((title(&fixture("")), title(&fixture("moved")), title(&fixture("nogps"))), ("Send current location", "Send this location", "Send this location"));
        assert_eq!((distance_label(9_999.4), distance_label(12_600.)), ("9999 m".to_owned(), "13 km".to_owned()));
    }

    #[test]
    fn every_control_fits_a_phone_and_a_wide_window_and_does_its_one_thing() {
        crate::mobile::FORCE_TOUCH.set(true);
        // A phone at a large system text size is ~262 pt wide; 436 and 1280 are the two reference widths.
        for screen in [Vec2::new(262., 520.), Vec2::new(436., 860.), Vec2::new(1280., 800.), Vec2::new(1280., 420.)] {
            for state in ["", "moved", "off", "loading", "nogps", "reading"] {
                let ctx = crate::icons::test_context();
                crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
                let s = fixture(state);
                let (action, map) = run(&ctx, &s, screen, vec![]);
                assert_eq!(action, None, "{screen:?} {state}: nothing happens by itself");
                let rect = |name: &str| ctx.read_response(egui::Id::unique(name)).map(|r| r.rect);
                let (send, locate) = (rect("map-pick-send").unwrap(), rect("map-pick-locate").unwrap());
                let all = Rect::from_min_size(Pos2::ZERO, screen);
                assert!(all.contains_rect(send) && all.contains_rect(locate) && all.contains_rect(map), "{screen:?} {state}: {send:?} {locate:?} {map:?}");
                assert!(map.bottom() <= send.top() && map.contains_rect(locate) && map.height() >= 160., "{screen:?} {state}: the bar is under the map: {map:?} {send:?}");
                assert!(send.height() >= 44. && locate.width() >= 44. && locate.height() >= 44., "{screen:?} {state}: touch targets");
                // The pin's point is free: no control covers the centre of the map.
                for name in ["map-pick-locate", "map-pick-zoom-in", "map-pick-zoom-out", "map-pick-back", "map-pick-show", "map-pick-loading"] {
                    assert!(rect(name).is_none_or(|r| !r.contains(map.center()) && !r.intersects(Rect::from_center_size(map.center() - vec2(0., STEM / 2.), vec2(2. * HEAD, STEM + 2. * HEAD)))), "{screen:?} {state}: {name} covers the pin");
                }
                assert_eq!(run(&ctx, &s, screen, tap(send.center())).0, Some(Action::Send), "{screen:?} {state}");
                assert_eq!(run(&ctx, &s, screen, tap(locate.center())).0, matches!(s.gps, Gps::At { .. }).then_some(Action::Locate), "{screen:?} {state}");
                assert_eq!(run(&ctx, &s, screen, tap(map.center())).0, None, "{screen:?} {state}: a tap on the map is the caller's");
                if let Some(show) = rect("map-pick-show") {
                    assert!(state == "off" && show.height() >= 44. && map.contains_rect(show), "{screen:?} {state}: {show:?}");
                    assert_eq!(run(&ctx, &s, screen, tap(show.center())).0, Some(Action::ShowMap));
                } else {
                    assert_ne!(state, "off", "{screen:?}: «Show map» is missing");
                }
                // Phone: «Back» floats on the map. Card: «Close» in the title row, found by its place (the end of the row over the map).
                let close = rect("map-pick-back").map_or(pos2(map.right() - PAD - crate::metrics::button() / 2., map.top() - 8. - crate::metrics::button() / 2.), |r| r.center());
                assert_eq!(run(&ctx, &s, screen, tap(close)).0, Some(Action::Close), "{screen:?} {state}: {close:?}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }
}
