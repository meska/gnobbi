//! The full-screen map that chooses the point to send (`map_pick` is its look, `map_view` its projection). The centre of the
//! map is the point: drag pans; pinch, double tap, the wheel, the mouse's two buttons and, on a focused map, `+`/`-` zoom; the
//! arrows pan a focused map. The desktop dialog reopens on the last sent point and zoom, also after a restart. «Send» sends the centre. Untouched, the point is the
//! reading (event `m.self`, with its accuracy); once the map was moved it is a chosen place (`m.pin`, no accuracy).
//! Phone: opened by a tap on the panel's map, «Back» returns to the panel with nothing sent. Desktop: this IS the dialog; it
//! starts from the system's position when one arrives and from a neutral world view otherwise.
//! Tiles: the app's own in-memory store (`crate::tiles`, shared with the bubbles), only those in view. With «Load maps
//! automatically» off nothing is requested until the user taps «Show map».
use super::{Outcome, Place, STATE, State, lock};
use crate::map_pick::{self, Action, Gps, Picker, Tiles};
use crate::map_view::{MIN_ZOOM, MapView};
use crate::session::Session;
use eframe::egui::{self, Pos2, Rect, Vec2, pos2, vec2};
use matrix_desktop::SafeWebUrl;
use matrix_domain::Fix;
use std::cell::{Cell, RefCell};

/// Where the map starts when nothing is known: the world.
const NEUTRAL: Fix = Fix { lat: 20., lon: 0., accuracy: None };
/// The level on the reading.
const READING_ZOOM: f64 = 15.;

struct Dialog {
    view: MapView,
    /// The device's position, once known.
    gps: Option<Fix>,
    /// The system said no or has no position (desktop, no reading will come).
    no_gps: bool,
    /// The user tapped «Show map» (with the preference off).
    consent: bool,
    /// Some tile in view is not here yet (last frame).
    loading: bool,
    /// Opened from the phone's panel: «Back» returns to it, and its reading stays.
    panel: bool,
    /// The session's last sent place is not applied yet (first frame).
    fresh: bool,
    /// The map is on the last sent place: it can be sent again as it is.
    remembered: bool,
}

thread_local! {
    static DIALOG: RefCell<Option<Dialog>> = const { RefCell::new(None) };
}

pub fn active() -> bool {
    DIALOG.with(|d| d.borrow().is_some())
}

/// `fix`: the reading to start on (none = the neutral world view, the reading may come later).
pub fn open(fix: Option<Fix>, panel: bool) {
    let at = fix.unwrap_or(NEUTRAL);
    let zoom = if fix.is_some() { READING_ZOOM } else { MIN_ZOOM };
    let view = MapView::new(at.lat, at.lon, zoom, 400., 600.);
    DIALOG.with(|d| *d.borrow_mut() = Some(Dialog { view, gps: fix, no_gps: false, consent: false, loading: true, panel, fresh: !panel && fix.is_none(), remembered: false }));
}

/// What a frame ended with.
#[derive(Debug, PartialEq)]
enum Done {
    Close,
    /// The point and whether the map was moved off the reading.
    Send(Fix, bool),
}

impl Dialog {
    fn moved(&self) -> bool {
        self.gps.is_none() || self.view.moved()
    }

    /// What «Send» sends: the reading itself while the map is on it, the centre after a move.
    fn center(&self) -> Fix {
        match self.gps {
            Some(gps) if !self.view.moved() => gps,
            _ => {
                let (lat, lon) = self.view.point();
                Fix::new(lat, lon, None).unwrap_or(NEUTRAL)
            }
        }
    }

    fn gps(&self) -> Gps {
        let Some(gps) = self.gps else { return if self.no_gps { Gps::Unavailable } else { Gps::Reading } };
        let center = self.center();
        let (here, there) = (self.view.to_pixel(gps.lat, gps.lon), self.view.to_pixel(center.lat, center.lon));
        let halo = gps.accuracy.map_or(0., |u| u / metres_per_point(gps.lat, self.view.zoom()));
        Gps::At { offset: vec2((here.0 - there.0) as f32, (here.1 - there.1) as f32), halo: halo as f32, distance: metres_between(&gps, &center) }
    }

    /// Starts on the place last sent from this session (the point and the zoom).
    fn restore(&mut self, (fix, zoom): Place) {
        self.view = MapView::new(fix.lat, fix.lon, zoom, 400., 600.);
        self.remembered = true;
    }

