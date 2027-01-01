//! Backend-only image processing. No UI, filesystem paths or remote diagnostics.
use matrix_sdk::media::MediaFetcher as _;
use crate::RequestTag;
use crate::auth::AccountSession;
use matrix_domain::{EventId, RoomScope, TransactionId};
use std::time::Duration;

#[cfg(test)]
tokio::task_local! {
    pub(crate) static VIDEO_DECODE_ENTRIES: std::cell::Cell<(usize, usize)>;
}

async fn cancellable<T>(
    client: &matrix_sdk::Client,
    tag: &RequestTag,
    future: impl std::future::Future<Output = Result<T, MediaError>>,
) -> Result<T, MediaError> {
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut future = std::pin::pin!(future);
    loop {
        if tag.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        let now = tokio::time::Instant::now();
        // Waiting out a server's 429 is not a failed download.
        if client.is_throttled() {
            deadline = now + Duration::from_secs(15);
        }
        if now >= deadline {
            return Err(MediaError::Deadline);
        }
        match tokio::time::timeout((deadline - now).min(Duration::from_millis(20)), &mut future)
            .await
        {
            Ok(result) => {
                return if tag.is_cancelled() {
                    Err(MediaError::Cancelled)
                } else {
                    result
                };
            }
            Err(_) => continue,
        }
    }
}

/// The download arrived whole and then failed decryption or its hash check (the only IO there): asking again gives the same bytes.
fn undecryptable(error: &matrix_sdk::Error) -> bool {
    matches!(error, matrix_sdk::Error::Io(_) | matrix_sdk::Error::DecryptorError(_))
}

/// A fetch error the caller can act on: over the cap, gone for good (404, does not decrypt), or anything else (may pass: 5xx, network).
fn fetch_error(error: matrix_sdk::Error) -> MediaError {
    match &error {
        _ if undecryptable(&error) => MediaError::InvalidImage,
        matrix_sdk::Error::Http(e) if matches!(**e, matrix_sdk::HttpError::ResponseTooLarge { .. }) => MediaError::TooLarge,
        _ if error.as_client_api_error().is_some_and(|e| e.status_code == 404) => MediaError::NotFound,
        _ => MediaError::Failed,
    }
}

/// Worth asking again later: anything but a clear «no» (too large, does not decrypt, or a client error other than 429).
fn passing_fault(error: &matrix_sdk::Error) -> bool {
    if undecryptable(error) {
        return false;
    }
    if matches!(error, matrix_sdk::Error::Http(e) if matches!(**e, matrix_sdk::HttpError::ResponseTooLarge { .. })) {
        return false;
    }
    error.as_client_api_error().is_none_or(|e| e.status_code.as_u16() == 429 || e.status_code.is_server_error())
}

/// A redacted event keeps no content: its media is gone like a 404.
fn redacted<T>(raw: &matrix_sdk::ruma::serde::Raw<T>) -> bool {
    raw.get_field::<serde_json::Value>("unsigned").ok().flatten().is_some_and(|u| u.get("redacted_because").is_some())
}

/// The event from the local event cache first (a restart with no network still shows the stored media), the server otherwise.
/// A cached event the SDK could not decrypt is asked again: it may decrypt now, and only the server round trip tells.
pub(crate) async fn local_or_fetch_event(room: &matrix_sdk::Room, id: &matrix_sdk::ruma::EventId) -> matrix_sdk::Result<matrix_sdk::deserialized_responses::TimelineEvent> {
    use matrix_sdk::deserialized_responses::TimelineEventKind;
    let event = room.load_or_fetch_event(id, None).await?;
    if matches!(event.kind, TimelineEventKind::UnableToDecrypt { .. }) { room.event(id, None).await } else { Ok(event) }
}

const VIDEO_THUMBNAIL_MAX_BYTES: usize = 1_048_576;
const THUMBNAIL_MAX_BYTES: usize = 1_048_576;
pub(crate) const THUMB_SIZE: (u32, u32) = (320, 240);

/// Memory-cache key of an image thumbnail: source, size and method (`MediaThumbnailSettings::new` scales).
pub fn thumb_key(mxc: &str) -> String {
    format!("{mxc}|{}x{}|scale", THUMB_SIZE.0, THUMB_SIZE.1)
}

/// Largest picture the SDK store keeps: above it nothing is cloned for the store (videos go up to the receive cap).
pub(crate) const MEDIA_STORE_MAX_FILE: usize = 20 * 1024 * 1024;

