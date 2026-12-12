//! The full-screen interactive map, without the UI: Web Mercator, pan, zoom anchored on a focus point, the tiles a viewport
//! needs, and the «moved» state. The centre of the map IS the point that gets sent. The tile grid and the in-memory store are
//! `tiles` (this module only names keys; it never asks for a tile unless the caller says the user agreed to the requests).
use crate::tiles::{Key, MAX_ZOOM};

const TILE: f64 = 256.;
/// Lowest zoom (the whole world is a few tiles) and highest (the last level the tile server has).
pub const MIN_ZOOM: f64 = 2.;
pub const MAX_ZOOM_F: f64 = MAX_ZOOM as f64;
/// Web Mercator ends here: beyond it the projection runs away.
const MAX_LAT: f64 = 85.051_128_779_806_59;
/// The centre counts as «away from the GPS point» past half a pixel at the deepest zoom, in world units: it must not depend
/// on the current zoom, or zooming out would shrink a chosen offset under the threshold and turn it back into the GPS.
const MOVED_WORLD: f64 = 0.5 / (TILE * (1u64 << MAX_ZOOM) as f64);

/// Position on the one-unit world square (x west to east, y north to south) of a point; the latitude is clamped.
fn to_world(lat: f64, lon: f64) -> (f64, f64) {
    let lat = lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
    ((lon + 180.) / 360., (1. - (lat.tan() + 1. / lat.cos()).ln() / std::f64::consts::PI) / 2.)
}

/// Latitude and longitude (in -180..180) of a world position; x wraps, y is clamped to the map.
fn from_world(x: f64, y: f64) -> (f64, f64) {
    let y = y.clamp(0., 1.);
    let lat = (std::f64::consts::PI * (1. - 2. * y)).sinh().atan().to_degrees();
    (lat, x.rem_euclid(1.) * 360. - 180.)
}

/// Shortest signed distance on the east-west circle of the world.
fn wrap_delta(d: f64) -> f64 {
    (d + 0.5).rem_euclid(1.) - 0.5
}

/// A tile to draw: its key, and where its top-left corner and side fall in the viewport (pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub key: Key,
    pub x: f64,
    pub y: f64,
    pub size: f64,
}

#[derive(Debug, Clone)]
pub struct MapView {
    /// World position of the centre of the viewport.
    cx: f64,
    cy: f64,
    /// Fractional while a pinch is on; the tiles come from its floor.
    zoom: f64,
    /// Viewport in pixels.
    w: f64,
    h: f64,
    /// The phone's own position (latitude, longitude).
    gps: (f64, f64),
    moved: bool,
}

impl MapView {
    pub fn new(lat: f64, lon: f64, zoom: f64, w: f64, h: f64) -> Self {
        let (cx, cy) = to_world(lat, lon);
        Self { cx, cy, zoom: zoom.clamp(MIN_ZOOM, MAX_ZOOM_F), w, h, gps: (lat, lon), moved: false }
    }

