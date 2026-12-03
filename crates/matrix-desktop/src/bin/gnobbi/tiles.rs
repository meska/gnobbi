//! OpenStreetMap tiles for the receiving bubble (`place`) and the send dialog (`location::map`): ONE HTTP client, ONE tile
//! store. Follows the OSM tile usage policy: only the tiles on screen (never a prefetch), at most `MAX_IN_FLIGHT` requests at a
//! time, an identifying User-Agent, no redirects, every body capped while it is received. Tiles live in memory only (an LRU of
//! `MAX_TILES`): nothing is written to disk in the clear. A tile that failed is asked again after `RETRY`; the first failure
//! of the run is logged once, without the URL (it holds the coordinates).
use eframe::egui;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Zoom, column, row.
pub type Key = (u8, u32, u32);

const MAX_IN_FLIGHT: usize = 2;
/// OSM raster tiles are 5-30 KB; anything near this is not a tile.
const MAX_TILE_BYTES: usize = 256 * 1024;
/// Decoded tiles kept (256x256x4 = 256 KB each); the least recently used one goes when it is full.
const MAX_TILES: usize = 96;
const MAX_ZOOM: u8 = 19;
/// A failed tile is not asked again before this.
const RETRY: Duration = Duration::from_secs(60);
const BASE: &str = "https://tile.openstreetmap.org";
const USER_AGENT: &str = concat!("Gnobbi/", env!("CARGO_PKG_VERSION"), " (+https://gnobbi.chat)");

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn valid((z, x, y): Key) -> bool {
    z <= MAX_ZOOM && x < 1 << z && y < 1 << z
}

/// Why a request failed: reqwest's `Display` is only the kind («error sending request»), the cause (DNS, TLS, refused, timeout)
/// is in the `source()` chain, which holds no URL once `without_url` has run.
fn why(e: reqwest::Error) -> String {
    let e = e.without_url();
    let mut out = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        out.push_str(&format!(": {s}"));
        source = s.source();
    }
    out
}

/// The tiles folder an older version left in the cache (PNGs named by zoom-column-row, in the clear): removed at start.
pub fn remove_old_cache(cache: &std::path::Path) {
    let _ = std::fs::remove_dir_all(cache.join("tiles"));
}

/// The body of `resp`, refused as soon as it passes `max` bytes (Content-Length is not trusted).
async fn capped(mut resp: reqwest::Response, max: usize) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(why)? {
        if body.len() + chunk.len() > max {
            return Err("tile body over the cap".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// A PNG of at most 512 px a side; the size is read from the header before anything is decoded.
fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    let reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let (w, h) = reader.into_dimensions().ok()?;
    if w > 512 || h > 512 {
        return None;
    }
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
    Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.to_rgba8().as_raw()))
}

/// The tile `key` asked of `base`. The error says why it failed and never holds the URL.
async fn load(client: &reqwest::Client, base: &str, key: Key) -> Result<egui::ColorImage, String> {
    let resp = client.get(format!("{base}/{}/{}/{}.png", key.0, key.1, key.2)).send().await.map_err(why)?;
    if resp.status() != reqwest::StatusCode::OK {
        return Err(format!("HTTP {}", resp.status()));
    }
    decode(&capped(resp, MAX_TILE_BYTES).await?).ok_or_else(|| "not a PNG tile".to_owned())
}

enum Slot {
    Loading,
    /// The texture and when it was last asked for.
    Ready(egui::TextureHandle, u64),
    Failed(Instant),
}

#[derive(Default)]
struct State {
    tiles: HashMap<Key, Slot>,
    in_flight: usize,
    tick: u64,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// Bumped by `clear`: a download that started before it must not leave a tile behind.
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn state<T>(f: impl FnOnce(&mut State) -> T) -> T {
    f(lock(&STATE).get_or_insert_with(State::default))
}

fn builder() -> reqwest::ClientBuilder {
    matrix_engine::auth::secure_http_builder().user_agent(USER_AGENT)
}

/// The one client and the one runtime (a thread of its own) of every tile request, built on the first one.
fn net() -> Option<&'static (reqwest::Client, tokio::runtime::Handle)> {
    static NET: OnceLock<Option<(reqwest::Client, tokio::runtime::Handle)>> = OnceLock::new();
    NET.get_or_init(|| {
        let client = builder().build().map_err(why).inspect_err(|e| { report(e); }).ok()?;
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().enable_all().build().inspect_err(|e| { report(&e.to_string()); }).ok()?;
        let handle = rt.handle().clone();
        std::thread::Builder::new().name("gnobbi-tiles".into()).spawn(move || rt.block_on(std::future::pending::<()>())).ok()?;
        Some((client, handle))
    })
    .as_ref()
}