    /// The system's answer, on desktop: the starting point unless the user already moved the map.
    fn take_reading(&mut self) {
        let mut state = lock(&STATE);
        match *state {
            State::Reading | State::Idle => return,
            State::Done(Outcome::Fix(fix)) => {
                let first = self.gps.is_none();
                let was_moved = self.view.moved();
                self.view.set_gps(fix.lat, fix.lon);
                if first && !was_moved {
                    self.view.set_zoom(READING_ZOOM);
                }
                self.gps = Some(fix);
            }
            State::Done(_) => self.no_gps = true,
        }
        *state = State::Idle;
    }
}

/// Metres on the ground under one point of the screen (256-point tiles, Web Mercator).
fn metres_per_point(lat: f64, zoom: f64) -> f64 {
    156_543.033_92 * lat.to_radians().cos() / zoom.exp2()
}

/// Great-circle distance in metres.
fn metres_between(a: &Fix, b: &Fix) -> f64 {
    let (p, q) = (a.lat.to_radians(), b.lat.to_radians());
    let h = ((q - p) / 2.).sin().powi(2) + p.cos() * q.cos() * ((b.lon - a.lon).to_radians() / 2.).sin().powi(2);
    2. * 6_371_008.8 * h.sqrt().min(1.).asin()
}

/// One frame: the view, then what the finger or the mouse did to the map.
fn frame(ctx: &egui::Context, d: &mut Dialog, t: &matrix_desktop::DesignTokens) -> (Option<Done>, Option<SafeWebUrl>) {
    let load = crate::place::auto() || d.consent;
    let picker = Picker {
        center: d.center(),
        moved: d.moved(),
        zoom: d.view.zoom(),
        gps: d.gps(),
        tiles: if !load { Tiles::Off } else if d.loading { Tiles::Loading } else { Tiles::Ready },
    };
    let missing = Cell::new(false);
    let view = &mut d.view;
    let out = map_pick::show(
        ctx,
        &picker,
        |ui, rect| {
            view.resize(f64::from(rect.width()), f64::from(rect.height()));
            if !load {
                return; // no consent, no request
            }
            let painter = ui.painter_at(rect);
            for p in view.visible_tiles() {
                match crate::tiles::get(ui.ctx(), p.key) {
                    Some(tex) => {
                        let at = Rect::from_min_size(rect.min + vec2(p.x as f32, p.y as f32), Vec2::splat(p.size as f32));
                        painter.image(tex.id(), at, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), egui::Color32::WHITE);
                    }
                    None => missing.set(true),
                }
            }
        },
        t,
    );
    d.loading = missing.get();

    let map = &out.map;
    if !crate::mobile::touch() && (map.clicked() || map.drag_started()) {
        map.request_focus();
    }
    let mut keys = (Vec2::ZERO, 0i8);
    if map.has_focus() {
        // The map keeps the arrows while it has the focus (Tab and Esc still leave it).
        let keep = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
        ctx.memory_mut(|m| m.set_focus_lock_filter(map.id, keep));
        keys = ctx.input(keys_pressed);
    }
    let focus = |p: Pos2| (f64::from(p.x - map.rect.left()), f64::from(p.y - map.rect.top()));
    let before = (d.view.point(), d.view.zoom());
    if map.dragged() {
        let by = map.drag_delta();
        d.view.pan(f64::from(by.x), f64::from(by.y));
    }
    if map.double_clicked()
        && let Some(p) = map.interact_pointer_pos()
    {
        let (x, y) = focus(p);
        d.view.double_tap(x, y);
    }
    let (pinch, scroll, fingers) = ctx.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y, i.multi_touch().map(|m| m.center_pos)));
    if let Some(p) = fingers.or_else(|| ctx.pointer_hover_pos()).filter(|p| map.rect.contains(*p)) {
        let (x, y) = focus(p);
        if pinch != 1. {
            d.view.pinch(x, y, f64::from(pinch));
        } else if scroll != 0. {
            d.view.wheel(x, y, f64::from(scroll));
        }
    }
    let (pan, mut steps) = keys;
    if pan != Vec2::ZERO {
        // An arrow shows what is that way: the map slides the opposite one.
        d.view.pan(f64::from(-pan.x), f64::from(-pan.y));
    }
    if let Some(Action::Zoom(step)) = out.action {
        steps += step;
    }
    if steps != 0 {
        d.view.set_zoom(d.view.zoom() + f64::from(steps));
    }
    if before != (d.view.point(), d.view.zoom()) {
        ctx.request_repaint(); // the tiles are painted from the state at the start of the frame
    }

    let done = match out.action {
        Some(Action::Close) => Some(Done::Close),
        // With no reading, only a point the user chose is sent.
        Some(Action::Send) if d.gps.is_some() || d.view.moved() || d.remembered => Some(Done::Send(d.center(), d.moved())),
        Some(Action::Locate) => {
            if d.gps.is_some() {
                d.view.recenter();
            }
            None
        }
        Some(Action::ShowMap) => {
            d.consent = true;
            None
        }
        _ => None,
    };
    (done, out.link)
}