#[derive(Clone, Default)]
struct Receiving {
    bytes: matrix_sdk::SharedObservable<matrix_sdk::TransmissionProgress>,
    /// The size the sender declared; 0 = not said.
    declared: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

tokio::task_local! {
    static RECEIVING: Receiving;
}

/// Runs `read` (a `download_png` of an original), telling `report` the bytes received and the declared size as they change.
pub(crate) async fn reporting<T>(read: impl std::future::Future<Output = T>, mut report: impl FnMut(u64, Option<u64>)) -> T {
    let receiving = Receiving::default();
    let mut read = std::pin::pin!(RECEIVING.scope(receiving.clone(), read));
    let mut sent = 0;
    loop {
        if let Ok(done) = tokio::time::timeout(Duration::from_millis(20), &mut read).await {
            return done;
        }
        let now = receiving.bytes.get().current as u64;
        if now != sent {
            sent = now;
            let declared = receiving.declared.load(std::sync::atomic::Ordering::Relaxed);
            report(now, Some(declared).filter(|size| *size > 0));
        }
    }
}

/// The stored copy of `request`, if it is an image within `cap`.
pub(crate) async fn stored_image(client: &matrix_sdk::Client, request: &matrix_sdk::media::MediaRequestParameters, cap: usize) -> Option<Vec<u8>> {
    let stored = async { client.media_store().lock().await.ok()?.get_media_content(request).await.ok()? };
    crate::media_cache::read(stored).await.filter(|hit| hit.len() <= cap && sniff(hit).is_some())
}

/// Disk-then-network read through the SDK media store (sealed at rest, retention in `persistence.rs`).
/// Like `Media::get_media_content(use_cache=true)` but the network leg keeps the receive-time cap of `config`.
/// A store error never fails the download: it only means a miss.
/// The store key is `mxc + format`, shared by `Plain(X)` and `Encrypted(X)`: only image bytes go in, and a hit that is
/// not an image (or is over `cap`) is a miss, so a hostile plain event naming an encrypted MXC cannot plant ciphertext.
pub(crate) async fn fetch_cached(
    client: &matrix_sdk::Client,
    request: &matrix_sdk::media::MediaRequestParameters,
    config: matrix_sdk::config::RequestConfig,
    cap: usize,
) -> matrix_sdk::Result<Vec<u8>> {
    let since = crate::media_cache::clears();
    if let Some(hit) = stored_image(client, request, cap).await {
        return Ok(hit);
    }
    let bytes = matrix_sdk::media::DefaultMediaFetcher
        .fetch_media_content_with_config(client, request, config, RECEIVING.try_with(|r| r.bytes.clone()).ok())
        .await?;
    if bytes.len() <= MEDIA_STORE_MAX_FILE && sniff(&bytes).is_some() {
        crate::media_cache::keep(client, request, bytes.clone(), since).await;
    }
    Ok(bytes)
}

impl AccountSession {
    /// Fetch only the thumbnail of an exact scoped video event. SDK decryption
    /// and image decoding stay in memory; image bytes go through the sealed media store (`fetch_cached`).
    /// A video without a thumbnail returns `None`, never its original MP4.
    pub async fn download_video_thumbnail(
        &self,
        tag: &RequestTag,
        event: &EventId,
    ) -> Result<Option<DownloadedPng>, MediaError> {
        download_video_thumbnail(
            self.client.as_ref().ok_or(MediaError::LoggedOut)?,
            self.account_id,
            tag,
            event,
        )
        .await
    }

