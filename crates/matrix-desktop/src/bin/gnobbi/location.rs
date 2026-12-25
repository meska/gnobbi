//! «Location» of the phone's attach sheet: ONE reading of the position (CoreLocation on iOS, the system `LocationManager`
//! on Android), then a confirmation window with the point and «Send»; a tap on its map opens the full-screen map (`map`) to
//! choose another point. Nothing is sent without the tap. Desktop opens the map dialog at once, starting from the system's position when it gives one. The URI, the body and the
//! validation are `matrix_domain::Fix`.
use crate::session::Session;
use eframe::egui;
use matrix_desktop::i18n;
use matrix_domain::Fix;
use std::sync::Mutex;

/// Whether the attach sheet offers «Location»: the whole path (permission, one reading, preview, send) is in place.
pub const ENABLED: bool = true;

/// What one reading ended with.
#[cfg_attr(all(not(target_os = "windows"), not(any(target_os = "ios", target_os = "android"))), allow(dead_code))] // the desktop reads only on Windows; the hooks build the rest
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Fix(Fix),
    /// The user refused, or the system has location off for the app.
    Denied,
    /// No fix: no provider, no signal, timeout.
    Unavailable,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Idle,
    Reading,
    Done(Outcome),
}

static STATE: Mutex<State> = Mutex::new(State::Idle);
/// A reading asked by a running live share, not by the dialog: its answer waits here for the share.
static LIVE_READING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LIVE_FIX: Mutex<Option<Fix>> = Mutex::new(None);
/// The context to wake when the system answers from its own thread.
static CTX: Mutex<Option<egui::Context>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The system answered. Dropped when the window was closed meanwhile, so a late answer never reopens it.
fn finish(outcome: Outcome) {
    if LIVE_READING.swap(false, std::sync::atomic::Ordering::AcqRel) {
        if let Outcome::Fix(fix) = outcome {
            *lock(&LIVE_FIX) = Some(fix);
        }
        return;
    }
    let mut state = lock(&STATE);
    if *state == State::Reading {
        *state = State::Done(outcome);
    }
    drop(state);
    if let Some(ctx) = lock(&CTX).as_ref() {
        ctx.request_repaint();
    }
}

/// Test hook (GNOBBI_EGUI_VIEW=location / location-denied): the window with a fixed answer, no reading. Runs every frame, so only while closed.
pub fn seed(ctx: &egui::Context, outcome: Outcome) {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if map::active() {
        return;
    }
    let mut state = lock(&STATE);
    if *state == State::Idle {
        *state = State::Done(outcome);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        map::open(None, false);
    }
    let _ = ctx;
}

/// The last place sent in a session: the point and the map zoom. Memory only, never written to disk.
pub type Place = (Fix, f64);

/// The point of the `location` hook.
pub fn sample() -> Outcome {
    Outcome::Fix(Fix { lat: 45.4642, lon: 9.19, accuracy: Some(12.) })
}

/// Starts the one reading (asks for the permission first, if the system has not been asked yet) and opens the window.
pub fn start(ctx: &egui::Context) {
    LIVE_READING.store(false, std::sync::atomic::Ordering::Release); // a late live answer is the dialog's answer
    *lock(&CTX) = Some(ctx.clone());
    *lock(&STATE) = State::Reading;
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    map::open(None, false);
    platform::request();
}

/// One more reading for a running live share (the dialog is closed, nothing opens); the answer is `take_live`. Never on desktop: it does not send.
pub fn poll(ctx: &egui::Context) {
    if *lock(&STATE) != State::Idle || LIVE_READING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    *lock(&CTX) = Some(ctx.clone());
    platform::request();
}

/// The newest reading `poll` brought, once.
pub fn take_live() -> Option<Fix> {
    lock(&LIVE_FIX).take()
}

mod map;

#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "ios")]
use ios as platform;

#[cfg(target_os = "android")]
mod platform {
    use super::{Outcome, finish};
    use jni::{jni_sig, jni_str, objects::JObject};

