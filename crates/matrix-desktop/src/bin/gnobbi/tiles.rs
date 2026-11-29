//! OpenStreetMap tiles for the receiving bubble (`place`) and the send dialog (`location::map`): ONE HTTP client, ONE tile
//! store. Follows the OSM tile usage policy: only the tiles on screen (never a prefetch), at most `MAX_IN_FLIGHT` requests at a
//! time, an identifying User-Agent, no redirects, every body capped while it is received, and a disk cache in the app's cache
//! folder that obeys `Cache-Control`/`Expires`, revalidates with `If-None-Match` and is trimmed to `MAX_DISK_BYTES` (oldest
//! first). The cache is emptied when an account is removed. A tile that failed is asked again after `RETRY`.
//! The disk cache is our own code, not walkers' `HttpOptions::cache`: that one pulls `cacache`/`memmap2` (RUSTSEC-2026-0186) into
//! the running program and has no size limit.
use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Zoom, column, row.
pub type Key = (u8, u32, u32);

const MAX_IN_FLIGHT: usize = 2;
/// OSM raster tiles are 5-30 KB; anything near this is not a tile.
const MAX_TILE_BYTES: usize = 256 * 1024;
/// Decoded tiles kept (256x256x4 = 256 KB each); the least recently used one goes when it is full.
const MAX_TILES: usize = 96;
const MAX_ZOOM: u8 = 19;
const MAX_DISK_BYTES: u64 = 32 * 1024 * 1024;
/// A failed tile is not asked again before this.
const RETRY: Duration = Duration::from_secs(60);
/// OSM asks for at least a week when the server says nothing.
const DEFAULT_FRESH: u64 = 7 * 24 * 3600;
const BASE: &str = "https://tile.openstreetmap.org";
const USER_AGENT: &str = concat!("Gnobbi/", env!("CARGO_PKG_VERSION"), " (+https://gnobbi.chat)");

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn valid((z, x, y): Key) -> bool {
    z <= MAX_ZOOM && x < 1 << z && y < 1 << z
}

/// What the cache remembers next to a tile.
#[derive(Debug, PartialEq)]
struct Meta {
    /// Unix seconds until which the copy is fresh.
    expires: u64,
    etag: Option<String>,
}

/// When the answer says the copy stops being fresh; None = «do not keep it» (`no-store`).
fn freshness(headers: &reqwest::header::HeaderMap, now: u64) -> Option<u64> {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let control = text(reqwest::header::CACHE_CONTROL).unwrap_or("").to_ascii_lowercase();
    let directives: Vec<&str> = control.split(',').map(str::trim).collect();
    if directives.contains(&"no-store") {
        return None;
    }
    if directives.contains(&"no-cache") {
        return Some(now);
    }
    if let Some(age) = directives.iter().find_map(|d| d.strip_prefix("max-age=")) {
        return Some(now + age.trim_matches('"').parse().unwrap_or(0));
    }
    match text(reqwest::header::EXPIRES) {
        // An unreadable date («0», «-1») means already stale.
        Some(date) => Some(httpdate::parse_http_date(date).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(now, |d| d.as_secs())),
        None => Some(now + DEFAULT_FRESH),
    }
}

/// The disk copy: `<z>-<x>-<y>.png` and `<z>-<x>-<y>.meta` (first line the expiry, second the ETag).
struct Disk {
    dir: PathBuf,
    max_bytes: u64,
    writes: AtomicUsize,
}

impl Disk {
    fn new(dir: PathBuf, max_bytes: u64) -> Self {
        Self { dir, max_bytes, writes: AtomicUsize::new(0) }
    }

    fn path(&self, (z, x, y): Key, ext: &str) -> PathBuf {
        self.dir.join(format!("{z}-{x}-{y}.{ext}"))
    }