    pub async fn download_png(
        &self,
        tag: &RequestTag,
        event: &EventId,
        original: bool,
    ) -> Result<DownloadedPng, MediaError> {
        download_png(
            self.client.as_ref().ok_or(MediaError::LoggedOut)?,
            self.account_id,
            tag,
            event,
            original,
            true,
            &mut None,
        )
        .await
    }
    pub async fn send_png(
        &self,
        scope: &RoomScope,
        transaction: &TransactionId,
        data: Vec<u8>,
    ) -> Result<EventId, MediaError> {
        send_png(
            self.client.as_ref().ok_or(MediaError::LoggedOut)?,
            self.account_id,
            scope,
            transaction,
            data,
        )
        .await
    }
}

// The free functions also serve the session-owned backend worker.

/// Fetch only the thumbnail of an exact scoped video event. SDK decryption
/// and image decoding stay in memory; bytes persist only in the SDK media store (sealed with the store passphrase).
/// A video without a thumbnail returns `None`, never its original MP4.
pub(crate) async fn download_video_thumbnail(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    tag: &RequestTag,
    event: &EventId,
) -> Result<Option<DownloadedPng>, MediaError> {
    use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
    use matrix_sdk::ruma::events::room::message::{MessageType, RoomMessageEventContent};

    if tag.scope().account_id != account {
        return Err(MediaError::InvalidScope);
    }
    let room_id = matrix_sdk::ruma::RoomId::parse(tag.scope().room_id.as_str())
        .map_err(|_| MediaError::InvalidScope)?;
    let event_id =
        matrix_sdk::ruma::EventId::parse(event.as_str()).map_err(|_| MediaError::InvalidScope)?;
    let room = client
        .get_room(&room_id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(MediaError::InvalidScope)?;
    cancellable(client, tag, async {
        let event = local_or_fetch_event(&room, &event_id).await.map_err(fetch_error)?;
        if redacted(event.raw()) {
            return Err(MediaError::NotFound);
        }
        let content = event
            .raw()
            .get_field::<RoomMessageEventContent>("content")
            .map_err(|_| MediaError::UnsupportedType)?
            .ok_or(MediaError::UnsupportedType)?;
        let MessageType::Video(video) = content.msgtype else {
            return Err(MediaError::UnsupportedType);
        };
        let Some(source) = video.info.and_then(|info| info.thumbnail_source) else {
            return Ok(None);
        };
        // shortcut: server events use remote MXC URIs; revisit for local send-queue previews.
        let request = MediaRequestParameters {
            source,
            format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(
                crate::media::preview_limit().0.into(),
                crate::media::preview_limit().1.into(),
            )),
        };
        let config = client
            .request_config()
            .timeout(Some(Duration::MAX))
            .max_response_size(Some(VIDEO_THUMBNAIL_MAX_BYTES));
        let bytes = fetch_cached(client, &request, config, VIDEO_THUMBNAIL_MAX_BYTES)
            .await
            .map_err(fetch_error)?;
        let mime = mime_of(&bytes).ok_or(MediaError::UnsupportedType)?;
        let preview = decode_preview(bytes.clone(), mime, tag).await?;
        Ok(Some(DownloadedPng {
            bytes,
            preview,
            variant: MediaVariant::Thumbnail,
        }))
    })
    .await
}

/// What a video's bubble shows: the server's thumbnail, else the first frame of the file the app already holds in
/// memory (`frame` returns it as PNG; the system decodes the video), else nothing and the tile stays. Never the MP4 as a picture.
pub(crate) async fn video_poster(
    server: Option<DownloadedPng>,
    file: Option<Vec<u8>>,
    frame: impl FnOnce(&[u8]) -> Option<Vec<u8>> + Send + 'static,
    tag: &RequestTag,
) -> Result<DownloadedPng, MediaError> {
    if let Some(server) = server {
        return Ok(server);
    }
    let file = file.ok_or(MediaError::UnsupportedType)?;
    let bytes = tokio::task::spawn_blocking(move || frame(&file))
        .await
        .ok()
        .flatten()
        .ok_or(MediaError::UnsupportedType)?;
    let preview = decode_preview(bytes.clone(), "image/png", tag).await?;
    Ok(DownloadedPng { bytes, preview, variant: MediaVariant::Thumbnail })
}

/// The sender's own thumbnail (plain `thumbnail_url` or encrypted `thumbnail_file`) of an image/file message, if any.
fn image_thumbnail_source<T>(
    raw: &matrix_sdk::ruma::serde::Raw<T>,
) -> Option<matrix_sdk::ruma::events::room::MediaSource> {
    use matrix_sdk::ruma::events::room::message::{MessageType, RoomMessageEventContent};
    match raw.get_field::<RoomMessageEventContent>("content").ok()??.msgtype {
        MessageType::Image(image) => image.info?.thumbnail_source,
        MessageType::File(file) => file.info?.thumbnail_source,
        _ => None,
    }
}

/// Mime and source of an `m.image` message or an `m.sticker` (spec v1.19: plain `url`; an
/// encrypted `file` is only what the SDK reads back from other clients).
fn image_source<T>(
    raw: &matrix_sdk::ruma::serde::Raw<T>,
) -> Result<(String, matrix_sdk::ruma::events::room::MediaSource), MediaError> {
    use matrix_sdk::ruma::events::{
        room::{MediaSource, message::{MessageType, RoomMessageEventContent}},
        sticker::{StickerEventContent, StickerMediaSource},
    };
    let (mime, source) = if raw.get_field::<String>("type").ok().flatten().as_deref() == Some("m.sticker") {
        let sticker = raw
            .get_field::<StickerEventContent>("content")
            .map_err(|_| MediaError::UnsupportedType)?
            .ok_or(MediaError::UnsupportedType)?;
        let source = match sticker.source {
            StickerMediaSource::Plain(uri) => MediaSource::Plain(uri),
            StickerMediaSource::Encrypted(file) => MediaSource::Encrypted(file),
            _ => return Err(MediaError::UnsupportedType),
        };
        (sticker.info.mimetype, source)
    } else {
        let content = raw
            .get_field::<RoomMessageEventContent>("content")
            .map_err(|_| MediaError::UnsupportedType)?
            .ok_or(MediaError::UnsupportedType)?;
        match content.msgtype {
            MessageType::Image(image) => (svg_by_name(image.filename(), image.info.as_ref().and_then(|i| i.mimetype.clone())), image.source),
            // A file sent as a picture (another client): same pipeline, its MIME must be one we decode.
            MessageType::File(file) => (svg_by_name(file.filename(), file.info.as_ref().and_then(|i| i.mimetype.clone())), file.source),
            // A video marked as a GIF is shown as a moving picture.
            MessageType::Video(video) if raw.get_field::<serde_json::Value>("content").ok().flatten().is_some_and(|c| crate::clip::is_marked(&c)) => {
                (video.info.and_then(|i| i.mimetype).or_else(|| Some("video/mp4".to_owned())), video.source)
            }
            _ => return Err(MediaError::UnsupportedType),
        }
    };
    Ok((mime.ok_or(MediaError::UnsupportedType)?, source))
}

/// Read an exact scoped server event, never an arbitrary caller URL. Media
/// uses authenticated HTTPS on this session's homeserver with no redirects.
pub(crate) async fn download_png(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    tag: &RequestTag,
    event: &EventId,
    original: bool,
    original_allowed: bool,
    // What the original's bytes are, filled as soon as they are here: kept when they then fail to decode.
    seen: &mut Option<crate::media::MediaFormat>,
) -> Result<DownloadedPng, MediaError> {
    if tag.scope().account_id != account {
        return Err(MediaError::InvalidScope);
    }
    let room_id = matrix_sdk::ruma::RoomId::parse(tag.scope().room_id.as_str())
        .map_err(|_| MediaError::InvalidScope)?;
    let event_id =
        matrix_sdk::ruma::EventId::parse(event.as_str()).map_err(|_| MediaError::InvalidScope)?;
    let room = client
        .get_room(&room_id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(MediaError::InvalidScope)?;
    let began = std::time::Instant::now();
    matrix_domain::vtrace!("engine download start id={} original={}", event_id, original);
    let svg_started = std::sync::atomic::AtomicBool::new(false);
    let result = cancellable(client, tag, async {
        let event = local_or_fetch_event(&room, &event_id).await.map_err(fetch_error);
        matrix_domain::vtrace!("engine event loaded id={} ok={} after_ms={}", event_id, event.is_ok(), began.elapsed().as_millis());
        let event = event?;
        if redacted(event.raw()) {
            return Err(MediaError::NotFound);
        }
        let (mime, source) = image_source(event.raw())?;
        let video = crate::clip::is_video_mime(Some(&mime));
        if mime != SVG_MIME && !video {
            format_for_mime(&mime).ok_or(MediaError::UnsupportedType)?;
        }
        let (uri, encrypted_file) = match source {
            matrix_sdk::ruma::events::room::MediaSource::Plain(uri) => (uri, None),
            matrix_sdk::ruma::events::room::MediaSource::Encrypted(file) => {
                (file.url.clone(), Some(file))
            }
        };
        // A server thumbnail of a GIF/WebP/APNG is a still: when the original may be read, go for it, capped while
        // received. Otherwise (over the download limit or the user's settings) the still thumbnail is what is shown.
        let may_move = if event.raw().get_field::<String>("type").ok().flatten().as_deref() == Some("m.sticker") {
            crate::history::sticker_can_animate(Some(&mime))
        } else {
            crate::history::can_animate(Some(&mime))
        };
        // A server cannot thumbnail an SVG either: it is fetched whole (same automatic-download rule) and rasterised here.
        let may_move = may_move || video;
        let animated = mime == SVG_MIME || (may_move && original_allowed);
        if may_move && !original && !original_allowed {
            tracing::warn!(target: "matrix_engine::room_sync", %event_id, "original not downloaded (limit or settings): shown still");
        }
        // A thumbnail read that failed in passing (network, 429, 5xx) must stay retryable if nothing else can be read.
        let mut passing = false;
        if !original && encrypted_file.is_none() && !animated {
            // Server thumbnail first; any miss (404, over the cap, not an image) falls back to the original.
            let request = matrix_sdk::media::MediaRequestParameters {
                source: matrix_sdk::ruma::events::room::MediaSource::Plain(uri.clone()),
                format: matrix_sdk::media::MediaFormat::Thumbnail(
                    matrix_sdk::media::MediaThumbnailSettings::new(crate::media::preview_limit().0.into(), crate::media::preview_limit().1.into()),
                ),
            };
            let config = client
                .request_config()
                .timeout(Some(Duration::MAX))
                .max_response_size(Some(THUMBNAIL_MAX_BYTES));
            let got = fetch_cached(client, &request, config, THUMBNAIL_MAX_BYTES).await;
            passing = got.as_ref().is_err_and(passing_fault);
            if let Ok(bytes) = got
                && let Some(thumb_mime) = mime_of(&bytes)
                && let Ok(preview) = decode_preview(bytes.clone(), thumb_mime, tag).await
            {
                return Ok(DownloadedPng {
                    bytes,
                    preview,
                    variant: MediaVariant::Thumbnail,
                });
            }
        }
        // Encrypted room: the sender's own (encrypted) thumbnail first, in memory; any miss falls back to the original.
        // Not for a bigger preview when the original may be read: a sender's thumbnail is usually 320x240 and would stay small.
        if !original
            && encrypted_file.is_some()
            && !animated
            && !(original_allowed && crate::media::preview_limit() != THUMB_SIZE)
            && let Some(source) = image_thumbnail_source(event.raw())
        {
            let request = matrix_sdk::media::MediaRequestParameters {
                source,
                format: matrix_sdk::media::MediaFormat::File,
            };
            let config = client
                .request_config()
                .timeout(Some(Duration::MAX))
                .max_response_size(Some(THUMBNAIL_MAX_BYTES));
            let got = fetch_cached(client, &request, config, THUMBNAIL_MAX_BYTES).await;
            passing = got.as_ref().is_err_and(passing_fault);
            if let Ok(bytes) = got
                && let Some(thumb_mime) = mime_of(&bytes)
                && let Ok(preview) = decode_preview(bytes.clone(), thumb_mime, tag).await
            {
                return Ok(DownloadedPng { bytes, preview, variant: MediaVariant::Thumbnail });
            }
        }
        if !original && !original_allowed {
            return Err(if passing { MediaError::Failed } else { MediaError::InvalidImage });
        }
        let declared = event.raw().get_field::<serde_json::Value>("content").ok().flatten()
            .and_then(|content| content.get("info")?.get("size")?.as_u64());
        let _ = RECEIVING.try_with(|r| r.declared.store(declared.unwrap_or(0), std::sync::atomic::Ordering::Relaxed));
        // A thumbnail miss must not bypass the automatic original's declared-size cap.
        if !original && declared.is_some_and(|size| size > MAX_MEDIA_BYTES as u64) {
            return Err(MediaError::TooLarge);
        }
        // The SDK fetches the original (File format) and decrypts encrypted media in memory.
        let request = matrix_sdk::media::MediaRequestParameters {
            source: if let Some(file) = encrypted_file {
                matrix_sdk::ruma::events::room::MediaSource::Encrypted(file)
            } else {
                matrix_sdk::ruma::events::room::MediaSource::Plain(uri)
            },
            format: matrix_sdk::media::MediaFormat::File,
        };
        // An SVG above what the rasteriser takes is useless: stop receiving there.
        let cap = if mime == SVG_MIME { crate::svg_raster::MAX_INPUT_BYTES } else { MAX_MEDIA_BYTES };
        let config = client
            .request_config()
            .timeout(Some(Duration::MAX))
            .max_response_size(Some(cap));
        let bytes = fetch_cached(client, &request, config, cap)
            .await
            .map_err(fetch_error);
        matrix_domain::vtrace!("engine bytes loaded id={} ok={} after_ms={}", event_id, bytes.is_ok(), began.elapsed().as_millis());
        let bytes = bytes?;
        if original {
            *seen = Some(crate::media_format::describe(std::io::Cursor::new(&bytes)));
        }
        let limit = if original {
            (LARGE_VIEW_SIDE, LARGE_VIEW_SIDE)
        } else {
            crate::media::preview_limit()
        };
        let preview = if mime == SVG_MIME {
            decode_svg(bytes.clone(), tag, limit, Some(&svg_started)).await?
        } else {
            // The bytes win over the declared MIME, which senders get wrong: a read from memory already goes by them.
            let mime = sniff(&bytes).unwrap_or(&mime);
            decode_inner(bytes.clone(), mime, tag, limit, if original { Frames::Beside } else { Frames::Instead }).await?
        };
        Ok(DownloadedPng {
            bytes,
            preview,
            variant: MediaVariant::Original,
        })
    })
    .await;
    svg_deadline_is_final(result, svg_started.load(std::sync::atomic::Ordering::Relaxed))
}

/// The live view retries a Deadline: once the raster has started it is the slow part and would only repeat. Waiting for the slot is not that.
fn svg_deadline_is_final<T>(result: Result<T, MediaError>, raster_started: bool) -> Result<T, MediaError> {
    match result {
        Err(MediaError::Deadline) if raster_started => Err(MediaError::InvalidImage),
        result => result,
    }
}

/// Explicit attachment write. A deadline may leave an orphan upload or an ACK
/// not yet observed; caller must retain transaction identity for safe retry.
/// Filename is fixed: no personal path or untrusted executable is transmitted.
pub(crate) async fn send_png(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &RoomScope,
    transaction: &TransactionId,
    data: Vec<u8>,
) -> Result<EventId, MediaError> {
    if scope.account_id != account {
        return Err(MediaError::InvalidScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str())
        .map_err(|_| MediaError::InvalidScope)?;
    let room = client
        .get_room(&id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(MediaError::InvalidScope)?;
    if transaction.as_str().is_empty() || transaction.as_str().len() > 256 {
        return Err(MediaError::InvalidScope);
    }
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut requests = crate::ViewRequests::new();
        let tag = requests
            .start(scope.clone())
            .map_err(|_| MediaError::Failed)?;
        decode_png(data.clone(), "image/png", &tag).await?;
        let mime = "image/png"
            .parse()
            .map_err(|_| MediaError::UnsupportedType)?;
        let config = matrix_sdk_ui::timeline::AttachmentConfig {
            txn_id: Some(transaction.as_str().into()),
            ..Default::default()
        };
        let timeline = matrix_sdk_ui::timeline::RoomExt::timeline(&room)
            .await
            .map_err(|_| MediaError::Failed)?;
        crate::sending::queue_attachment_waiting(client, &room, &timeline, ("image.png".into(), data), mime, config, None)
            .await
            .map_err(|_| MediaError::Failed)
    })
    .await
    .map_err(|_| MediaError::Deadline)?
}

pub use crate::media::{DownloadedPng, MAX_MEDIA_BYTES, MediaError, MediaVariant, Preview};

/// MIME type of already-downloaded bytes (cache hits keep no metadata).
pub(crate) fn mime_of(bytes: &[u8]) -> Option<&'static str> {
    #[cfg(test)]
    let _ = VIDEO_DECODE_ENTRIES
        .try_with(|entries| entries.set((entries.get().0 + 1, entries.get().1)));
    sniff(bytes)
}

/// The pixels of an AVIF, which `image` cannot decode, up to `max_pixels`; `None` for anything else or a broken one.
pub fn avif_picture(data: &[u8], max_pixels: u64) -> Option<image::RgbaImage> {
    if sniff(data) != Some("image/avif") {
        return None;
    }
    let (w, h) = crate::avif::dimensions(data).ok()?;
    (u64::from(w) * u64::from(h) <= max_pixels).then(|| crate::avif::decode(data).ok()).flatten()
}

/// `mime_of` without the test probe (the cache check must not count as a sniff).
pub(crate) fn sniff(bytes: &[u8]) -> Option<&'static str> {
    // `image` only knows the magic with a few fixed `ftyp` sizes.
    if bytes.get(4..12) == Some(b"ftypavif") {
        return Some("image/avif");
    }
    match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => Some("image/png"),
        image::ImageFormat::Jpeg => Some("image/jpeg"),
        image::ImageFormat::WebP => Some("image/webp"),
        image::ImageFormat::Gif => Some("image/gif"),
        _ => None,
    }
}