/// What the keys asked of a focused map: the arrows as points to pan, `+`/`-` as levels.
fn keys_pressed(i: &egui::InputState) -> (Vec2, i8) {
    let down = |k| f32::from(u8::from(i.key_pressed(k)));
    let pan = vec2(down(egui::Key::ArrowRight) - down(egui::Key::ArrowLeft), down(egui::Key::ArrowDown) - down(egui::Key::ArrowUp)) * 80.;
    let zoom = i8::from(i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)) - i8::from(i.key_pressed(egui::Key::Minus));
    (pan, zoom)
}

/// The page to open when the credit was clicked, if it was.
pub fn show(ctx: &egui::Context, s: &mut Session, t: &matrix_desktop::DesignTokens) -> Option<SafeWebUrl> {
    let mut sent = None;
    let mut link = None;
    DIALOG.with(|cell| {
        let mut slot = cell.borrow_mut();
        let Some(dialog) = slot.as_mut() else { return };
        if std::mem::take(&mut dialog.fresh)
            && let Some(place) = s.last_place
        {
            dialog.restore(place);
        }
        if !dialog.panel {
            dialog.take_reading(); // after the restore: a reading wins over the remembered place
        }
        let panel = dialog.panel;
        let (done, url) = frame(ctx, dialog, t);
        link = url;
        match done {
            Some(Done::Send(fix, moved)) => {
                sent = Some((fix, moved, dialog.view.zoom()));
                *slot = None;
                *lock(&STATE) = State::Idle;
            }
            Some(Done::Close) => {
                *slot = None;
                if !panel {
                    *lock(&STATE) = State::Idle; // a late reading must not reopen it
                }
            }
            None => {}
        }
    });
    if let Some((fix, moved, zoom)) = sent {
        if s.draft_scope.is_some() {
            s.remember_place(fix, zoom); // only when the send is queued
        }
        s.send_location(fix, moved);
    }
    link
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made-up point; its zoom-15 tile is the one the consent test looks for.
    const FAKE: Fix = Fix { lat: -12.3456, lon: 78.9012, accuracy: Some(25.) };

    fn dialog() -> Dialog {
        Dialog { view: MapView::new(FAKE.lat, FAKE.lon, READING_ZOOM, 400., 600.), gps: Some(FAKE), no_gps: false, consent: false, loading: true, panel: true, fresh: false, remembered: false }
    }

    /// Frames with the given pointer events (three idle ones first); the first thing the dialog ended with.
    fn run(ctx: &egui::Context, d: &mut Dialog, frames: Vec<Vec<egui::Event>>) -> Option<Done> {
        run_at(ctx, d, vec2(436., 860.), frames)
    }

    fn run_at(ctx: &egui::Context, d: &mut Dialog, size: Vec2, frames: Vec<Vec<egui::Event>>) -> Option<Done> {
        let mut done = None;
        for events in std::iter::repeat_n(Vec::new(), 3).chain(frames) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| done = done.take().or(frame(ui.ctx(), d, &matrix_desktop::DARK).0));
            out.textures_delta.clear();
        }
        done
    }

    fn button(at: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    fn tap(at: Pos2) -> Vec<Vec<egui::Event>> {
        vec![vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)], vec![]]
    }

    fn drag(from: Pos2, by: Vec2) -> Vec<Vec<egui::Event>> {
        let to = from + by;
        vec![vec![egui::Event::PointerMoved(from)], vec![button(from, true)], vec![egui::Event::PointerMoved(from + by / 2.)], vec![egui::Event::PointerMoved(to)], vec![button(to, false)], vec![]]
    }

    fn rect(ctx: &egui::Context, name: &str) -> Rect {
        ctx.read_response(egui::Id::unique(name)).unwrap().rect
    }

    #[test]
    fn untouched_the_reading_goes_out_as_it_is_and_a_dragged_map_sends_its_centre() {
        crate::mobile::FORCE_TOUCH.set(true);
        crate::tiles::hold_downloads(true);
        let ctx = crate::icons::test_context();
        let mut d = dialog();
        assert_eq!(run(&ctx, &mut d, vec![]), None);
        let (send, map) = (rect(&ctx, "map-pick-send"), rect(&ctx, "map-pick-map"));
        assert_eq!(run(&ctx, &mut d, tap(send.center())), Some(Done::Send(FAKE, false)), "on the reading: m.self, with its accuracy");

        assert_eq!(run(&ctx, &mut d, drag(map.center(), vec2(80., 0.))), None);
        assert!(d.view.moved());
        let Some(Done::Send(fix, true)) = run(&ctx, &mut d, tap(send.center())) else { panic!("a moved map must send as chosen") };
        assert_eq!(fix.accuracy, None);
        assert!(fix.lon < FAKE.lon && (fix.lat - FAKE.lat).abs() < 1e-3, "the map followed the finger east, so the centre is west: {fix:?}");

        // «Current location» puts it back on the reading.
        assert_eq!(run(&ctx, &mut d, tap(rect(&ctx, "map-pick-locate").center())), None);
        assert!(!d.view.moved());
        assert_eq!(run(&ctx, &mut d, tap(send.center())), Some(Done::Send(FAKE, false)));
        crate::tiles::hold_downloads(false);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn back_closes_without_sending_and_the_wheel_and_double_tap_zoom() {
        crate::mobile::FORCE_TOUCH.set(true);
        crate::tiles::hold_downloads(true);
        let ctx = crate::icons::test_context();
        let mut d = dialog();
        run(&ctx, &mut d, vec![]);
        let map = rect(&ctx, "map-pick-map");
        let z = d.view.zoom();
        run(&ctx, &mut d, vec![vec![egui::Event::PointerMoved(map.center())], vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, source: egui::MouseWheelSource::Wheel, delta: vec2(0., 120.), phase: egui::TouchPhase::Move, modifiers: Default::default() }], vec![]]);
        assert!(d.view.zoom() > z, "the wheel zooms in");
        let z = d.view.zoom();
        run(&ctx, &mut d, vec![vec![egui::Event::PointerMoved(map.center())], vec![button(map.center(), true)], vec![button(map.center(), false)], vec![button(map.center(), true)], vec![button(map.center(), false)], vec![]]);
        assert!(d.view.zoom() > z, "a double tap zooms in");
        assert_eq!(run(&ctx, &mut d, tap(rect(&ctx, "map-pick-back").center())), Some(Done::Close));
        crate::tiles::hold_downloads(false);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn no_tile_is_asked_until_the_user_agrees_with_the_preference_off() {
        crate::mobile::FORCE_TOUCH.set(true);
        crate::tiles::hold_downloads(true);
        crate::place::set_auto(false);
        let ctx = crate::icons::test_context();
        let mut d = dialog();
        let (x, y) = crate::place::world_px(&FAKE);
        let key = (15, (x / 256.) as u32, (y / 256.) as u32);
        run(&ctx, &mut d, vec![]);
        assert!(!crate::tiles::asked(key), "a tile was asked without consent");
        assert_eq!(run(&ctx, &mut d, tap(rect(&ctx, "map-pick-show").center())), None);
        run(&ctx, &mut d, vec![]);
        assert!(crate::tiles::asked(key), "«Show map» must start the tiles");
        crate::tiles::hold_downloads(false);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn without_a_reading_only_a_chosen_point_is_sent() {
        crate::mobile::FORCE_TOUCH.set(true);
        crate::tiles::hold_downloads(true);
        let ctx = crate::icons::test_context();
        let mut d = dialog();
        d.gps = None;
        d.view = MapView::new(NEUTRAL.lat, NEUTRAL.lon, MIN_ZOOM, 400., 600.);
        run(&ctx, &mut d, vec![]);
        let (send, map) = (rect(&ctx, "map-pick-send"), rect(&ctx, "map-pick-map"));
        assert_eq!(run(&ctx, &mut d, tap(send.center())), None, "nothing chosen, nothing sent");
        run(&ctx, &mut d, drag(map.center(), vec2(40., 30.)));
        let Some(Done::Send(_, true)) = run(&ctx, &mut d, tap(send.center())) else { panic!("a chosen point is sent as a pin") };
        crate::tiles::hold_downloads(false);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    // The same flow at phone and desktop widths, using made-up coordinates.
    const SIZES: [Vec2; 2] = [vec2(436., 860.), vec2(1280., 800.)];

    fn touch(id: u64, at: Pos2, phase: egui::TouchPhase) -> egui::Event {
        egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(id), phase, pos: at, force: None }
    }

    fn setup(size: Vec2, at: Fix, zoom: f64) -> (egui::Context, Dialog) {
        crate::mobile::FORCE_TOUCH.set(true);
        crate::tiles::hold_downloads(true);
        let ctx = crate::icons::test_context();
        let mut d = dialog();
        d.gps = Some(at);
        d.view = MapView::new(at.lat, at.lon, zoom, 400., 600.);
        run_at(&ctx, &mut d, size, vec![]);
        (ctx, d)
    }

    fn teardown() {
        crate::tiles::hold_downloads(false);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_drag_of_n_pixels_moves_the_point_by_n_pixels_at_both_widths() {
        for size in SIZES {
            let (ctx, mut d) = setup(size, FAKE, 15.);
            let (send, map) = (rect(&ctx, "map-pick-send"), rect(&ctx, "map-pick-map"));
            let before = d.view.point();
            run_at(&ctx, &mut d, size, drag(map.center(), vec2(120., 0.)));
            let after = d.view.point();
            // At zoom 15 a point is 360 / (256 * 2^15) degrees of longitude: the map follows the finger east, the centre goes west.
            let want = 120. * 360. / (256. * 15f64.exp2());
            let got = before.1 - after.1;
            assert!((got - want).abs() < want * 0.35, "{size:?}: dragged 120 px, centre moved {got} deg, expected about {want}");
            assert!((before.0 - after.0).abs() < 1e-6, "{size:?}: a horizontal drag must not move the latitude");
            let Some(Done::Send(fix, true)) = run_at(&ctx, &mut d, size, tap(send.center())) else { panic!("{size:?}: a moved map sends as m.pin") };
            assert_eq!((fix.lat, fix.lon), after, "{size:?}: the centre IS the sent point");
            assert_eq!(fix.accuracy, None);
            teardown();
        }
    }

    #[test]
    fn a_vertical_drag_moves_the_latitude_the_right_way() {
        for size in SIZES {
            let (ctx, mut d) = setup(size, FAKE, 15.);
            let map = rect(&ctx, "map-pick-map");
            let before = d.view.point();
            run_at(&ctx, &mut d, size, drag(map.center(), vec2(0., 100.)));
            assert!(d.view.point().0 > before.0, "{size:?}: dragging down shows the north, the centre goes north");
            teardown();
        }
    }

    #[test]
    fn a_chosen_point_survives_zooming_out_and_locate_goes_back_to_the_exact_reading() {
        for size in SIZES {
            let (ctx, mut d) = setup(size, FAKE, 15.);
            let (send, map) = (rect(&ctx, "map-pick-send"), rect(&ctx, "map-pick-map"));
            run_at(&ctx, &mut d, size, drag(map.center(), vec2(60., 0.)));
            let chosen = d.view.point();
            d.view.set_zoom(crate::map_view::MIN_ZOOM);
            assert_eq!(d.view.point(), chosen, "{size:?}");
            let Some(Done::Send(fix, true)) = run_at(&ctx, &mut d, size, tap(send.center())) else { panic!("{size:?}: must send the chosen point") };
            assert_eq!((fix.lat, fix.lon, fix.accuracy), (chosen.0, chosen.1, None), "{size:?}");
            run_at(&ctx, &mut d, size, tap(rect(&ctx, "map-pick-locate").center()));
            assert!(!d.view.moved());
            assert_eq!(run_at(&ctx, &mut d, size, tap(send.center())), Some(Done::Send(FAKE, false)), "{size:?}");
            teardown();
        }
    }

    #[test]
    fn untouched_it_is_m_self_with_the_accuracy_at_both_widths() {
        for size in SIZES {
            let (ctx, mut d) = setup(size, FAKE, 15.);
            let send = rect(&ctx, "map-pick-send");
            assert_eq!(run_at(&ctx, &mut d, size, tap(send.center())), Some(Done::Send(FAKE, false)), "{size:?}");
            teardown();
        }
    }

    #[test]
    fn pinch_wheel_and_double_tap_zoom_at_both_widths() {
        for size in SIZES {
            let (ctx, mut d) = setup(size, FAKE, 12.);
            let map = rect(&ctx, "map-pick-map");
            let c = map.center();
            // Trackpad pinch (Zoom event): 2x = one level.
            let z = d.view.zoom();
            run_at(&ctx, &mut d, size, vec![vec![egui::Event::PointerMoved(c)], vec![egui::Event::Zoom(2.)], vec![]]);
            assert!(d.view.zoom() > z + 0.9 && d.view.zoom() < z + 1.1, "{size:?}: pinch out 2x = +1 level, got {} from {z}", d.view.zoom());
            // Two real fingers moving apart (multi touch).
            let z = d.view.zoom();
            let (a, b) = (c - vec2(30., 0.), c + vec2(30., 0.));
            run_at(&ctx, &mut d, size, vec![
                vec![touch(1, a, egui::TouchPhase::Start), touch(2, b, egui::TouchPhase::Start)],
                vec![touch(1, a - vec2(30., 0.), egui::TouchPhase::Move), touch(2, b + vec2(30., 0.), egui::TouchPhase::Move)],
                vec![touch(1, a - vec2(60., 0.), egui::TouchPhase::Move), touch(2, b + vec2(60., 0.), egui::TouchPhase::Move)],
                vec![touch(1, a - vec2(60., 0.), egui::TouchPhase::End), touch(2, b + vec2(60., 0.), egui::TouchPhase::End)],
                vec![],
            ]);
            assert!(d.view.zoom() > z + 0.5, "{size:?}: two fingers apart must zoom in, got {} from {z}", d.view.zoom());
            // Wheel out.
            let z = d.view.zoom();
            run_at(&ctx, &mut d, size, vec![vec![egui::Event::PointerMoved(c)], vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, source: egui::MouseWheelSource::Wheel, delta: vec2(0., -120.), phase: egui::TouchPhase::Move, modifiers: Default::default() }], vec![]]);
            assert!(d.view.zoom() < z, "{size:?}: wheel down zooms out");
            // Let the wheel's smooth scrolling finish, then double tap off centre: the point under the finger stays under it.
            run_at(&ctx, &mut d, size, vec![vec![]; 60]);
            let z = d.view.zoom();
            let at = c + vec2(60., 40.);
            let under = d.view.to_coord(f64::from(at.x - map.left()), f64::from(at.y - map.top()));
            run_at(&ctx, &mut d, size, vec![vec![egui::Event::PointerMoved(at)], vec![button(at, true)], vec![button(at, false)], vec![button(at, true)], vec![button(at, false)], vec![]]);
            assert!((d.view.zoom() - z - 1.).abs() < 1e-6, "{size:?}: double tap = +1 level, was {z} now {}", d.view.zoom());
            let now = d.view.to_coord(f64::from(at.x - map.left()), f64::from(at.y - map.top()));
            assert!((under.0 - now.0).abs() < 1e-6 && (under.1 - now.1).abs() < 1e-6, "{size:?}: the tapped point must stay put");
            teardown();
        }
    }

    #[test]
    fn zoom_never_leaves_min_and_max_through_the_ui() {
        for size in SIZES {
            let (ctx, mut d) = setup(size, FAKE, 15.);
            let c = rect(&ctx, "map-pick-map").center();
            for _ in 0..6 {
                run_at(&ctx, &mut d, size, vec![vec![egui::Event::PointerMoved(c)], vec![egui::Event::Zoom(4.)], vec![]]);
            }
            assert_eq!(d.view.zoom(), crate::map_view::MAX_ZOOM_F, "{size:?}");
            for _ in 0..10 {
                run_at(&ctx, &mut d, size, vec![vec![egui::Event::PointerMoved(c)], vec![egui::Event::Zoom(0.25)], vec![]]);
            }
            assert_eq!(d.view.zoom(), MIN_ZOOM, "{size:?}");
            let (lat, lon) = d.view.point();
            assert!(Fix::new(lat, lon, None).is_some(), "{size:?}: the centre stays a valid fix at min zoom: {lat} {lon}");
            teardown();
        }
    }

    #[test]
    fn the_longitude_across_180_and_the_extreme_latitudes_still_send_a_valid_point() {
        for size in SIZES {
            for (lat, lon, by) in [(0.5, 179.999, vec2(-200., 0.)), (0.5, -179.999, vec2(200., 0.)), (-0.5, 180., vec2(-50., 0.)), (84.9, 10., vec2(0., -300.)), (-84.9, 10., vec2(0., 300.))] {
                let at = Fix { lat, lon, accuracy: None };
                let (ctx, mut d) = setup(size, at, 6.);
                let (send, map) = (rect(&ctx, "map-pick-send"), rect(&ctx, "map-pick-map"));
                run_at(&ctx, &mut d, size, drag(map.center(), by));
                let Some(Done::Send(fix, true)) = run_at(&ctx, &mut d, size, tap(send.center())) else { panic!("{size:?} {lat},{lon}: nothing sent") };
                assert!((-180. ..=180.).contains(&fix.lon) && fix.lat.abs() <= 85.06, "{size:?} {lat},{lon} -> {fix:?}");
                if lon.abs() > 179. {
                    assert!(fix.lon.abs() > 170., "{size:?}: across the seam the centre stays near it, not a world away: {fix:?}");
                }
                teardown();
            }
        }
    }

    #[test]
    fn with_maps_off_no_tile_is_asked_however_the_map_is_moved_at_both_widths() {
        // The asked-tiles log is global: each width gets its own point.
        for (i, size) in SIZES.into_iter().enumerate() {
            crate::place::set_auto(false);
            let (ctx, mut d) = setup(size, Fix { lat: 41.7777, lon: -23.4321 - 10. * i as f64, accuracy: None }, 15.);
            let map = rect(&ctx, "map-pick-map");
            run_at(&ctx, &mut d, size, drag(map.center(), vec2(90., 40.)));
            run_at(&ctx, &mut d, size, vec![vec![egui::Event::PointerMoved(map.center())], vec![egui::Event::Zoom(1.5)], vec![]]);
            run_at(&ctx, &mut d, size, vec![]);
            assert!(d.view.wanted(true).iter().all(|k| !crate::tiles::asked(*k)), "{size:?}: a tile was asked with maps off");
            run_at(&ctx, &mut d, size, tap(rect(&ctx, "map-pick-show").center()));
            run_at(&ctx, &mut d, size, vec![]);
            assert!(d.view.wanted(true).iter().any(|k| crate::tiles::asked(*k)), "{size:?}: «Show map» must start the tiles");
            teardown();
        }
    }

    fn key(k: egui::Key) -> Vec<Vec<egui::Event>> {
        vec![vec![egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }], vec![]]
    }

    #[test]
    fn a_mouse_gets_zoom_buttons_that_keep_the_centre() {
        crate::tiles::hold_downloads(true);
        let size = SIZES[1];
        let ctx = crate::icons::test_context();
        let mut d = dialog();
        run_at(&ctx, &mut d, size, vec![]);
        let (plus, minus) = (rect(&ctx, "map-pick-zoom-in"), rect(&ctx, "map-pick-zoom-out"));
        assert_eq!(run_at(&ctx, &mut d, size, tap(plus.center())), None);
        assert_eq!((d.view.zoom(), d.view.moved()), (READING_ZOOM + 1., false));
        run_at(&ctx, &mut d, size, tap(minus.center()));
        run_at(&ctx, &mut d, size, tap(minus.center()));
        assert_eq!((d.view.zoom(), d.view.moved()), (READING_ZOOM - 1., false));
        crate::tiles::hold_downloads(false);
    }

    #[test]
    fn a_focused_map_takes_the_arrows_and_plus_minus_and_tab_leaves_it() {
        crate::tiles::hold_downloads(true);
        let size = SIZES[1];
        let ctx = crate::icons::test_context();
        let mut d = dialog();
        run_at(&ctx, &mut d, size, vec![]);
        run_at(&ctx, &mut d, size, key(egui::Key::ArrowRight));
        assert!(!d.view.moved(), "without focus the arrows are not the map's");
        let map = rect(&ctx, "map-pick-map");
        run_at(&ctx, &mut d, size, tap(map.center()));
        for (k, east, north) in [(egui::Key::ArrowRight, 1., 0.), (egui::Key::ArrowLeft, -1., 0.), (egui::Key::ArrowUp, 0., 1.), (egui::Key::ArrowDown, 0., -1.)] {
            for n in 0..3 {
                let before = d.view.point();
                run_at(&ctx, &mut d, size, key(k));
                let after = d.view.point();
                assert!((after.1 - before.1) * east > 0. || east == 0., "{k:?} #{n}: lon {} -> {}", before.1, after.1);
                assert!((after.0 - before.0) * north > 0. || north == 0., "{k:?} #{n}: lat {} -> {}", before.0, after.0);
            }
        }
        let z = d.view.zoom();
        run_at(&ctx, &mut d, size, key(egui::Key::Plus));
        assert_eq!(d.view.zoom(), z + 1.);
        run_at(&ctx, &mut d, size, key(egui::Key::Minus));
        assert_eq!(d.view.zoom(), z);
        run_at(&ctx, &mut d, size, key(egui::Key::Tab));
        let at = d.view.point();
        run_at(&ctx, &mut d, size, key(egui::Key::ArrowRight));
        assert_eq!(d.view.point(), at, "Tab took the focus out of the map");
        crate::tiles::hold_downloads(false);
    }

    /// The desktop dialog through `show`, with real sessions in a temporary folder. `STATE` is one for the process.
    struct Rig {
        ctx: egui::Context,
        dir: std::path::PathBuf,
        _state: std::sync::MutexGuard<'static, ()>,
    }

    impl Rig {
        fn new(name: &str) -> Rig {
            let _state = lock(&super::super::tests::ONE);
            *lock(&STATE) = State::Idle;
            crate::tiles::hold_downloads(true);
            let dir = std::env::temp_dir().join(format!("gnobbi-locmap-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Rig { ctx: crate::icons::test_context(), dir, _state }
        }

        fn session(&self, account: &str) -> Session {
            let d = &self.dir;
            let dirs = matrix_desktop::AppDirs { config: d.join("c"), data: d.join("d"), cache: d.join("k") };
            let mut s = Session::start(&dirs, d.join(account), None).expect("session");
            s.draft_scope = Some(matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:t.invalid") });
            s
        }

        fn run(&self, s: &mut Session, events: Vec<Vec<egui::Event>>) {
            for events in std::iter::repeat_n(Vec::new(), 3).chain(events) {
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SIZES[1])), events, ..Default::default() };
                let mut out = self.ctx.run_ui(input, |ui| drop(show(ui.ctx(), s, &matrix_desktop::DARK)));
                out.textures_delta.clear();
            }
        }

        /// Moves the map, zooms in twice with the wheel-free double tap and sends: the point and zoom that went out.
        fn pick_and_send(&self, s: &mut Session) -> ((f64, f64), f64) {
            open(None, false);
            self.run(s, vec![]);
            let map = rect(&self.ctx, "map-pick-map");
            self.run(s, drag(map.center(), vec2(80., 50.)));
            DIALOG.with(|d| d.borrow_mut().as_mut().unwrap().view.set_zoom(11.));
            let sent = here();
            self.run(s, tap(rect(&self.ctx, "map-pick-send").center()));
            assert!(!active(), "the dialog closed on Send");
            sent
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            DIALOG.with(|d| *d.borrow_mut() = None);
            crate::tiles::hold_downloads(false);
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Point and zoom of the open dialog.
    fn here() -> ((f64, f64), f64) {
        DIALOG.with(|d| d.borrow().as_ref().map(|d| (d.view.point(), d.view.zoom())).unwrap())
    }

    fn assert_at(want: ((f64, f64), f64)) {
        let got = here();
        assert!((got.0.0 - want.0.0).abs() < 1e-6 && (got.0.1 - want.0.1).abs() < 1e-6 && got.1 == want.1, "{got:?}, expected {want:?}");
    }

    #[test]
    fn the_dialog_reopens_on_the_last_sent_point_and_zoom_of_that_account_only() {
        let rig = Rig::new("reopen");
        let (mut a, mut b) = (rig.session("a"), rig.session("b"));
        let sent = rig.pick_and_send(&mut a);
        open(None, false);
        rig.run(&mut a, vec![]);
        assert_at(sent);
        // What is on screen can be sent again as it is.
        rig.run(&mut a, tap(rect(&rig.ctx, "map-pick-send").center()));
        assert!(!active());
        open(None, false);
        rig.run(&mut b, vec![]);
        assert_at(((NEUTRAL.lat, NEUTRAL.lon), MIN_ZOOM));
    }

    #[test]
    fn a_queued_send_is_saved_and_the_saved_place_opens_the_dialog_after_a_restart() {
        use matrix_engine::operations::{OperationCommand, OperationResult};
        let rig = Rig::new("saved");
        let mut s = rig.session("a");
        let sent = rig.pick_and_send(&mut s);
        let kept: Vec<_> = s.take_queued().into_iter().filter_map(|c| match c {
            OperationCommand::RememberPlace { fix, zoom } => Some(((fix.lat, fix.lon), zoom)),
            _ => None,
        }).collect();
        assert_eq!(kept, [sent]);

        let mut restarted = rig.session("again");
        restarted.answer(OperationResult::LastPlace(FAKE, 9.));
        open(None, false);
        rig.run(&mut restarted, vec![]);
        assert_at(((FAKE.lat, FAKE.lon), 9.));
        // A place sent in this run is newer than the saved one.
        s.answer(OperationResult::LastPlace(FAKE, 9.));
        open(None, false);
        rig.run(&mut s, vec![]);
        assert_at(sent);
    }

    #[test]
    fn a_system_reading_wins_over_the_remembered_place() {
        let rig = Rig::new("reading");
        let mut s = rig.session("a");
        rig.pick_and_send(&mut s);
        open(None, false);
        *lock(&STATE) = State::Done(Outcome::Fix(FAKE));
        rig.run(&mut s, vec![]);
        assert_at(((FAKE.lat, FAKE.lon), READING_ZOOM));
    }

    #[test]
    fn a_point_that_was_not_queued_is_not_remembered() {
        let rig = Rig::new("unqueued");
        let mut s = rig.session("a");
        s.draft_scope = None;
        rig.pick_and_send(&mut s);
        open(None, false);
        rig.run(&mut s, vec![]);
        assert_at(((NEUTRAL.lat, NEUTRAL.lon), MIN_ZOOM));
    }

    #[test]
    fn ground_distances() {
        let (a, b) = (Fix { lat: 0., lon: 0., accuracy: None }, Fix { lat: 0., lon: 1., accuracy: None });
        assert!((metres_between(&a, &b) - 111_195.).abs() < 50.);
        assert_eq!(metres_between(&a, &a), 0.);
        // 156543 m per point at zoom 0 on the equator, halved per level, shrunk by cos(lat).
        assert!((metres_per_point(0., 1.) - 78_271.5).abs() < 1.);
        assert!((metres_per_point(60., 0.) - 78_271.5).abs() < 1.);
    }
}