    /// `MainActivity.requestLocation`: permission at run time, then one `LocationManager` reading; the answer is `nativeOnLocation`.
    pub fn request() {
        let (Ok(vm_ctx), Some(app)) = (std::panic::catch_unwind(ndk_context::android_context), crate::ANDROID_APP.get()) else { return finish(Outcome::Unavailable) };
        // SAFETY: as in pick::ask_android.
        let vm = unsafe { jni::JavaVM::from_raw(vm_ctx.vm().cast()) };
        let res = vm.attach_current_thread(|env| -> Result<bool, jni::errors::Error> {
            // SAFETY: the activity is a global ref owned by android-activity; JObject has no Drop and is not kept.
            let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
            env.call_method(&activity, jni_str!("requestLocation"), jni_sig!("()Z"), &[])?.z()
        });
        if !matches!(res, Ok(true)) {
            log::warn!("gnobbi location: {res:?}");
            finish(Outcome::Unavailable);
        }
    }

    /// `Native.onLocation` (see `MainActivity`): status 0 = fix, 1 = permission refused, anything else = no fix; `accuracy` < 0 = unknown.
    pub fn outcome(status: i32, lat: f64, lon: f64, accuracy: f64) -> Outcome {
        match status {
            0 => matrix_domain::Fix::new(lat, lon, (accuracy >= 0.).then_some(accuracy)).map_or(Outcome::Unavailable, Outcome::Fix),
            1 => Outcome::Denied,
            _ => Outcome::Unavailable,
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnLocation<'l>(_env: jni::EnvUnowned<'l>, _: jni::objects::JClass<'l>, status: jni::sys::jint, lat: jni::sys::jdouble, lon: jni::sys::jdouble, accuracy: jni::sys::jdouble) {
        finish(outcome(status, lat, lon, accuracy));
    }
}

/// Windows: `Geolocator`, one reading on a worker thread (the call blocks).
#[cfg(target_os = "windows")]
mod platform {
    use super::{Outcome, finish};
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator};

    fn read() -> Outcome {
        let Ok(access) = Geolocator::RequestAccessAsync().and_then(|a| a.join()) else { return Outcome::Unavailable };
        if access != GeolocationAccessStatus::Allowed {
            return Outcome::Denied;
        }
        let fix = Geolocator::new().and_then(|g| g.GetGeopositionAsync()?.join()).and_then(|p| p.Coordinate()).and_then(|c| Ok((c.Point()?.Position()?, c.Accuracy()?)));
        fix.ok().and_then(|(p, u)| matrix_domain::Fix::new(p.Latitude, p.Longitude, Some(u))).map_or(Outcome::Unavailable, Outcome::Fix)
    }

    pub fn request() {
        std::thread::spawn(|| finish(read()));
    }
}

/// macOS and Linux desktop: no position source here, the map starts from a neutral view.
#[cfg(all(not(any(target_os = "ios", target_os = "android")), not(target_os = "windows")))]
mod platform {
    pub fn request() {
        super::finish(super::Outcome::Unavailable);
    }
}

/// The accuracy as the preview shows it: «±12 m».
fn accuracy_label(metres: f64) -> String {
    i18n::t("±{n} m").replace("{n}", &format!("{}", metres.ceil()))
}

/// A tap on the panel's map: the full-screen map opens on the same point.
static EXPAND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The point on the map, always loaded: the position is the user's own and was just asked for. Offline the neutral background stays.
fn point(ui: &mut egui::Ui, fix: &Fix, t: &matrix_desktop::DesignTokens) {
    let side = ui.available_width().min(crate::dir::fit(ui, 320.));
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(side, side * 0.6), egui::Sense::click());
    let label = format!("{}, {}", i18n::t("Location"), fix.body());
    let resp = crate::metrics::clickable(resp);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    if resp.clicked() {
        EXPAND.store(true, std::sync::atomic::Ordering::Release);
    }
    crate::place::map(ui, rect, fix, t);
    if let Some(url) = crate::tiles::credit(ui, 11.) {
        drop(matrix_desktop::open_url(&url));
    }
}

/// The duration the dialog last offered for a live share.
static SPAN: Mutex<crate::live_location::Span> = Mutex::new(crate::live_location::Span::Min15);