    fn read(&self, key: Key) -> Option<(Vec<u8>, Meta)> {
        let bytes = std::fs::read(self.path(key, "png")).ok()?;
        let meta = std::fs::read_to_string(self.path(key, "meta")).ok()?;
        let mut lines = meta.lines();
        let expires = lines.next()?.parse().ok()?;
        Some((bytes, Meta { expires, etag: lines.next().filter(|e| !e.is_empty()).map(str::to_owned) }))
    }

    fn write_meta(&self, key: Key, meta: &Meta) {
        let _ = std::fs::write(self.path(key, "meta"), format!("{}\n{}\n", meta.expires, meta.etag.as_deref().unwrap_or("")));
    }

    fn write(&self, key: Key, bytes: &[u8], meta: &Meta) {
        if std::fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        if std::fs::write(self.path(key, "png"), bytes).is_ok() {
            self.write_meta(key, meta);
        }
        // Trimming scans the folder: every 16th write is enough.
        if self.writes.fetch_add(1, Ordering::Relaxed) % 16 == 15 {
            self.prune();
        }
    }

    /// Deletes the oldest tiles until what is left fits `max_bytes`.
    fn prune(&self) {
        let mut files: Vec<(SystemTime, u64, PathBuf)> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                Some((m.modified().ok()?, m.len(), e.path()))
            })
            .collect();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        files.sort();
        for (_, len, path) in files {
            if total <= self.max_bytes {
                break;
            }
            let _ = std::fs::remove_file(path.with_extension("meta"));
            if std::fs::remove_file(path).is_ok() {
                total -= len;
            }
        }
    }

    fn clear(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The body of `resp`, refused as soon as it passes `max` bytes (Content-Length is not trusted).
async fn capped(mut resp: reqwest::Response, max: usize) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if body.len() + chunk.len() > max {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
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

/// The tile `key`: from the disk while it is fresh, else asked of `base` (with `If-None-Match` when a copy exists; a 304 renews
/// the copy), and kept on disk unless the server said `no-store`.
async fn load(client: &reqwest::Client, base: &str, disk: Option<&Disk>, key: Key) -> Option<egui::ColorImage> {
    let cached = disk.and_then(|d| d.read(key));
    if let Some((bytes, meta)) = &cached
        && meta.expires > now()
        && let Some(img) = decode(bytes)
    {
        return Some(img);
    }
    let mut request = client.get(format!("{base}/{}/{}/{}.png", key.0, key.1, key.2));
    if let Some(etag) = cached.as_ref().and_then(|(_, m)| m.etag.as_deref()) {
        request = request.header(reqwest::header::IF_NONE_MATCH, etag);
    }
    let resp = request.send().await.ok()?;
    let fresh_until = freshness(resp.headers(), now());
    let etag = resp.headers().get(reqwest::header::ETAG).and_then(|v| v.to_str().ok()).map(str::to_owned);
    match resp.status() {
        reqwest::StatusCode::NOT_MODIFIED => {
            let (bytes, old) = cached?;
            let img = decode(&bytes)?;
            if let (Some(disk), Some(expires)) = (disk, fresh_until) {
                disk.write_meta(key, &Meta { expires, etag: etag.or(old.etag) });
            }
            Some(img)
        }
        reqwest::StatusCode::OK => {
            let bytes = capped(resp, MAX_TILE_BYTES).await?;
            let img = decode(&bytes)?;
            if let (Some(disk), Some(expires)) = (disk, fresh_until) {
                disk.write(key, &bytes, &Meta { expires, etag });
            }
            Some(img)
        }
        _ => None,
    }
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

fn disk() -> Option<&'static Disk> {
    static DISK: OnceLock<Option<Disk>> = OnceLock::new();
    DISK.get_or_init(|| matrix_desktop::app_dirs(matrix_desktop::Platform::CURRENT, |k| std::env::var(k).ok()).map(|d| Disk::new(d.cache.join("tiles"), MAX_DISK_BYTES)))
        .as_ref()
}

/// The one client and the one runtime (a thread of its own) of every tile request, built on the first one.
fn net() -> Option<&'static (reqwest::Client, tokio::runtime::Handle)> {
    static NET: OnceLock<Option<(reqwest::Client, tokio::runtime::Handle)>> = OnceLock::new();
    NET.get_or_init(|| {
        let client = matrix_engine::auth::secure_http_builder().user_agent(USER_AGENT).build().ok()?;
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().enable_all().build().ok()?;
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

fn download(ctx: egui::Context, key: Key) {
    let generation = GENERATION.load(Ordering::Relaxed);
    let Some((client, handle)) = net() else {
        return finish(&ctx, key, None, generation);
    };
    let client = client.clone();
    handle.spawn(async move {
        let img = load(&client, BASE, disk(), key).await;
        let texture = img.map(|img| ctx.load_texture(format!("osm-{}-{}-{}", key.0, key.1, key.2), img, Default::default()));
        finish(&ctx, key, texture, generation);
    });
}

fn finish(ctx: &egui::Context, key: Key, texture: Option<egui::TextureHandle>, generation: u64) {
    state(|s| {
        s.in_flight = s.in_flight.saturating_sub(1);
        if GENERATION.load(Ordering::Relaxed) != generation {
            // The cache was emptied while this tile was on its way.
            s.tiles.remove(&key);
            if let Some(disk) = disk() {
                disk.clear();
            }
        } else {
            s.tiles.insert(key, texture.map_or_else(|| Slot::Failed(Instant::now()), |t| Slot::Ready(t, s.tick)));
        }
    });
    ctx.request_repaint();
}

/// Sign-out: the tiles in memory and on disk go (they say where the people of the rooms were).
pub fn clear() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
    state(|s| s.tiles.clear());
    if let Some(disk) = disk() {
        disk.clear();
    }
}

/// «© OpenStreetMap contributors»: the licence asks for it next to the map. A click returns the page to open, through the same
/// confirmation as every other link (eframe has no `links` feature: `ui.hyperlink_to` does nothing here).
pub fn credit(ui: &mut egui::Ui, size: f32) -> Option<matrix_desktop::SafeWebUrl> {
    let clicked = ui.link(egui::RichText::new("© OpenStreetMap contributors").size(size)).clicked();
    clicked.then(|| matrix_desktop::SafeWebUrl::parse("https://www.openstreetmap.org/copyright")).flatten()
}

/// Test hook: no download starts while held (every slot is taken).
#[cfg(test)]
pub fn hold_downloads(on: bool) {
    state(|s| s.in_flight = if on { MAX_IN_FLIGHT } else { 0 });
}

/// walkers' view of the same store, for the send dialog (desktop only: phones have no dialog).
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

    /// A tile server on loopback: answers every request with `reply(request headers)` and counts them.
    struct Server {
        url: String,
        requests: std::sync::Arc<Mutex<Vec<String>>>,
    }

    fn serve(reply: impl Fn(&str) -> Vec<u8> + Send + 'static) -> Server {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                let answer = reply(&request);
                lock(&seen).push(request);
                let _ = stream.write_all(&answer);
            }
        });
        Server { url, requests }
    }

    fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn fetch(server: &Server, disk: &Disk, key: Key) -> bool {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(load(&reqwest::Client::new(), &server.url, Some(disk), key)).is_some()
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gnobbi-tiles-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_second_request_of_a_fresh_tile_does_not_go_out() {
        let body = png();
        let server = serve(move |_| response("200 OK", "Cache-Control: max-age=3600\r\nETag: \"a\"\r\n", &body));
        let disk = Disk::new(temp("fresh"), MAX_DISK_BYTES);
        assert!(fetch(&server, &disk, (15, 17220, 11727)));
        assert!(fetch(&server, &disk, (15, 17220, 11727)));
        assert_eq!(lock(&server.requests).len(), 1, "the copy on disk is fresh");
        disk.clear();
    }

    #[test]
    fn a_stale_tile_is_revalidated_and_a_304_renews_the_copy() {
        let body = png();
        let server = serve(move |request| {
            if request.to_ascii_lowercase().contains("if-none-match: \"a\"") {
                response("304 Not Modified", "Cache-Control: max-age=3600\r\n", b"")
            } else {
                response("200 OK", "Cache-Control: max-age=0\r\nETag: \"a\"\r\n", &body)
            }
        });
        let disk = Disk::new(temp("stale"), MAX_DISK_BYTES);
        assert!(fetch(&server, &disk, (3, 1, 2)));
        assert!(fetch(&server, &disk, (3, 1, 2)), "the 304 gives the stored picture");
        assert_eq!(lock(&server.requests).len(), 2);
        assert!(fetch(&server, &disk, (3, 1, 2)));
        assert_eq!(lock(&server.requests).len(), 2, "renewed for an hour");
        disk.clear();
    }

    #[test]
    fn no_store_leaves_nothing_on_disk_and_expires_is_obeyed() {
        let body = png();
        let server = serve(move |_| response("200 OK", "Cache-Control: no-store\r\n", &body));
        let disk = Disk::new(temp("nostore"), MAX_DISK_BYTES);
        assert!(fetch(&server, &disk, (3, 1, 2)));
        assert!(disk.read((3, 1, 2)).is_none());
        let mut h = reqwest::header::HeaderMap::new();
        h.insert(reqwest::header::EXPIRES, "Thu, 01 Jan 1970 00:00:10 GMT".parse().unwrap());
        assert_eq!(freshness(&h, 1000), Some(10));
        h.insert(reqwest::header::EXPIRES, "0".parse().unwrap());
        assert_eq!(freshness(&h, 1000), Some(1000), "an unreadable date is already stale");
        h.insert(reqwest::header::CACHE_CONTROL, "public, max-age=60".parse().unwrap());
        assert_eq!(freshness(&h, 1000), Some(1060), "max-age wins over Expires");
        assert_eq!(freshness(&reqwest::header::HeaderMap::new(), 1000), Some(1000 + DEFAULT_FRESH));
    }

    #[test]
    fn a_body_over_the_cap_or_a_big_picture_is_not_a_tile() {
        let server = serve(|_| response("200 OK", "", &vec![0u8; MAX_TILE_BYTES + 1]));
        let disk = Disk::new(temp("cap"), MAX_DISK_BYTES);
        assert!(!fetch(&server, &disk, (3, 1, 2)));
        let mut big = Vec::new();
        image::RgbaImage::new(1024, 1024).write_to(&mut std::io::Cursor::new(&mut big), image::ImageFormat::Png).unwrap();
        assert!(decode(&big).is_none(), "the size is read from the header and refused");
        assert!(decode(&png()).is_some());
    }

    #[test]
    fn the_disk_stays_under_its_limit_and_the_oldest_tiles_go_first() {
        let tile = png();
        let dir = temp("limit");
        let disk = Disk::new(dir.clone(), 3 * tile.len() as u64);
        let meta = Meta { expires: u64::MAX, etag: None };
        for x in 0..5u32 {
            disk.write((15, x, 0), &tile, &meta);
            let file = std::fs::File::options().write(true).open(disk.path((15, x, 0), "png")).unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(1000 + u64::from(x))).unwrap();
        }
        disk.prune();
        let left: Vec<u32> = (0..5).filter(|x| disk.read((15, *x, 0)).is_some()).collect();
        assert_eq!(left, [2, 3, 4]);
        assert!(!disk.path((15, 0, 0), "meta").exists());
        disk.clear();
        assert!(!dir.exists());
    }

    #[test]
    fn a_key_outside_the_map_is_never_asked() {
        assert!(valid((0, 0, 0)) && valid((19, (1 << 19) - 1, 0)));
        assert!(!valid((20, 0, 0)) && !valid((2, 4, 0)) && !valid((2, 0, 4)));
    }
}
