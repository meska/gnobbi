//! Avatar thumbnails: fetched through the SDK, capped while received, kept only in the account's sealed SDK media
//! store (no plain picture on disk; size, expiry, «Clear» and logout are the store's).
//! A missing, refused or broken avatar is `Ok(None)`: the caller shows the initials.
use matrix_sdk::media::MediaFetcher as _;
use crate::auth::AccountSession;
use crate::media::MediaError;
use matrix_sdk::media::{
    DefaultMediaFetcher, MediaFormat, MediaRequestParameters, MediaThumbnailSettings,
};
use matrix_sdk::ruma::{
    MxcUri, api::client::media::get_content_thumbnail::v3::Method, events::room::MediaSource,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Requested thumbnail side in pixels (cropped square), not the original.
pub const AVATAR_PX: u32 = 96;
/// Cap on one thumbnail, enforced while the body is received.
pub const AVATAR_MAX_BYTES: usize = 256 * 1024;
/// The big picture of a profile card (about 110 pt at 3x), with its own cap.
pub const AVATAR_LARGE_PX: u32 = 384;
pub const AVATAR_LARGE_MAX_BYTES: usize = 1024 * 1024;
/// Simultaneous downloads.
pub const AVATAR_MAX_CONCURRENT: usize = 4;

pub struct AvatarCache {
    max_bytes: usize,
    permits: tokio::sync::Semaphore,
    // One lock per avatar and size: a second request waits, then hits the store.
    inflight: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    downloads: AtomicUsize,
    active: AtomicUsize,
    peak: AtomicUsize,
}

impl Default for AvatarCache {
    fn default() -> Self {
        Self::with_limits(AVATAR_MAX_BYTES, AVATAR_MAX_CONCURRENT)
    }
}

impl AvatarCache {
    pub fn with_limits(max_bytes: usize, concurrent: usize) -> Self {
        Self {
            max_bytes,
            permits: tokio::sync::Semaphore::new(concurrent),
            inflight: Mutex::default(),
            downloads: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        }
    }

    /// Network fetches started so far (cache hits are not counted).
    pub fn downloads(&self) -> usize {
        self.downloads.load(Ordering::Relaxed)
    }

    /// Highest number of fetches that ran at the same time.
    pub fn peak_concurrent(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    /// The avatar thumbnail bytes for `mxc`, from the sealed store when cached.
    pub async fn get(&self, client: &matrix_sdk::Client, mxc: &str) -> Option<Vec<u8>> {
        self.try_get(client, mxc).await.ok()
    }

    /// Like `get`; `Err(true)` is a transient failure (no connection, timeout, 5xx, 429)
    /// worth asking again later, `Err(false)` is final (missing, refused, junk, too big).
    pub async fn try_get(&self, client: &matrix_sdk::Client, mxc: &str) -> Result<Vec<u8>, bool> {
        self.try_get_sized(client, mxc, AVATAR_PX, self.max_bytes).await
    }

    /// The big thumbnail of the profile card; cached beside the small one.
    pub async fn try_get_large(&self, client: &matrix_sdk::Client, mxc: &str) -> Result<Vec<u8>, bool> {
        self.try_get_sized(client, mxc, AVATAR_LARGE_PX, AVATAR_LARGE_MAX_BYTES).await
    }

    async fn try_get_sized(&self, client: &matrix_sdk::Client, mxc: &str, px: u32, max_bytes: usize) -> Result<Vec<u8>, bool> {
        let uri = <&MxcUri>::from(mxc);
        uri.parts().map_err(|_| false)?;
        let thumbnail = MediaFormat::Thumbnail(MediaThumbnailSettings::with_method(Method::Crop, px.into(), px.into()));
        let request = MediaRequestParameters { source: MediaSource::Plain(uri.to_owned()), format: thumbnail };
        if let Some(hit) = crate::media_sdk::stored_image(client, &request, max_bytes).await {
            return Ok(hit);
        }
        let name = format!("{px}|{mxc}");
        let lock = self
            .inflight
            .lock()
            .map_err(|_| false)?
            .entry(name.clone())
            .or_default()
            .clone();
        let _turn = lock.lock().await;
        let result = async {
            if let Some(hit) = crate::media_sdk::stored_image(client, &request, max_bytes).await {
                return Ok(hit);
            }
            let _permit = self.permits.acquire().await.map_err(|_| false)?;
            let since = crate::media_cache::clears();
            let bytes = self.fetch(client, &request, max_bytes).await?;
            crate::media_cache::keep(client, &request, bytes.clone(), since).await;
            Ok(bytes)
        }
        .await;
        if let Ok(mut inflight) = self.inflight.lock() {
            inflight.remove(&name);
        }
        result
    }

    /// The picture as uploaded, for retouching: same fetch as the thumbnail, capped at the media limit while received, never stored.
    pub async fn original(&self, client: &matrix_sdk::Client, mxc: &str) -> Result<Vec<u8>, bool> {
        self.original_capped(client, mxc, crate::media::MAX_MEDIA_BYTES).await
    }

    pub async fn original_capped(&self, client: &matrix_sdk::Client, mxc: &str, max_bytes: usize) -> Result<Vec<u8>, bool> {
        let uri = <&MxcUri>::from(mxc);
        let _permit = self.permits.acquire().await.map_err(|_| false)?;
        let request = MediaRequestParameters { source: MediaSource::Plain(uri.to_owned()), format: MediaFormat::File };
        self.fetch(client, &request, max_bytes).await
    }

    async fn fetch(&self, client: &matrix_sdk::Client, request: &MediaRequestParameters, max_bytes: usize) -> Result<Vec<u8>, bool> {
        let now = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        self.downloads.fetch_add(1, Ordering::SeqCst);
        let config = client
            .request_config()
            .timeout(Some(Duration::from_secs(15)))
            .max_response_size(Some(max_bytes));
        // The fetcher only: what goes into the store is decided by the caller.
        let bytes = DefaultMediaFetcher
            .fetch_media_content_with_config(client, request, config, None)
            .await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        let bytes = bytes.map_err(|e| is_transient(&e))?;
        crate::media_sdk::mime_of(&bytes).ok_or(false)?;
        Ok(bytes)
    }
}

// shortcut: a 502 from a proxy with a non-Matrix body counts as final, upgrade if it shows up.
fn is_transient(e: &matrix_sdk::Error) -> bool {
    match e {
        matrix_sdk::Error::Http(h) => http_transient(h),
        _ => false,
    }
}

fn http_transient(e: &matrix_sdk::HttpError) -> bool {
    use matrix_sdk::HttpError;
    match e {
        HttpError::Reqwest(_) => true,
        // The SDK caches a failed `/versions` call and hands it back wrapped.
        HttpError::Cached(inner) => http_transient(inner),
        _ => e.as_client_api_error().is_some_and(|api| {
            api.status_code.is_server_error() || api.status_code.as_u16() == 429
        }),
    }
}

impl AccountSession {
    /// Avatar thumbnail for an `mxc` URI from `RoomInfo.avatar` or `HistorySender.avatar`.
    /// `Ok(None)` means show the initials. Needs a saved profile (its sealed store).
    pub async fn avatar_thumbnail(&self, mxc: &str) -> Result<Option<Vec<u8>>, MediaError> {
        let client = self.client.as_ref().ok_or(MediaError::LoggedOut)?;
        Ok(match self.avatar_cache() {
            Some(cache) => cache.get(client, mxc).await,
            None => None,
        })
    }

    pub fn avatar_cache(&self) -> Option<&AvatarCache> {
        self.store.as_ref().map(|store| &*store.avatars)
    }
}

/// The worker's avatar source: the account client, the shared cache and the worker runtime.
#[derive(Clone)]
pub struct AvatarFetcher {
    client: matrix_sdk::Client,
    cache: Arc<AvatarCache>,
    runtime: tokio::runtime::Handle,
    /// Link previews share this client; their answers are cached per URL.
    previews: Arc<crate::link_preview::LinkPreviews>,
}

impl AvatarFetcher {
    pub fn new(session: &AccountSession, runtime: tokio::runtime::Handle) -> Option<Self> {
        Some(Self {
            client: session.client.clone()?,
            cache: session.store.as_ref()?.avatars.clone(),
            runtime,
            previews: Default::default(),
        })
    }
}

impl crate::avatar::AvatarSource for AvatarFetcher {
    fn request_link_preview(&self, url: String, out: std::sync::mpsc::Sender<(String, Option<crate::link_preview::LinkPreview>)>) {
        let me = self.clone();
        self.runtime.spawn(async move {
            let got = me.previews.get(&me.client, &url).await;
            let _ = out.send((url, got));
            crate::wake::now();
        });
    }

    fn request(&self, mxc: String, out: std::sync::mpsc::Sender<crate::avatar::AvatarPicture>) {
        let me = self.clone();
        self.runtime.spawn(async move {
            let (rgba, retry) = match me.cache.try_get(&me.client, &mxc).await {
                Ok(bytes) => (
                    tokio::task::spawn_blocking(move || decode(&bytes))
                        .await
                        .ok()
                        .flatten(),
                    false,
                ),
                Err(retry) => (None, retry),
            };
            let _ = out.send(crate::avatar::AvatarPicture { mxc, rgba, retry, anim: None });
            crate::wake::now();
        });
    }

    fn request_large(&self, mxc: String, out: std::sync::mpsc::Sender<crate::avatar::AvatarPicture>) {
        let me = self.clone();
        self.runtime.spawn(async move {
            let (rgba, retry) = match me.cache.try_get_large(&me.client, &mxc).await {
                Ok(bytes) => (tokio::task::spawn_blocking(move || decode(&bytes)).await.ok().flatten(), false),
                Err(retry) => (None, retry),
            };
            let _ = out.send(crate::avatar::AvatarPicture { mxc: crate::avatar::large_key(&mxc), rgba, retry, anim: None });
            crate::wake::now();
        });
    }

    fn request_original(&self, mxc: String, out: std::sync::mpsc::Sender<crate::avatar::AvatarPicture>) {
        let me = self.clone();
        self.runtime.spawn(async move {
            let (rgba, retry) = match me.cache.original(&me.client, &mxc).await {
                Ok(bytes) => {
                    let decoded = tokio::task::spawn_blocking(move || crate::profile::decode_bytes(&bytes).ok().map(|p| p.into_rgba8()));
                    (decoded.await.ok().flatten().map(|p| (p.width(), p.height(), p.into_raw())), false)
                }
                Err(retry) => (None, retry),
            };
            let _ = out.send(crate::avatar::AvatarPicture { mxc, rgba, retry, anim: None });
            crate::wake::now();
        });
    }

    fn request_animated(&self, mxc: String, out: std::sync::mpsc::Sender<crate::avatar::AvatarPicture>) {
        let me = self.clone();
        self.runtime.spawn(async move {
            let Ok(bytes) = me.cache.original_capped(&me.client, &mxc, ANIMATED_MAX_BYTES).await else { return };
            let Ok(Some(anim)) = tokio::task::spawn_blocking(move || crate::anim::decode(&bytes)).await else { return };
            let first = (anim.width, anim.height, anim.rgba[0].clone());
            let _ = out.send(crate::avatar::AvatarPicture { mxc, rgba: Some(first), retry: false, anim: Some(anim) });
            crate::wake::now();
        });
    }
}

/// A sticker animated on hover is a small file; the cap is enforced while it is received. Twice the pack limit
/// (`stickers::MAX_BYTES`, which `sticker_anim::prepare` never exceeds) leaves room for other clients' stickers.
const ANIMATED_MAX_BYTES: usize = 2 * crate::stickers::MAX_BYTES;

/// Square thumbnails are 96 px; anything much larger is not an avatar we asked for.
fn decode(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    let rgba = reader.decode().ok()?.to_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

#[cfg(test)]
mod decode_tests {
    #[test]
    fn decodes_a_small_png_and_refuses_junk_and_oversize() {
        let mut png = Vec::new();
        let write = |w, h, out: &mut Vec<u8>| {
            image::RgbaImage::new(w, h)
                .write_to(&mut std::io::Cursor::new(out), image::ImageFormat::Png)
                .unwrap()
        };
        write(96, 96, &mut png);
        let (w, h, rgba) = super::decode(&png).unwrap();
        assert_eq!((w, h, rgba.len()), (96, 96, 96 * 96 * 4));
        assert!(super::decode(b"not an image").is_none());
        let mut big = Vec::new();
        write(600, 10, &mut big);
        assert!(super::decode(&big).is_none());
    }
}
