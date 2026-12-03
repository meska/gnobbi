//! A received `m.location` in the bubble: a still OpenStreetMap preview centred on the point (marker on it), the
//! coordinates and the place's name. The tiles come from `tiles` (OSM usage policy: only the few tiles under a bubble that is
//! on screen, never a prefetch, a disk cache that obeys the server's cache headers).
use eframe::egui;
use matrix_desktop::{DesignTokens, SafeWebUrl, i18n};
use matrix_domain::Fix;
use std::collections::HashSet;
use std::sync::Mutex;

/// The «Load maps automatically» preference, mirrored here (`Preferences::auto_maps`, set every frame by the app). Privacy
/// default off: the tiles are requested only after a tap on the bubble, because the request tells openstreetmap.org the area
/// (and the IP address); in an encrypted room the coordinates were end-to-end encrypted until now. On = every bubble on screen
/// loads its map by itself.
static AUTO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_auto(on: bool) {
    AUTO.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether a bubble's map is loaded: the preference, the debug hook, or a tap on this bubble.
fn map_shown(auto: bool, hook: bool, tapped: bool) -> bool {
    auto || hook || tapped
}

/// Same radius as the pictures in a bubble.
const RADIUS: u8 = 8;

const ZOOM: u8 = 15;

/// Bubbles whose map the user asked for (ids of the events), for this run.
static SHOWN: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// World pixel (256 px tiles at `ZOOM`) of a point: Web Mercator, the latitude clamped to the map's ±85.0511°.
pub(crate) fn world_px(fix: &Fix) -> (f64, f64) {
    let size = 256. * f64::from(1u32 << ZOOM);
    let lat = fix.lat.clamp(-85.0511, 85.0511).to_radians();
    let x = (fix.lon + 180.) / 360. * size;
    let y = (1. - (lat.tan() + 1. / lat.cos()).ln() / std::f64::consts::PI) / 2. * size;
    (x, y)
}

fn marker(painter: &egui::Painter, at: egui::Pos2, t: &DesignTokens) {
    painter.circle_filled(at, 9., crate::list::rgb(t.accent));
    painter.circle_stroke(at, 9., egui::Stroke::new(2., crate::list::rgb(t.on_accent)));
}

/// The corners of `part` (a piece of the map) that are corners of the whole `map`: the only ones that get the radius.
fn corners(part: egui::Rect, map: egui::Rect) -> egui::CornerRadius {
    let r = |same: bool| if same { RADIUS } else { 0 };
    egui::CornerRadius {
        nw: r(part.left_top() == map.left_top()),
        ne: r(part.right_top() == map.right_top()),
        sw: r(part.left_bottom() == map.left_bottom()),
        se: r(part.right_bottom() == map.right_bottom()),
    }
}

/// Paints the tiles around `fix` into `rect`, the marker on its centre. Each tile is cut to the map (true clip, new UVs), so the
/// map's corners are round.
pub(crate) fn map(ui: &egui::Ui, rect: egui::Rect, fix: &Fix, t: &DesignTokens) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, RADIUS, crate::list::rgb(t.selected));
    let (cx, cy) = world_px(fix);
    let n = 1i64 << ZOOM;
    let (half_w, half_h) = (f64::from(rect.width()) / 2., f64::from(rect.height()) / 2.);
    for ty in ((cy - half_h) / 256.).floor() as i64..=((cy + half_h) / 256.).floor() as i64 {
        for tx in ((cx - half_w) / 256.).floor() as i64..=((cx + half_w) / 256.).floor() as i64 {
            if !(0..n).contains(&ty) {
                continue;
            }
            // The map repeats east and west.
            let key = (tx.rem_euclid(n) as u32, ty as u32);
            let min = rect.center() + egui::vec2(((tx * 256) as f64 - cx) as f32, ((ty * 256) as f64 - cy) as f32);
            let tile = egui::Rect::from_min_size(min, egui::Vec2::splat(256.));
            let part = tile.intersect(rect);
            if let Some(tex) = crate::tiles::get(ui.ctx(), (ZOOM, key.0, key.1)) && part.is_positive() {
                let uv = egui::Rect::from_min_max(egui::pos2((part.min.x - min.x) / 256., (part.min.y - min.y) / 256.), egui::pos2((part.max.x - min.x) / 256., (part.max.y - min.y) / 256.));
                painter.add(egui::epaint::RectShape::filled(part, corners(part, rect), egui::Color32::WHITE).with_texture(tex.id(), uv));
            }
        }
    }
    marker(&painter, rect.center(), t);
}