/// The tile when it is ready; starts its download (when a slot is free) otherwise.
pub fn get(ctx: &egui::Context, key: Key) -> Option<egui::TextureHandle> {
    if !valid(key) {
        return None;
    }
    #[cfg(test)]
    lock(&ASKED).push(key);
    let start = state(|s| {
        s.tick += 1;
        let tick = s.tick;
        match s.tiles.get_mut(&key) {
            Some(Slot::Ready(texture, used)) => {
                *used = tick;
                return Err(Some(texture.clone()));
            }
            Some(Slot::Loading) => return Err(None),
            Some(Slot::Failed(at)) if at.elapsed() < RETRY => {
                ctx.request_repaint_after(RETRY - at.elapsed());
                return Err(None);
            }
            _ => {}
        }
        if s.in_flight >= MAX_IN_FLIGHT {
            ctx.request_repaint_after(Duration::from_millis(250));
            return Err(None);
        }
        if s.tiles.len() >= MAX_TILES {
            let oldest = s.tiles.iter().filter_map(|(k, v)| if let Slot::Ready(_, used) = v { Some((*used, *k)) } else { None }).min();
            if let Some((_, k)) = oldest {
                s.tiles.remove(&k);
            }
        }
        s.tiles.insert(key, Slot::Loading);
        s.in_flight += 1;
        Ok(())
    });
    match start {
        Err(ready) => ready,
        Ok(()) => {
            download(ctx.clone(), key);
            None
        }
    }
}

/// The first failure of the run, once (logcat / os_log on phones, stderr on desktop).
fn report(why: &str) -> bool {
    static LOGGED: AtomicBool = AtomicBool::new(false);
    report_once(&LOGGED, why)
}

/// True when this call wrote the line.
fn report_once(logged: &AtomicBool, why: &str) -> bool {
    if logged.swap(true, Ordering::Relaxed) {
        return false;
    }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    log::warn!("gnobbi tiles: {why}");
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    matrix_domain::qeprintln!("gnobbi tiles: {why}");
    true
}

fn download(ctx: egui::Context, key: Key) {
    let generation = GENERATION.load(Ordering::Relaxed);
    let Some((client, handle)) = net() else {
        return finish(&ctx, key, None, generation);
    };
    let client = client.clone();
    handle.spawn(async move {
        let texture = match load(&client, BASE, key).await {
            Ok(img) => Some(ctx.load_texture(format!("osm-{}-{}-{}", key.0, key.1, key.2), img, Default::default())),
            Err(why) => {
                let _ = report(&why);
                None
            }
        };
        finish(&ctx, key, texture, generation);
    });
}

fn finish(ctx: &egui::Context, key: Key, texture: Option<egui::TextureHandle>, generation: u64) {
    state(|s| {
        s.in_flight = s.in_flight.saturating_sub(1);
        if GENERATION.load(Ordering::Relaxed) != generation {
            // The store was emptied while this tile was on its way.
            s.tiles.remove(&key);
        } else {
            s.tiles.insert(key, texture.map_or_else(|| Slot::Failed(Instant::now()), |t| Slot::Ready(t, s.tick)));
        }
    });
    ctx.request_repaint();
}

/// Sign-out: the tiles go (they say where the people of the rooms were).
pub fn clear() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
    state(|s| s.tiles.clear());
}

/// «© OpenStreetMap contributors»: the licence asks for it next to the map. A click returns the page to open (the caller decides
/// whether to ask first; eframe has no `links` feature: `ui.hyperlink_to` does nothing here).
pub fn credit(ui: &mut egui::Ui, size: f32) -> Option<matrix_desktop::SafeWebUrl> {
    let clicked = ui.link(egui::RichText::new("© OpenStreetMap contributors").size(size)).clicked();
    clicked.then(|| matrix_desktop::SafeWebUrl::parse("https://www.openstreetmap.org/copyright")).flatten()
}

/// Test hook: every key `get` was asked for (a held download leaves no slot behind).
#[cfg(test)]
static ASKED: Mutex<Vec<Key>> = Mutex::new(Vec::new());

#[cfg(test)]
pub fn asked(key: Key) -> bool {
    lock(&ASKED).contains(&key)
}

/// Test hook: no download starts while held (every slot is taken). Counted, so two tests holding it at once do not free
/// each other: the slots free when the last one lets go.
#[cfg(test)]
pub fn hold_downloads(on: bool) {
    static HOLDERS: AtomicU64 = AtomicU64::new(0);
    let n = if on { HOLDERS.fetch_add(1, Ordering::SeqCst) + 1 } else { HOLDERS.fetch_sub(1, Ordering::SeqCst) - 1 };
    state(|s| s.in_flight = if n > 0 { MAX_IN_FLIGHT } else { 0 });
}