/// Whether the decoder knows `mime`: what decides that a file is shown as a picture.
pub(crate) fn decodable_mime(mime: &str) -> bool {
    format_for_mime(mime).is_some() || mime == SVG_MIME
}

pub(crate) const SVG_MIME: &str = "image/svg+xml";

/// The MIME to decode with: an SVG is told by its name even when the sender gave no MIME or a generic one.
/// A MIME the decoder knows wins over the name (a PNG called x.svg is a PNG).
pub(crate) fn svg_by_name(name: &str, mime: Option<String>) -> Option<String> {
    if name.to_ascii_lowercase().ends_with(".svg") && !mime.as_deref().is_some_and(|m| format_for_mime(m).is_some()) { Some(SVG_MIME.into()) } else { mime }
}

/// `mime_of` that also knows an SVG (cached bytes keep no metadata): text starting with `<` and holding `<svg` early on.
pub(crate) fn mime_or_svg(bytes: &[u8]) -> Option<&'static str> {
    if crate::clip::is_clip(bytes) && sniff(bytes).is_none() {
        return Some("video/mp4"); // a GIF that is a video
    }
    mime_of(bytes).or_else(|| {
        let head = &bytes[..bytes.len().min(64 * 1024)];
        let head = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(head).trim_ascii_start();
        (head.first() == Some(&b'<') && head.windows(4).any(|w| w == b"<svg")).then_some(SVG_MIME)
    })
}