    /// World side in pixels at the current zoom.
    fn world_px(&self) -> f64 {
        TILE * self.zoom.exp2()
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    pub fn moved(&self) -> bool {
        self.moved
    }

    pub fn resize(&mut self, w: f64, h: f64) {
        (self.w, self.h) = (w, h);
    }

    /// The point to send: latitude and longitude of the centre.
    pub fn point(&self) -> (f64, f64) {
        from_world(self.cx, self.cy)
    }

    /// Latitude and longitude under a viewport pixel.
    pub fn to_coord(&self, px: f64, py: f64) -> (f64, f64) {
        let s = self.world_px();
        from_world(self.cx + (px - self.w / 2.) / s, self.cy + (py - self.h / 2.) / s)
    }

    /// Viewport pixel of a point: the copy of the world nearest to the centre, so a point across ±180 is a short way off.
    pub fn to_pixel(&self, lat: f64, lon: f64) -> (f64, f64) {
        let (x, y) = to_world(lat, lon);
        let s = self.world_px();
        (self.w / 2. + wrap_delta(x - self.cx) * s, self.h / 2. + (y - self.cy) * s)
    }

    fn update_moved(&mut self) {
        let (gx, gy) = to_world(self.gps.0, self.gps.1);
        self.moved = wrap_delta(self.cx - gx).hypot(self.cy - gy) > MOVED_WORLD;
    }

    /// Drag by `dx`, `dy` pixels (the map follows the finger).
    pub fn pan(&mut self, dx: f64, dy: f64) {
        let s = self.world_px();
        self.cx = (self.cx - dx / s).rem_euclid(1.);
        self.cy = (self.cy - dy / s).clamp(0., 1.);
        self.update_moved();
    }

    /// Zoom by `dz` levels keeping the point under the pixel `(fx, fy)` where it is.
    pub fn zoom_at(&mut self, fx: f64, fy: f64, dz: f64) {
        let old = self.world_px();
        // Under the focus before the change.
        let (px, py) = (self.cx + (fx - self.w / 2.) / old, self.cy + (fy - self.h / 2.) / old);
        self.zoom = (self.zoom + dz).clamp(MIN_ZOOM, MAX_ZOOM_F);
        let s = self.world_px();
        self.cx = (px - (fx - self.w / 2.) / s).rem_euclid(1.);
        self.cy = (py - (fy - self.h / 2.) / s).clamp(0., 1.);
        self.update_moved();
    }

    /// Zoom to the level `z` around the centre of the viewport.
    pub fn set_zoom(&mut self, z: f64) {
        self.zoom_at(self.w / 2., self.h / 2., z - self.zoom);
    }

    /// Two-finger pinch: `scale` is the ratio of the finger distance now to before.
    pub fn pinch(&mut self, fx: f64, fy: f64, scale: f64) {
        if scale.is_finite() && scale > 0. {
            self.zoom_at(fx, fy, scale.log2());
        }
    }

    /// Double tap: one level in.
    pub fn double_tap(&mut self, fx: f64, fy: f64) {
        self.zoom_at(fx, fy, 1.);
    }

    /// Mouse wheel: `dy` pixels scrolled, positive = up = zoom in.
    pub fn wheel(&mut self, fx: f64, fy: f64, dy: f64) {
        self.zoom_at(fx, fy, dy / 240.);
    }

    /// A new GPS fix. While the user has not moved the map it follows the phone; after a pan it stays where it is.
    pub fn set_gps(&mut self, lat: f64, lon: f64) {
        let follow = !self.moved;
        self.gps = (lat, lon);
        if follow {
            (self.cx, self.cy) = to_world(lat, lon);
        }
        self.update_moved();
    }

    /// Back to the current position: centre on it, `moved` off.
    pub fn recenter(&mut self) {
        (self.cx, self.cy) = to_world(self.gps.0, self.gps.1);
        self.moved = false;
    }

    /// The tiles that cover the viewport at `floor(zoom)`, with their place on screen. Columns wrap across ±180 (the same key
    /// can show up twice when the viewport is wider than the world); rows outside the map are left out.
    pub fn visible_tiles(&self) -> Vec<Placed> {
        let z = (self.zoom.floor() as u8).min(MAX_ZOOM);
        let n = 1i64 << z;
        let size = self.world_px() / n as f64;
        let (left, top) = (self.cx * n as f64 - self.w / 2. / size, self.cy * n as f64 - self.h / 2. / size);
        let (x0, x1) = (left.floor() as i64, ((left + self.w / size).ceil() as i64) - 1);
        let (y0, y1) = (top.floor().max(0.) as i64, (((top + self.h / size).ceil() as i64) - 1).min(n - 1));
        let mut out = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                out.push(Placed { key: (z, x.rem_euclid(n) as u32, y as u32), x: (x as f64 - left) * size, y: (y as f64 - top) * size, size });
            }
        }
        out
    }

    /// The keys to ask `tiles::get` for: none until the user agreed («Load maps automatically» on, or a tap on the map).
    pub fn wanted(&self, consent: bool) -> Vec<Key> {
        if !consent {
            return Vec::new();
        }
        let mut keys: Vec<Key> = self.visible_tiles().into_iter().map(|t| t.key).collect();
        keys.sort_unstable();
        keys.dedup();
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made-up coordinates.
    const LAT: f64 = 12.5;
    const LON: f64 = 34.25;

    fn view(zoom: f64) -> MapView {
        MapView::new(LAT, LON, zoom, 400., 600.)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-7
    }

    #[test]
    fn pixel_and_coordinate_round_trip_at_every_zoom() {
        for z in [2., 5.5, 10., 15., 19.] {
            let v = view(z);
            for (px, py) in [(0., 0.), (200., 300.), (399., 599.), (13., 421.)] {
                let (lat, lon) = v.to_coord(px, py);
                let (x, y) = v.to_pixel(lat, lon);
                assert!((x - px).abs() < 1e-3 && (y - py).abs() < 1e-3, "z{z}: {px},{py} -> {x},{y}");
            }
        }
    }

    #[test]
    fn the_centre_is_the_point_to_send() {
        let v = view(15.);
        let (lat, lon) = v.point();
        assert!(close(lat, LAT) && close(lon, LON));
        assert!(!v.moved());
    }

    #[test]
    fn a_pan_moves_the_centre_and_sets_moved_and_recenter_undoes_it() {
        let mut v = view(15.);
        v.pan(-100., 50.);
        assert!(v.moved());
        let (lat, lon) = v.point();
        assert!(lon > LON && lat > LAT, "dragging left/down shows the east and the north: {lat} {lon}");
        // The old GPS point is now where the drag put it.
        let (x, y) = v.to_pixel(LAT, LON);
        assert!((x - 100.).abs() < 1e-3 && (y - 350.).abs() < 1e-3, "{x} {y}");
        v.recenter();
        assert!(!v.moved());
        let (lat, lon) = v.point();
        assert!(close(lat, LAT) && close(lon, LON));
    }

    #[test]
    fn a_pan_that_comes_back_is_not_moved() {
        let mut v = view(12.);
        v.pan(30., -20.);
        v.pan(-30., 20.);
        assert!(!v.moved());
    }

    #[test]
    fn zoom_keeps_the_point_under_the_focus() {
        let mut v = view(10.);
        let focus = (90., 140.);
        let before = v.to_coord(focus.0, focus.1);
        v.zoom_at(focus.0, focus.1, 2.5);
        let after = v.to_coord(focus.0, focus.1);
        assert!(close(before.0, after.0) && close(before.1, after.1), "{before:?} {after:?}");
        assert!(v.moved(), "zooming on a point away from the centre moves the centre");
        assert_eq!(v.zoom(), 12.5);
    }

    #[test]
    fn zoom_on_the_centre_keeps_it_not_moved() {
        let mut v = view(10.);
        v.double_tap(200., 300.);
        assert_eq!(v.zoom(), 11.);
        assert!(!v.moved());
    }

    #[test]
    fn pinch_wheel_and_double_tap_move_the_zoom_the_expected_way() {
        let mut v = view(10.);
        v.pinch(200., 300., 2.);
        assert!(close(v.zoom(), 11.));
        v.pinch(200., 300., 0.5);
        assert!(close(v.zoom(), 10.));
        v.pinch(200., 300., 0.);
        v.pinch(200., 300., f64::NAN);
        assert!(close(v.zoom(), 10.), "a broken scale is ignored");
        v.wheel(200., 300., 240.);
        assert!(close(v.zoom(), 11.));
        v.wheel(200., 300., -480.);
        assert!(close(v.zoom(), 9.));
    }

    #[test]
    fn moved_point_stays_selected_when_zooming_out() {
        let mut v = view(15.);
        v.pan(60., 0.);
        assert!(v.moved());
        let selected = v.point();
        v.set_zoom(MIN_ZOOM);
        assert_eq!(v.point(), selected);
        assert!(v.moved(), "zooming out must not turn a selected point into GPS");
    }

    #[test]
    fn zoom_stays_between_the_limits() {
        let mut v = view(18.5);
        v.double_tap(10., 10.);
        v.double_tap(10., 10.);
        assert_eq!(v.zoom(), MAX_ZOOM_F);
        v.zoom_at(10., 10., -100.);
        assert_eq!(v.zoom(), MIN_ZOOM);
    }

    #[test]
    fn latitude_stops_at_the_mercator_range() {
        let v = MapView::new(89.9, 0., 4., 400., 600.);
        assert!(v.point().0 <= MAX_LAT + 1e-9);
        let mut v = view(4.);
        v.pan(0., 1e9);
        assert!(close(v.point().0, MAX_LAT));
        v.pan(0., -1e9);
        assert!(close(v.point().0, -MAX_LAT));
    }

    #[test]
    fn the_longitude_wraps_across_180_both_ways() {
        let mut v = MapView::new(0., 179.9, 6., 400., 600.);
        v.pan(-400., 0.);
        let lon = v.point().1;
        assert!((-180. ..-170.).contains(&lon), "{lon}");
        let mut v = MapView::new(0., -179.9, 6., 400., 600.);
        v.pan(400., 0.);
        let lon = v.point().1;
        assert!(lon > 170. && lon < 180., "{lon}");
        // Across the seam a point is a short way off, not a world away.
        let v = MapView::new(0., 179.9, 6., 400., 600.);
        let (x, _) = v.to_pixel(0., -179.9);
        assert!((x - 200.).abs() < 100., "{x}");
    }

    #[test]
    fn the_tiles_cover_the_viewport_and_wrap_at_the_seam() {
        let v = MapView::new(0., 179.99, 3., 600., 400.);
        let tiles = v.visible_tiles();
        assert!(tiles.iter().all(|t| t.key.0 == 3 && t.key.1 < 8 && t.key.2 < 8));
        assert!(tiles.iter().any(|t| t.key.1 == 7) && tiles.iter().any(|t| t.key.1 == 0), "both sides of ±180");
        let (minx, maxx) = tiles.iter().fold((f64::MAX, f64::MIN), |(a, b), t| (a.min(t.x), b.max(t.x + t.size)));
        let (miny, maxy) = tiles.iter().fold((f64::MAX, f64::MIN), |(a, b), t| (a.min(t.y), b.max(t.y + t.size)));
        assert!(minx <= 0. && maxx >= 600. && miny <= 0. && maxy >= 400.);
    }

    #[test]
    fn the_tile_under_the_centre_is_the_one_of_the_point() {
        let v = view(15.);
        let (x, y) = to_world(LAT, LON);
        let n = (1u32 << 15) as f64;
        let want = (15, (x * n) as u32, (y * n) as u32);
        let t = v.visible_tiles().into_iter().find(|t| t.key == want).expect("tile of the point");
        assert!(t.x <= 200. && 200. <= t.x + t.size && t.y <= 300. && 300. <= t.y + t.size);
    }

    #[test]
    fn near_the_poles_no_row_falls_off_the_map() {
        let v = MapView::new(MAX_LAT, 0., 3., 600., 800.);
        assert!(v.visible_tiles().iter().all(|t| t.key.2 < 8));
    }

    #[test]
    fn a_fractional_zoom_uses_the_lower_level_scaled_up() {
        let v = view(10.5);
        let t = v.visible_tiles();
        assert!(t.iter().all(|t| t.key.0 == 10 && (t.size - 256. * 2f64.sqrt()).abs() < 1e-6));
    }

    #[test]
    fn no_tile_is_asked_without_consent() {
        let v = view(15.);
        assert!(v.wanted(false).is_empty());
        let keys = v.wanted(true);
        assert!(!keys.is_empty());
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "sorted, no repeats");
    }

    #[test]
    fn a_new_fix_is_followed_until_the_user_moves_the_map() {
        let mut v = view(15.);
        v.set_gps(LAT + 0.001, LON);
        assert!(close(v.point().0, LAT + 0.001) && !v.moved());
        v.pan(40., 0.);
        let kept = v.point();
        v.set_gps(LAT + 0.002, LON);
        assert_eq!(v.point(), kept);
        assert!(v.moved());
        v.recenter();
        assert!(close(v.point().0, LAT + 0.002) && !v.moved());
    }
}