/// The window: spinner while reading, then the point with «Send», or the one line that says what went wrong.
pub fn show(ctx: &egui::Context, s: &mut Session, t: &matrix_desktop::DesignTokens) -> Option<matrix_desktop::SafeWebUrl> {
    if map::active() {
        return map::show(ctx, s, t);
    }
    let state = *lock(&STATE);
    if state == State::Idle {
        return None;
    }
    let press = window(ctx, state, s.live.offer(crate::live_location::now_ms()), t);
    match (press, state) {
        (Some(crate::live_location::Press::Send), State::Done(Outcome::Fix(fix))) => s.send_location(fix, false),
        (Some(crate::live_location::Press::Live(span)), State::Done(Outcome::Fix(fix))) => s.start_live(span, fix),
        _ => {}
    }
    if press.is_some() {
        *lock(&STATE) = State::Idle;
    }
    if EXPAND.swap(false, std::sync::atomic::Ordering::AcqRel)
        && let State::Done(Outcome::Fix(fix)) = state
    {
        map::open(Some(fix), true);
    }
    None
}

/// The window alone. `live` adds «Share live» with its duration to a point that can be sent. A click outside or Esc is «Cancel».
fn window(ctx: &egui::Context, state: State, live: bool, t: &matrix_desktop::DesignTokens) -> Option<crate::live_location::Press> {
    let mut press = None;
    let modal = egui::Modal::new(egui::Id::new("location-preview")).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.set_max_width(crate::dir::fit(ui, 320.));
        ui.heading(i18n::t("Location"));
        match state {
            State::Reading => {
                ui.spinner();
            }
            State::Done(Outcome::Fix(fix)) => {
                point(ui, &fix, t);
                ui.label(fix.body());
                if let Some(u) = fix.accuracy {
                    ui.label(accuracy_label(u));
                }
            }
            State::Done(Outcome::Denied) => {
                ui.colored_label(crate::list::rgb(t.error), i18n::t("Location access is off: allow it in Settings"));
            }
            State::Done(Outcome::Unavailable) => {
                ui.colored_label(crate::list::rgb(t.error), i18n::t("Location not available"));
            }
            State::Idle => {}
        }
        press = crate::live_location::actions(ui, matches!(state, State::Done(Outcome::Fix(_))), live, &mut lock(&SPAN), t);
    }));
    press.or(modal.should_close().then_some(crate::live_location::Press::Cancel))
}

/// Debug builds, GNOBBI_EGUI_VIEW=location-live: the phone's window with «Share live» and the duration, no account and no reading.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &matrix_desktop::DesignTokens) {
    if matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").as_deref() == Ok("location-live") {
        window(ctx, State::Done(sample()), true, t);
    }
}

/// Where a point is opened: the maps app of the platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapPlatform {
    Apple,
    Android,
    Desktop,
}

/// Six decimals with a point whatever the locale (Rust's `format!` never localises), and never a «-0.000000».
fn degrees(v: f64) -> String {
    let s = format!("{v:.6}");
    if s.starts_with('-') && s[1..].bytes().all(|b| b == b'0' || b == b'.') { s[1..].to_owned() } else { s }
}