/// «±12 m» after the pair, when the sender gave an accuracy.
fn coordinates(fix: &Fix) -> String {
    match fix.accuracy {
        Some(u) => format!("{} · {}", fix.body(), i18n::t("±{n} m").replace("{n}", &u.ceil().to_string())),
        None => fix.body(),
    }
}

/// The system maps app (iOS: Apple Maps through its https link; Android: a `geo:` intent). Phones only. False when nothing
/// took the point (no maps app): the caller then opens the page on openstreetmap.org.
#[cfg(target_os = "ios")]
pub fn open_in_maps(fix: &Fix) -> bool {
    SafeWebUrl::parse(&format!("https://maps.apple.com/?ll={:.6},{:.6}", fix.lat, fix.lon)).is_some_and(|url| {
        drop(matrix_desktop::open_url(&url));
        true
    })
}

#[cfg(target_os = "android")]
pub fn open_in_maps(fix: &Fix) -> bool {
    crate::mobile::open_geo(fix)
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn open_in_maps(_: &Fix) -> bool {
    false
}

/// The bubble's content. `id` is the event (a map is shown per message), `inner` the room the bubble allows.
/// A tap on the preview shows the map first and, once shown, opens the point on openstreetmap.org; the coordinates always do.
pub fn show(ui: &mut egui::Ui, id: &str, fix: &Fix, name: &str, inner: f32, open: &mut Option<SafeWebUrl>, t: &DesignTokens) {
    if !name.is_empty() {
        ui.label(egui::RichText::new(name).strong());
    }
    let shown = preview(ui, id, fix, inner, open, t);
    let link = SafeWebUrl::parse(&fix.osm_url());
    if ui.link(egui::RichText::new(coordinates(fix)).color(crate::list::rgb(t.accent))).clicked() {
        open.clone_from(&link);
    }
    if shown && let Some(url) = crate::tiles::credit(ui, 11.) {
        *open = Some(url);
    }
    if cfg!(any(target_os = "ios", target_os = "android")) && ui.button(i18n::t("Open in Maps")).clicked() && !open_in_maps(fix) {
        open.clone_from(&link);
    }
}

/// The preview alone (the live bubble draws it too): the placeholder until the tap, then the map. True while the map is on
/// show: the caller then owes the credit (`tiles::credit`).
pub fn preview(ui: &mut egui::Ui, id: &str, fix: &Fix, inner: f32, open: &mut Option<SafeWebUrl>, t: &DesignTokens) -> bool {
    let side = inner.clamp(120., 300.);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(side, side * 0.6), egui::Sense::click());
    let label = format!("{}, {}", i18n::t("Location"), fix.body());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    // Test hook (debug builds): GNOBBI_EGUI_MAP=1 shows every map without the tap.
    let hook = cfg!(debug_assertions) && matrix_desktop::hooks::var_os("GNOBBI_EGUI_MAP").is_some();
    let shown = map_shown(AUTO.load(std::sync::atomic::Ordering::Relaxed), hook, lock(&SHOWN).get_or_insert_with(HashSet::new).contains(id));
    let link = SafeWebUrl::parse(&fix.osm_url());
    if shown {
        map(ui, rect, fix, t);
        if resp.clicked() {
            open.clone_from(&link);
        }
    } else {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, RADIUS, crate::list::rgb(t.selected));
        marker(&painter, rect.center() - egui::vec2(0., 10.), t);
        painter.text(rect.center() + egui::vec2(0., 22.), egui::Align2::CENTER_CENTER, i18n::t("Show map"), egui::FontId::proportional(13.), crate::list::rgb(t.secondary));
        if resp.clicked() {
            lock(&SHOWN).get_or_insert_with(HashSet::new).insert(id.to_owned());
        }
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_equator_and_the_meridian_are_the_centre_of_the_world() {
        let (x, y) = world_px(&Fix::new(0., 0., None).unwrap());
        let half = 256. * f64::from(1u32 << ZOOM) / 2.;
        assert!((x - half).abs() < 1e-6 && (y - half).abs() < 1e-6);
    }

    #[test]
    fn the_poles_stay_inside_the_map() {
        let size = 256. * f64::from(1u32 << ZOOM);
        for lat in [90., -90.] {
            let (_, y) = world_px(&Fix::new(lat, 180., None).unwrap());
            assert!((0. ..=size).contains(&y), "{y}");
        }
    }

    #[test]
    fn milan_is_in_the_tile_osm_has_for_it() {
        let (x, y) = world_px(&Fix::new(45.4642, 9.19, None).unwrap());
        assert_eq!(((x / 256.) as u32, (y / 256.) as u32), (17_220, 11_727));
    }

    #[test]
    fn the_map_loads_by_the_preference_the_hook_or_a_tap() {
        assert!(!map_shown(false, false, false));
        assert!(map_shown(true, false, false));
        assert!(map_shown(false, true, false));
        assert!(map_shown(false, false, true));
    }

    #[test]
    fn only_the_corners_of_the_map_are_round() {
        let map = egui::Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(100., 60.));
        let r = |x: f32, y: f32, w: f32, h: f32| corners(egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, h)).intersect(map), map);
        let c = r(-50., -50., 256., 256.); // covers the whole map
        assert_eq!((c.nw, c.ne, c.sw, c.se), (8, 8, 8, 8));
        let c = r(50., -50., 256., 256.); // the right part: its left edge is inside
        assert_eq!((c.nw, c.ne, c.sw, c.se), (0, 8, 0, 8));
        let c = r(30., 30., 20., 20.); // inside: none
        assert_eq!((c.nw, c.ne, c.sw, c.se), (0, 0, 0, 0));
    }

    #[test]
    fn a_tap_shows_the_map_first_and_then_opens_the_point() {
        use egui::{Event, Modifiers, PointerButton};
        // No download in a test: every slot is taken.
        crate::tiles::hold_downloads(true);
        let ctx = crate::icons::test_context();
        let fix = Fix::new(45.4642, 9.19, Some(12.)).unwrap();
        let mut open = None;
        let mut frame = |events: Vec<Event>, open: &mut Option<SafeWebUrl>| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 400.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| show(ui, "$tap-test", &fix, "Duomo", 300., open, &matrix_desktop::LIGHT));
            out.textures_delta.clear();
        };
        let at = egui::pos2(100., 70.);
        let mut tap = |open: &mut Option<SafeWebUrl>| {
            frame(vec![Event::PointerMoved(at)], open);
            frame(vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }], open);
            frame(vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }], open);
        };
        frame(vec![], &mut open);
        assert!(!lock(&SHOWN).get_or_insert_with(HashSet::new).contains("$tap-test"));
        tap(&mut open);
        assert!(lock(&SHOWN).get_or_insert_with(HashSet::new).contains("$tap-test"), "the first tap shows the map");
        assert!(open.is_none(), "and opens nothing");
        tap(&mut open);
        assert_eq!(open.map(|u| u.as_str().to_owned()), Some("https://www.openstreetmap.org/?mlat=45.464200&mlon=9.190000#map=16/45.464200/9.190000".to_owned()));
        crate::tiles::hold_downloads(false);
    }
}
