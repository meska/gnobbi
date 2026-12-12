//! A received `m.location` in the bubble: a still OpenStreetMap preview centred on the point (marker on it), the
//! coordinates and the place's name. The tiles come from `tiles` (OSM usage policy: only the few tiles under a bubble that is
//! on screen, never a prefetch).
use eframe::egui;
use crate::location::{MapPlatform, map_url};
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

pub fn auto() -> bool {
    AUTO.load(std::sync::atomic::Ordering::Relaxed)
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

pub(crate) fn marker(painter: &egui::Painter, at: egui::Pos2, t: &DesignTokens) {
    painter.circle_filled(at, 9., crate::list::rgb(t.accent));
    painter.circle_stroke(at, 9., egui::Stroke::new(2., crate::list::rgb(t.on_accent)));
}

/// The map's outline: `rect` with its four corners cut to arcs of `RADIUS` (convex, clockwise).
fn outline(rect: egui::Rect) -> Vec<egui::Pos2> {
    const STEPS: usize = 8;
    let r = f32::from(RADIUS);
    let mut out = Vec::new();
    // Each corner: its arc centre and the angle where the arc starts.
    for (centre, from) in [(rect.left_top() + egui::vec2(r, r), 180.), (rect.right_top() + egui::vec2(-r, r), 270.), (rect.right_bottom() + egui::vec2(-r, -r), 0.), (rect.left_bottom() + egui::vec2(r, -r), 90.)] {
        for i in 0..=STEPS {
            let a = (from + 90. * i as f32 / STEPS as f32).to_radians();
            out.push(centre + egui::vec2(a.cos(), a.sin()) * r);
        }
    }
    out
}

/// `poly` (convex) cut to `tile`: Sutherland-Hodgman against its four sides.
fn clip(mut poly: Vec<egui::Pos2>, tile: egui::Rect) -> Vec<egui::Pos2> {
    // (axis, limit, keep the side below the limit)
    for (axis, limit, below) in [(0, tile.min.x, false), (0, tile.max.x, true), (1, tile.min.y, false), (1, tile.max.y, true)] {
        let value = |p: egui::Pos2| if axis == 0 { p.x } else { p.y };
        let inside = |p: egui::Pos2| if below { value(p) <= limit } else { value(p) >= limit };
        let prev = std::mem::take(&mut poly);
        for (i, &p) in prev.iter().enumerate() {
            let q = prev[(i + 1) % prev.len()];
            if inside(p) {
                poly.push(p);
            }
            if inside(p) != inside(q) {
                poly.push(p + (q - p) * ((limit - value(p)) / (value(q) - value(p))));
            }
        }
        if poly.is_empty() {
            break;
        }
    }
    poly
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
            if !tile.intersects(rect) {
                continue;
            }
            if let Some(tex) = crate::tiles::get(ui.ctx(), (ZOOM, key.0, key.1)) {
                let poly = clip(outline(rect), tile);
                if poly.len() >= 3 {
                    let mut mesh = egui::Mesh::with_texture(tex.id());
                    for p in &poly {
                        mesh.vertices.push(egui::epaint::Vertex { pos: *p, uv: egui::pos2((p.x - min.x) / 256., (p.y - min.y) / 256.), color: egui::Color32::WHITE });
                    }
                    for i in 1..poly.len() as u32 - 1 {
                        mesh.add_triangle(0, i, i + 1);
                    }
                    painter.add(egui::Shape::mesh(mesh));
                }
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

/// Percent-encodes everything but the RFC 3986 unreserved bytes (UTF-8 bytes, so accents and `&`, `(`, `)` are safe).
fn pct(s: &str) -> String {
    s.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
        out
    })
}

/// The pin's label: the place's name, else the coordinates.
fn label(fix: &Fix, name: &str) -> String {
    pct(if name.trim().is_empty() { fix.body() } else { name.trim().to_owned() }.as_str())
}

/// Apple Maps: `ll` centres the map, `q` is what puts the pin on it.
fn apple_maps_url(fix: &Fix, name: &str) -> String {
    format!("https://maps.apple.com/?ll={:.6},{:.6}&q={}", fix.lat, fix.lon, label(fix, name))
}

/// Android `geo:` intent: `0,0` plus `q=lat,lon(label)` is the form every maps app draws a pin for.
fn geo_uri(fix: &Fix, name: &str) -> String {
    format!("geo:0,0?q={:.6},{:.6}({})", fix.lat, fix.lon, label(fix, name))
}

/// The link of the platform: Apple Maps on iOS/macOS, a `geo:` intent on Android, OpenStreetMap elsewhere.
const PLATFORM: MapPlatform = if cfg!(any(target_os = "ios", target_os = "macos")) {
    MapPlatform::Apple
} else if cfg!(target_os = "android") {
    MapPlatform::Android
} else {
    MapPlatform::Desktop
};

/// Hands a link to the system (iOS: its https link; Android: the `geo:` intent). Phones only. False when nothing took it.
#[cfg(target_os = "ios")]
fn open_system(url: &str) -> bool {
    SafeWebUrl::parse(url).is_some_and(|url| {
        drop(matrix_desktop::open_url(&url));
        true
    })
}

#[cfg(target_os = "android")]
fn open_system(url: &str) -> bool {
    crate::mobile::open_geo(url)
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn open_system(_: &str) -> bool {
    false
}

/// The «Open in Maps» button: the pin carries the place's name. False when no maps app took it.
fn open_in_maps(fix: &Fix, name: &str) -> bool {
    open_system(&if cfg!(target_os = "android") { geo_uri(fix, name) } else { apple_maps_url(fix, name) })
}

/// A tap on the point. On a phone the link goes straight to the maps app, with no dialog: it is ours, built from the point and
/// aimed at a system app, like the «Open in Maps» button. Everywhere else (and when no maps app answers) it is a web page, so
/// it goes to `open`, where the «Open link» dialog asks first, as for every link that leaves the app.
fn open_point(fix: &Fix, open: &mut Option<SafeWebUrl>) {
    let phone = cfg!(any(target_os = "ios", target_os = "android"));
    if phone && open_system(&map_url(PLATFORM, fix.lat, fix.lon)) {
        return;
    }
    let web = if phone { MapPlatform::Desktop } else { PLATFORM };
    *open = SafeWebUrl::parse(&map_url(web, fix.lat, fix.lon));
}

/// The bubble's content. `id` is the event (a map is shown per message), `inner` the room the bubble allows.
/// A tap on the preview shows the map first and, once shown, opens the point (`open_point`); the coordinates always do.
pub fn show(ui: &mut egui::Ui, id: &str, fix: &Fix, name: &str, inner: f32, open: &mut Option<SafeWebUrl>, t: &DesignTokens) {
    if !name.is_empty() {
        ui.label(egui::RichText::new(name).strong());
    }
    let shown = preview(ui, id, fix, inner, open, t);
    foot(ui, id, fix, inner, open, |ui, open| {
        if ui.link(egui::RichText::new(coordinates(fix)).color(crate::list::rgb(t.accent))).clicked() {
            open_point(fix, open);
        }
        if shown && let Some(url) = crate::tiles::credit(ui, 11.) {
            *open = Some(url);
        }
    });
    if cfg!(any(target_os = "ios", target_os = "android")) && ui.button(i18n::t("Open in Maps")).clicked() && !open_in_maps(fix, name) {
        *open = SafeWebUrl::parse(&map_url(MapPlatform::Desktop, fix.lat, fix.lon));
    }
}

/// The lines under the map (`rows`) and, at their far end, the globe: it opens the point on openstreetmap.org on every
/// platform, through `open`, so the «Open link» dialog asks first. As wide as the map, in the direction of the bubble; the
/// globe is a square of the button size (44 on touch) and the lines are centred on it when they are shorter.
pub fn foot(ui: &mut egui::Ui, id: &str, fix: &Fix, inner: f32, open: &mut Option<SafeWebUrl>, rows: impl FnOnce(&mut egui::Ui, &mut Option<SafeWebUrl>)) -> egui::Response {
    let rtl = ui.layout().prefer_right_to_left();
    // Per message: the uis of two bubbles have the same id.
    let id = egui::Id::unique(("place-globe", id));
    let (side, button) = (inner.clamp(120., 300.), crate::metrics::button());
    let block = ui.allocate_ui_with_layout(egui::vec2(side, button), crate::dir::col_of(rtl), |ui| {
        ui.set_min_size(egui::vec2(side, button));
        // The height of the lines comes from the frame before (egui lays a column from its top).
        let known = ui.data(|d| d.get_temp::<f32>(id));
        ui.add_space(known.map_or(0., |h| ((button - h) / 2.).max(0.)));
        let height = ui.allocate_ui_with_layout(egui::vec2(side - button - 4., 0.), crate::dir::col_of(rtl), |ui| rows(ui, open)).response.rect.height();
        if known.is_none_or(|h| (h - height).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(id, height));
            ui.request_repaint();
        }
    });
    let rect = block.response.rect;
    let centre = egui::pos2(if rtl { rect.left() + button / 2. } else { rect.right() - button / 2. }, rect.center().y);
    let globe = crate::icons::button_at(ui, egui::Rect::from_center_size(centre, egui::Vec2::splat(button)), id, crate::icons::Icon::Globe, false, crate::metrics::get().icon, i18n::t("Open in OpenStreetMap"), None, true, 1.);
    if globe.clicked() {
        *open = SafeWebUrl::parse(&map_url(MapPlatform::Desktop, fix.lat, fix.lon));
    }
    globe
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
    if shown {
        map(ui, rect, fix, t);
        if resp.clicked() {
            open_point(fix, open);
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
    fn apple_maps_pins_the_point_with_the_name_or_the_coordinates() {
        let fix = Fix::new(12.345678, -9.87, None).unwrap();
        assert_eq!(apple_maps_url(&fix, "Duomo"), "https://maps.apple.com/?ll=12.345678,-9.870000&q=Duomo");
        assert_eq!(apple_maps_url(&fix, ""), "https://maps.apple.com/?ll=12.345678,-9.870000&q=12.345678%2C%20-9.870000");
        assert_eq!(apple_maps_url(&fix, "  "), apple_maps_url(&fix, ""));
        assert_eq!(apple_maps_url(&fix, "Bar & Caffè (Nord)"), "https://maps.apple.com/?ll=12.345678,-9.870000&q=Bar%20%26%20Caff%C3%A8%20%28Nord%29");
        assert!(SafeWebUrl::parse(&apple_maps_url(&fix, "Bar & Caffè")).is_some());
    }

    #[test]
    fn android_geo_uri_has_the_pin_form() {
        let fix = Fix::new(12.345678, -9.87, None).unwrap();
        assert_eq!(geo_uri(&fix, "Bar & Caffè"), "geo:0,0?q=12.345678,-9.870000(Bar%20%26%20Caff%C3%A8)");
        assert_eq!(geo_uri(&fix, ""), "geo:0,0?q=12.345678,-9.870000(12.345678%2C%20-9.870000)");
    }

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

    /// A tile boundary `d` px from the map's left (or top) edge must not leave a tile vertex outside the radius-8 corner.
    #[test]
    fn a_tile_boundary_near_a_corner_keeps_the_corner_round() {
        crate::tiles::hold_downloads(true);
        let ctx = crate::icons::test_context();
        let rect = egui::Rect::from_min_size(egui::pos2(20., 20.), egui::vec2(300., 180.));
        let size = 256. * f64::from(1u32 << ZOOM);
        let (kx, ky) = (17_220.0f64, 11_727.0f64);
        for vertical in [false, true] {
            for d in [0.5f64, 1., 3., 6., 100.] {
                let (cx, cy) = if vertical { (kx * 256. + 128., ky * 256. + 90. - d) } else { (kx * 256. + 150. - d, ky * 256. + 128.) };
                let lon = cx / size * 360. - 180.;
                let lat = (std::f64::consts::PI * (1. - 2. * cy / size)).sinh().atan().to_degrees();
                let fix = Fix::new(lat, lon, None).unwrap();
                for tx in -3i64..=3 {
                    for ty in -3i64..=3 {
                        crate::tiles::put(&ctx, (ZOOM, (kx as i64 + tx) as u32, (ky as i64 + ty) as u32));
                    }
                }
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 400.))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| map(ui, rect, &fix, &matrix_desktop::LIGHT));
                out.textures_delta.clear();
                let ppp = out.pixels_per_point;
                let mut meshes = 0;
                for prim in ctx.tessellate(out.shapes, ppp) {
                    let egui::epaint::Primitive::Mesh(mesh) = prim.primitive else { continue };
                    if mesh.texture_id == egui::TextureId::default() {
                        continue;
                    }
                    meshes += 1;
                    for v in mesh.vertices.iter().filter(|v| v.color.a() == 255) {
                        for sx in [-1f32, 1.] {
                            for sy in [-1f32, 1.] {
                                let arc = rect.center() + egui::vec2(sx * (rect.width() / 2. - 8.), sy * (rect.height() / 2. - 8.));
                                let rel = v.pos - arc;
                                if rel.x * sx > 0. && rel.y * sy > 0. {
                                    assert!(rel.length() <= 8.01, "vertical={vertical} d={d}: vertex {:?} is {} px outside the corner", v.pos, rel.length() - 8.);
                                }
                            }
                        }
                    }
                }
                assert!(meshes > 0, "no tile was drawn");
            }
        }
        crate::tiles::hold_downloads(false);
    }

    /// The globe under the map, at the widths a 436 and a 291 pt window give the bubble and at the narrowest one, in both
    /// directions, on touch: under the map's far corner, never outside it, 44 pt, and a tap puts the point's OpenStreetMap page in `open`.
    #[test]
    fn the_globe_stays_under_the_map_and_opens_the_point_on_openstreetmap() {
        use egui::{Event, Modifiers, PointerButton};
        crate::mobile::FORCE_TOUCH.set(true);
        let fix = Fix::new(12.345678, -9.87, Some(12.)).unwrap();
        for (window, inner) in [(436., 300f32), (291., 213.), (291., 120.)] {
            for rtl in [false, true] {
                let ctx = crate::icons::test_context();
                crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
                let mut open = None;
                let mut frame = |events: Vec<Event>, open: &mut Option<SafeWebUrl>| {
                    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(window, 400.))), events, ..Default::default() };
                    let mut rects = None;
                    let mut out = ctx.run_ui(input, |ui| {
                        ui.with_layout(crate::dir::col_of(rtl), |ui| {
                            let side = inner.clamp(120., 300.);
                            let (map, _) = ui.allocate_exact_size(egui::vec2(side, side * 0.6), egui::Sense::hover());
                            let mut lines = egui::Rect::NOTHING;
                            let globe = foot(ui, "$globe-test", &fix, inner, open, |ui, _| {
                                let _ = ui.link(coordinates(&fix));
                                let _ = crate::tiles::credit(ui, 11.);
                                lines = ui.min_rect();
                            });
                            rects = Some((map, globe.rect, lines));
                        });
                    });
                    out.textures_delta.clear();
                    rects.unwrap()
                };
                frame(vec![], &mut open);
                let (map, globe, lines) = frame(vec![], &mut open);
                let what = format!("window {window} inner {inner} rtl {rtl}: map {map:?} globe {globe:?} lines {lines:?}");
                assert!(globe.width() >= 44. && globe.height() >= 44., "{what}");
                assert!(globe.left() >= map.left() - 0.5 && globe.right() <= map.right() + 0.5 && globe.top() >= map.bottom(), "{what}");
                assert!(if rtl { (globe.left() - map.left()).abs() < 0.5 } else { (globe.right() - map.right()).abs() < 0.5 }, "{what}");
                assert!(lines.left() >= map.left() - 0.5 && lines.right() <= map.right() + 0.5 && !lines.intersects(globe), "{what}");
                let at = globe.center();
                frame(vec![Event::PointerMoved(at)], &mut open);
                frame(vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }], &mut open);
                assert!(open.is_none(), "{what}");
                frame(vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }], &mut open);
                assert_eq!(open.map(|u| u.as_str().to_owned()).as_deref(), Some("https://www.openstreetmap.org/?mlat=12.345678&mlon=-9.870000#map=16/12.345678/-9.870000"), "{what}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_polygon_is_cut_to_the_tile() {
        let rect = egui::Rect::from_min_size(egui::pos2(0., 0.), egui::vec2(100., 60.));
        let tile = egui::Rect::from_min_size(egui::pos2(-50., -50.), egui::vec2(100., 100.));
        let part = clip(outline(rect), tile);
        assert!(part.iter().all(|p| tile.expand(0.001).contains(*p)));
        assert!(part.iter().any(|p| p.x > 49.9) && part.iter().any(|p| p.y > 49.9));
        assert!(clip(outline(rect), egui::Rect::from_min_size(egui::pos2(200., 0.), egui::vec2(10., 10.))).is_empty());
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
        assert_eq!(open.map(|u| u.as_str().to_owned()), Some(map_url(PLATFORM, 45.4642, 9.19)));
        crate::tiles::hold_downloads(false);
    }
}