/// Test hook: a ready 256x256 tile for `key`.
#[cfg(test)]
pub fn put(ctx: &egui::Context, key: Key) {
    let texture = ctx.load_texture("test-tile", egui::ColorImage::filled([256, 256], egui::Color32::GRAY), egui::TextureOptions::LINEAR);
    state(|s| drop(s.tiles.insert(key, Slot::Ready(texture, 0))));
}

/// walkers' view of the same store, for the send dialog (desktop only).
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub struct Shared(pub egui::Context);

#[cfg(not(any(target_os = "ios", target_os = "android")))]
impl walkers::Tiles for Shared {
    fn at(&mut self, id: walkers::TileId) -> Option<walkers::TilePiece> {
        let texture = get(&self.0, (id.zoom, id.x, id.y))?;
        Some(walkers::TilePiece::new(walkers::Tile::Raster(texture), egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.))))
    }

    fn attribution(&self) -> walkers::sources::Attribution {
        use walkers::sources::TileUrls;
        walkers::sources::OpenStreetMap.attribution()
    }

    fn tile_size(&self) -> u32 {
        256
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn png() -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::new(256, 256).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    /// A tile server on loopback: answers every request with `reply(request headers)` and keeps the requests.
    fn serve(reply: impl Fn() -> Vec<u8> + Send + 'static) -> (String, std::sync::Arc<Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                lock(&seen).push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let _ = stream.write_all(&reply());
            }
        });
        (url, requests)
    }

    fn response(status: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        out.extend_from_slice(body);
        out
    }

    /// The app's own client (User-Agent and all), only allowed to talk plain HTTP to the loopback server.
    fn fetch(url: &str, key: Key) -> Result<egui::ColorImage, String> {
        let client = builder().https_only(false).build().unwrap();
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(load(&client, url, key))
    }

    #[test]
    fn the_request_carries_the_user_agent_the_osm_policy_asks_for() {
        let body = png();
        let (url, requests) = serve(move || response("200 OK", &body));
        assert!(fetch(&url, (15, 17220, 11727)).is_ok());
        let request = lock(&requests)[0].to_ascii_lowercase();
        assert!(request.contains(&format!("user-agent: {}", USER_AGENT.to_ascii_lowercase())), "{request}");
        assert!(USER_AGENT.starts_with("Gnobbi/"));
    }

    #[test]
    fn a_refusal_a_dead_server_and_a_bad_body_are_errors_that_never_hold_the_url() {
        let (url, _) = serve(|| response("403 Forbidden", b"blocked"));
        let err = fetch(&url, (15, 17220, 11727)).unwrap_err();
        assert_eq!(err, "HTTP 403 Forbidden");
        let (url, _) = serve(|| response("200 OK", b"not a picture"));
        assert_eq!(fetch(&url, (3, 1, 2)).unwrap_err(), "not a PNG tile");
        let (url, _) = serve(|| response("200 OK", &vec![0u8; MAX_TILE_BYTES + 1]));
        assert_eq!(fetch(&url, (3, 1, 2)).unwrap_err(), "tile body over the cap");
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", dead.local_addr().unwrap());
        drop(dead);
        let err = fetch(&url, (15, 17220, 11727)).unwrap_err();
        assert!(!err.contains("17220") && !err.contains("127.0.0.1"), "{err}");
        assert_ne!(err, "error sending request", "the cause must follow the kind");
        assert!(err.starts_with("error sending request: "), "{err}");
    }

    #[test]
    fn only_the_first_failure_is_logged() {
        let logged = AtomicBool::new(false);
        assert!(report_once(&logged, "first"));
        assert!(!report_once(&logged, "second"));
    }

    #[test]
    fn the_old_clear_text_cache_is_removed_and_nothing_else() {
        let cache = std::env::temp_dir().join(format!("gnobbi-tiles-test-{}", std::process::id()));
        std::fs::create_dir_all(cache.join("tiles")).unwrap();
        std::fs::write(cache.join("tiles/15-1-2.png"), b"x").unwrap();
        std::fs::write(cache.join("keep"), b"x").unwrap();
        remove_old_cache(&cache);
        assert!(!cache.join("tiles").exists() && cache.join("keep").exists());
        remove_old_cache(&cache); // already gone: no error
        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_big_picture_is_not_a_tile() {
        let mut big = Vec::new();
        image::RgbaImage::new(1024, 1024).write_to(&mut std::io::Cursor::new(&mut big), image::ImageFormat::Png).unwrap();
        assert!(decode(&big).is_none(), "the size is read from the header and refused");
        assert!(decode(&png()).is_some());
    }

    #[test]
    fn a_key_outside_the_map_is_never_asked() {
        assert!(valid((0, 0, 0)) && valid((19, (1 << 19) - 1, 0)));
        assert!(!valid((20, 0, 0)) && !valid((2, 4, 0)) && !valid((2, 0, 4)));
    }
}