/// One SVG raster at a time: resvg cannot be interrupted, only its process can be killed (`svg_sandbox`).
static SVG_SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
const SVG_DEADLINE: Duration = Duration::from_secs(8);

/// Rasterises an SVG in a child process (desktop; no preview on iOS and Android): bubble-sized unless the large view asked for more than the bubble limit.
/// Waiting for the slot too long is `Failed` (worth a retry); a raster over the deadline is `InvalidImage` (never retried).
async fn decode_svg(data: Vec<u8>, tag: &RequestTag, limit: (u32, u32), started: Option<&std::sync::atomic::AtomicBool>) -> Result<Preview, MediaError> {
    use crate::svg_raster::{BUBBLE_SIDE, VIEWER_SIDE};
    // No separate process there, so no preview: a received SVG is never drawn inside the app.
    if cfg!(any(target_os = "ios", target_os = "android")) {
        return Err(MediaError::InvalidImage);
    }
    let tag = tag.clone();
    let side = if limit.0.max(limit.1) > BUBBLE_SIDE { VIEWER_SIDE } else { BUBBLE_SIDE };
    let permit = tokio::time::timeout(SVG_DEADLINE, SVG_SLOT.acquire())
        .await
        .map_err(|_| MediaError::Failed)?
        .map_err(|_| MediaError::Failed)?;
    if let Some(started) = started {
        started.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let raster = tokio::task::spawn_blocking(move || {
        let _permit = permit; // held until the thread really ends, even after the deadline
        if tag.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        let image = crate::svg_sandbox::render(data, side)?;
        if tag.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        Ok(Preview {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
            anim: None,
            #[cfg(test)]
            decoded_on: std::thread::current().id(),
        })
    });
    tokio::time::timeout(SVG_DEADLINE, raster)
        .await
        .map_err(|_| MediaError::InvalidImage)?
        .map_err(|_| MediaError::Failed)?
}

fn format_for_mime(mime: &str) -> Option<image::ImageFormat> {
    match mime {
        "image/png" | "image/apng" => Some(image::ImageFormat::Png),
        "image/jpeg" => Some(image::ImageFormat::Jpeg),
        "image/webp" => Some(image::ImageFormat::WebP),
        "image/gif" => Some(image::ImageFormat::Gif),
        // Decoded by `crate::avif`, not by `image`.
        "image/avif" => Some(image::ImageFormat::Avif),
        _ => None,
    }
}

/// Largest side of the picture handed to the large view (keeps the GPU texture bounded).
pub const LARGE_VIEW_SIDE: u32 = 4096;

/// Decodes a PNG, JPEG, WebP, AVIF or static GIF into a bounded bubble preview.
pub async fn decode_png(
    data: Vec<u8>,
    mime: &str,
    tag: &RequestTag,
) -> Result<Preview, MediaError> {
    decode_inner(data, mime, tag, (320, 240), Frames::Instead).await
}

/// A chat thumbnail: decoded within the box of the chosen preview size.
pub(crate) async fn decode_preview(data: Vec<u8>, mime: &str, tag: &RequestTag) -> Result<Preview, MediaError> {
    decode_inner(data, mime, tag, crate::media::preview_limit(), Frames::Instead).await
}

/// Same decode, downscaled only when larger than `limit` (width, height).
pub async fn decode_within(
    data: Vec<u8>,
    mime: &str,
    tag: &RequestTag,
    limit: (u32, u32),
) -> Result<Preview, MediaError> {
    decode_inner(data, mime, tag, limit, Frames::No).await
}

/// The large view's read: the still at its own size (what «Copy» and the sticker editor use) and, for a moving picture,
/// the same frames as the bubble beside it.
pub(crate) async fn decode_original(data: Vec<u8>, mime: &str, tag: &RequestTag) -> Result<Preview, MediaError> {
    decode_inner(data, mime, tag, (LARGE_VIEW_SIDE, LARGE_VIEW_SIDE), Frames::Beside).await
}

/// What to do with the frames of a GIF/WebP/APNG within the `anim` limits.
#[derive(Clone, Copy, PartialEq)]
enum Frames {
    No,
    /// The preview is the frames' size and first picture.
    Instead,
    /// The preview stays the still; the frames ride along.
    Beside,
}

async fn decode_inner(
    data: Vec<u8>,
    mime: &str,
    tag: &RequestTag,
    limit: (u32, u32),
    frames: Frames,
) -> Result<Preview, MediaError> {
    #[cfg(test)]
    let _ = VIDEO_DECODE_ENTRIES
        .try_with(|entries| entries.set((entries.get().0, entries.get().1 + 1)));
    if tag.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    if mime == SVG_MIME {
        return decode_svg(data, tag, limit, None).await;
    }
    // Only when asked for as a video: a poster decoder that hands back its MP4 is no picture.
    if crate::clip::is_video_mime(Some(mime)) && crate::clip::is_clip(&data) {
        let tag = tag.clone();
        return tokio::task::spawn_blocking(move || {
            if tag.is_cancelled() {
                return Err(MediaError::Cancelled);
            }
            let anim = crate::clip::frames(&data).ok_or(MediaError::InvalidImage)?;
            Ok(Preview {
                width: anim.width,
                height: anim.height,
                rgba: anim.rgba[0].clone(),
                anim: Some(anim),
                #[cfg(test)]
                decoded_on: std::thread::current().id(),
            })
        })
        .await
        .map_err(|_| MediaError::Failed)?;
    }
    let tag = tag.clone();
    let format = format_for_mime(mime).ok_or(MediaError::UnsupportedType)?;
    if data.len() > MAX_MEDIA_BYTES {
        return Err(MediaError::TooLarge);
    }
    tokio::task::spawn_blocking(move || {
        if tag.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        let reader = || {
            let mut reader = image::ImageReader::with_format(std::io::Cursor::new(&data), format);
            let mut limits = image::Limits::default();
            limits.max_image_width = None;
            limits.max_image_height = None;
            limits.max_alloc = Some(512 * 1024 * 1024);
            reader.limits(limits);
            reader
        };
        let avif = format == image::ImageFormat::Avif;
        let (w, h) = if avif {
            crate::avif::dimensions(&data)?
        } else {
            reader().into_dimensions().map_err(|_| MediaError::InvalidImage)?
        };
        if u64::from(w) * u64::from(h) > crate::media::MAX_IMAGE_PIXELS {
            return Err(MediaError::TooLarge);
        }
        if frames == Frames::Instead && let Some(anim) = crate::anim::decode(&data) {
            return Ok(Preview {
                width: anim.width,
                height: anim.height,
                rgba: anim.rgba[0].clone(),
                anim: Some(anim),
                #[cfg(test)]
                decoded_on: std::thread::current().id(),
            });
        }
        let image = if avif { crate::avif::decode(&data)?.into() } else { reader().decode().map_err(|_| MediaError::InvalidImage)? };
        let image = if image.width() > limit.0 || image.height() > limit.1 {
            image.thumbnail(limit.0, limit.1)
        } else {
            image
        };
        let image = image.into_rgba8();
        if tag.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        let anim = (frames == Frames::Beside).then(|| crate::anim::decode(&data)).flatten();
        Ok(Preview {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
            anim,
            #[cfg(test)]
            decoded_on: std::thread::current().id(),
        })
    })
    .await
    .map_err(|_| MediaError::Failed)?
}

#[cfg(test)]
mod svg_slot_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;

    fn tag() -> (crate::ViewRequests, RequestTag) {
        let scope = RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!svg:fixture") };
        let mut views = crate::ViewRequests::new(); // dropping it would cancel the tag
        let tag = views.start(scope).unwrap();
        (views, tag)
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_for_a_busy_slot_fails_without_marking_the_raster_started() {
        let _busy = SVG_SLOT.acquire().await.unwrap();
        let tag = tag();
        let started = AtomicBool::new(false);
        let r = decode_svg(SVG.to_vec(), &tag.1, (320, 240), Some(&started)).await;
        assert!(matches!(r, Err(MediaError::Failed)));
        assert!(!started.load(Relaxed));
        // so the 15 s deadline that follows is a retry, not a verdict
        assert!(matches!(svg_deadline_is_final::<()>(Err(MediaError::Deadline), false), Err(MediaError::Deadline)));
    }

    #[tokio::test]
    async fn a_free_slot_marks_the_raster_started_and_a_deadline_then_is_final() {
        let tag = tag();
        let started = AtomicBool::new(false);
        let p = decode_svg(SVG.to_vec(), &tag.1, (320, 240), Some(&started)).await.unwrap();
        assert_eq!((p.width, p.height), (512, 512));
        assert!(started.load(Relaxed));
        assert!(matches!(svg_deadline_is_final::<()>(Err(MediaError::Deadline), true), Err(MediaError::InvalidImage)));
    }
}

#[cfg(test)]
mod image_source_tests {
    use super::{image_source, image_thumbnail_source};
    use matrix_sdk::ruma::{events::room::MediaSource, serde::Raw};

    fn raw(json: &str) -> Raw<serde_json::Value> {
        Raw::from_json_string(json.to_owned()).unwrap()
    }

    #[test]
    fn sticker_with_plain_url_gives_mime_and_source() {
        let (mime, source) = image_source(&raw(
            r#"{"type":"m.sticker","content":{"body":"ciao","info":{"mimetype":"image/webp"},"url":"mxc://x/abc"}}"#,
        ))
        .unwrap();
        assert_eq!(mime, "image/webp");
        assert!(matches!(source, MediaSource::Plain(u) if u == "mxc://x/abc"));
    }

    #[test]
    fn sender_thumbnail_source_plain_or_encrypted_or_absent() {
        let plain = r#"{"type":"m.room.message","content":{"msgtype":"m.image","body":"a","info":{"mimetype":"image/png","thumbnail_url":"mxc://x/t"},"url":"mxc://x/a"}}"#;
        assert!(matches!(image_thumbnail_source(&raw(plain)), Some(MediaSource::Plain(u)) if u == "mxc://x/t"));
        let enc = r#"{"type":"m.room.message","content":{"msgtype":"m.image","body":"a","info":{"mimetype":"image/png","thumbnail_file":{"url":"mxc://x/t","key":{"kty":"oct","key_ops":["encrypt","decrypt"],"alg":"A256CTR","k":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","ext":true},"iv":"AAAAAAAAAAAAAAAAAAAAAA","hashes":{"sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},"v":"v2"}},"file":{"url":"mxc://x/a","key":{"kty":"oct","key_ops":["encrypt","decrypt"],"alg":"A256CTR","k":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","ext":true},"iv":"AAAAAAAAAAAAAAAAAAAAAA","hashes":{"sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},"v":"v2"}}}"#;
        assert!(matches!(image_thumbnail_source(&raw(enc)), Some(MediaSource::Encrypted(_))));
        let none = r#"{"type":"m.room.message","content":{"msgtype":"m.image","body":"a","info":{"mimetype":"image/png"},"url":"mxc://x/a"}}"#;
        assert!(image_thumbnail_source(&raw(none)).is_none());
    }

    #[test]
    fn svg_is_told_by_mime_or_by_file_name_and_the_sticker_keeps_its_mime() {
        let file = |name: &str, info: &str| format!(r#"{{"type":"m.room.message","content":{{"msgtype":"m.file","body":"{name}","filename":"{name}","info":{info},"url":"mxc://x/a"}}}}"#);
        assert_eq!(image_source(&raw(&file("Logo La bottega della vespa.svg", "{}"))).unwrap().0, "image/svg+xml");
        assert_eq!(image_source(&raw(&file("a.SVG", r#"{"mimetype":"application/octet-stream"}"#))).unwrap().0, "image/svg+xml");
        assert_eq!(image_source(&raw(&file("a.bin", r#"{"mimetype":"image/svg+xml"}"#))).unwrap().0, "image/svg+xml");
        assert_eq!(image_source(&raw(&file("x.svg", r#"{"mimetype":"image/png"}"#))).unwrap().0, "image/png");
        assert!(image_source(&raw(&file("a.bin", "{}"))).is_err());
        let image = r#"{"type":"m.room.message","content":{"msgtype":"m.image","body":"logo","info":{"mimetype":"image/svg+xml"},"url":"mxc://x/a"}}"#;
        assert_eq!(image_source(&raw(image)).unwrap().0, "image/svg+xml");
    }

    #[test]
    fn cached_bytes_are_recognised_as_svg_only_when_they_look_like_one() {
        use super::mime_or_svg;
        assert_eq!(mime_or_svg(b"\xEF\xBB\xBF \n<?xml version='1.0'?><svg/>"), Some("image/svg+xml"));
        assert_eq!(mime_or_svg(b"<svg xmlns='x'/>"), Some("image/svg+xml"));
        assert_eq!(mime_or_svg(b"<html><body>no</body></html>"), None);
        assert_eq!(mime_or_svg(b"hello <svg"), None);
        assert_eq!(mime_or_svg(format!("<!-- {} --><svg/>", "x".repeat(5000)).as_bytes()), Some("image/svg+xml"));
        assert_eq!(mime_or_svg(b""), None);
    }

    #[test]
    fn image_message_still_works_and_other_types_are_refused() {
        let image = r#"{"type":"m.room.message","content":{"msgtype":"m.image","body":"a.png","info":{"mimetype":"image/png"},"url":"mxc://x/a"}}"#;
        assert_eq!(image_source(&raw(image)).unwrap().0, "image/png");
        let text = r#"{"type":"m.room.message","content":{"msgtype":"m.text","body":"x"}}"#;
        assert!(image_source(&raw(text)).is_err());
        let no_mime = r#"{"type":"m.sticker","content":{"body":"x","info":{},"url":"mxc://x/abc"}}"#;
        assert!(image_source(&raw(no_mime)).is_err());
    }
}

#[cfg(test)]
mod throttle_tests {
    use super::*;

    /// The 15 s deadline of a thumbnail does not run while the server makes us wait.
    #[tokio::test]
    async fn a_429_pause_does_not_consume_the_download_deadline() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 4096]).await;
            let _ = stream.write_all(b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
        });
        let client = matrix_sdk::Client::builder()
            .homeserver_url(format!("http://{address}"))
            .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .request_config(matrix_sdk::config::RequestConfig::new().retry_limit(0))
            .build()
            .await
            .unwrap();
        // The refusal pauses the server; the resend finds the listener gone, which does not matter here.
        let _ = client.send(matrix_sdk::ruma::api::client::discovery::get_supported_versions::Request::new()).await;
        assert!(client.is_throttled());
        let mut requests = crate::ViewRequests::new();
        let scope = matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:fixture.invalid") };
        let tag = requests.start(scope).unwrap();
        // Longer than the deadline: only the pause and its recovery keep it alive.
        let slow = async {
            tokio::time::sleep(Duration::from_secs(16)).await;
            Ok(())
        };
        assert!(cancellable(&client, &tag, slow).await.is_ok());
    }
}

#[cfg(test)]
mod reporting_tests {
    #[tokio::test]
    async fn an_original_says_how_many_of_its_declared_bytes_are_here() {
        let mut seen = Vec::new();
        let done = super::reporting(
            async {
                super::RECEIVING.with(|r| {
                    r.declared.store(10, std::sync::atomic::Ordering::Relaxed);
                    r.bytes.set(matrix_sdk::TransmissionProgress { current: 4, total: 10 });
                });
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                7
            },
            |now, total| seen.push((now, total)),
        )
        .await;
        assert_eq!((done, seen), (7, vec![(4, Some(10))]));
    }
}