/// The link that opens the point in the maps app of `platform`.
pub fn map_url(platform: MapPlatform, lat: f64, lon: f64) -> String {
    let (lat, lon) = (degrees(lat), degrees(lon));
    match platform {
        MapPlatform::Apple => format!("https://maps.apple.com/?ll={lat},{lon}&q={lat},{lon}"),
        MapPlatform::Android => format!("geo:{lat},{lon}?q={lat},{lon}"),
        MapPlatform::Desktop => format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lon}#map=16/{lat}/{lon}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests share the statics: one at a time.
    pub(super) static ONE: Mutex<()> = Mutex::new(());

    #[test]
    fn an_answer_is_kept_only_while_reading() {
        let _one = lock(&ONE);
        *lock(&STATE) = State::Idle;
        finish(Outcome::Denied);
        assert!(*lock(&STATE) == State::Idle, "a late answer must not reopen the window");
        *lock(&STATE) = State::Reading;
        finish(Outcome::Unavailable);
        assert!(*lock(&STATE) == State::Done(Outcome::Unavailable));
        *lock(&STATE) = State::Idle;
    }

    #[test]
    fn the_phone_dialog_asks_for_the_tile_under_the_point() {
        // Sydney: its own tile, no other test asks for it. No download in a test: every slot is taken.
        crate::tiles::hold_downloads(true);
        let ctx = crate::icons::test_context();
        let fix = Fix::new(-33.8568, 151.2153, None).unwrap();
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 600.))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| drop(window(ui.ctx(), State::Done(Outcome::Fix(fix)), false, &matrix_desktop::LIGHT)));
        out.textures_delta.clear();
        let (x, y) = crate::place::world_px(&fix);
        assert!(crate::tiles::asked((15, (x / 256.) as u32, (y / 256.) as u32)), "the dialog never asked for the tile under the point");
        crate::tiles::hold_downloads(false);
    }

    #[test]
    fn accuracy_is_rounded_up_to_whole_metres() {
        assert_eq!(accuracy_label(4.2), "±5 m");
        assert_eq!(accuracy_label(0.), "±0 m");
    }

    #[test]
    fn apple_maps_link() {
        assert_eq!(map_url(MapPlatform::Apple, 12.345678, 98.765432), "https://maps.apple.com/?ll=12.345678,98.765432&q=12.345678,98.765432");
    }

    #[test]
    fn android_geo_link() {
        assert_eq!(map_url(MapPlatform::Android, 12.345678, 98.765432), "geo:12.345678,98.765432?q=12.345678,98.765432");
    }

    #[test]
    fn desktop_keeps_the_openstreetmap_link() {
        assert_eq!(
            map_url(MapPlatform::Desktop, 12.345678, 98.765432),
            "https://www.openstreetmap.org/?mlat=12.345678&mlon=98.765432#map=16/12.345678/98.765432"
        );
    }

    #[test]
    fn negative_coordinates() {
        assert_eq!(map_url(MapPlatform::Apple, -23.456789, -45.678912), "https://maps.apple.com/?ll=-23.456789,-45.678912&q=-23.456789,-45.678912");
        assert_eq!(map_url(MapPlatform::Android, -23.456789, -45.678912), "geo:-23.456789,-45.678912?q=-23.456789,-45.678912");
        assert_eq!(
            map_url(MapPlatform::Desktop, -23.456789, -45.678912),
            "https://www.openstreetmap.org/?mlat=-23.456789&mlon=-45.678912#map=16/-23.456789/-45.678912"
        );
    }

    #[test]
    fn at_least_six_decimals_and_no_negative_zero() {
        assert_eq!(map_url(MapPlatform::Android, 1.5, -0.0000001), "geo:1.500000,0.000000?q=1.500000,0.000000");
    }

    /// Child side: runs under the comma locale given by the parent and checks it is really active.
    #[cfg(target_os = "linux")]
    #[test]
    fn locale_probe_comma_gives_points() {
        if std::env::var("GNOBBI_LOCALE_PROBE").is_err() {
            return;
        }
        // SAFETY: setlocale in a child process whose only test thread is this one.
        let point = unsafe {
            assert!(!libc::setlocale(libc::LC_ALL, c"".as_ptr()).is_null(), "locale not usable");
            *(*libc::localeconv()).decimal_point as u8
        };
        assert_eq!(point, b',', "the comma locale is not active");
        assert_eq!(map_url(MapPlatform::Apple, 1.5, 2.25), "https://maps.apple.com/?ll=1.500000,2.250000&q=1.500000,2.250000");
        assert_eq!(map_url(MapPlatform::Android, 1.5, 2.25), "geo:1.500000,2.250000?q=1.500000,2.250000");
        println!("PROBE_OK");
    }

    /// The locale goes to a child process: changing LC_ALL here would leak into every other test of the binary.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_comma_decimal_locale_still_gives_points() {
        for locale in ["it_IT.UTF-8", "de_DE.UTF-8"] {
            let installed = std::process::Command::new("locale").arg("-a").output().unwrap();
            let want = locale.replace("UTF-8", "utf8");
            assert!(
                String::from_utf8_lossy(&installed.stdout).lines().any(|l| l == want || l == locale),
                "{locale} is not installed (see `locale -a`): the test cannot prove anything"
            );
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["locale_probe_comma_gives_points", "--nocapture"])
                .env_clear()
                .env("LC_ALL", locale)
                .env("GNOBBI_LOCALE_PROBE", "1")
                .output()
                .unwrap();
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert!(out.status.success() && text.contains("PROBE_OK"), "{locale}: {text}");
        }
    }
}
