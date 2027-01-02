//! Sticker packs (spec v1.19 `m.room.image_pack` + `m.image_pack.rooms`) and the `m.sticker` content (sent by `outbox`).
//! A sticker is sent with only the pack's plain `url` (no re-upload, no `file`), also in encrypted
//! rooms: Megolm encrypts the event, the pack media is public on the homeserver by spec.
//! Every pack of the user's own lives in a private room of its own, listed in the account data `chat.gnobbi.pack_rooms`
//! so the room list hides it on every device (the old shared «library» room stays readable and hidden);
//! every pack shown is one enabled in `m.image_pack.rooms`, so other clients using the stable names see the same.
// shortcut: packs enabled by the account (`m.image_pack.rooms`) plus those of the current room already in the store (sliding sync does
// not sync custom state, so a room's own pack shows only once enabled); packs of parent spaces are a later card.
#[cfg(feature = "sdk")]
use crate::operations::OperationError;

/// Side of the square picture uploaded, the size the encoder aims at and the one never exceeded.
pub const SIDE: u32 = 512;
pub const SOFT_BYTES: usize = 512 << 10;
pub const MAX_BYTES: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sticker {
    pub shortcode: String,
    pub body: String,
    pub url: String,
    pub mimetype: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub size: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StickerPack {
    /// `<room id>/<state key>`.
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
    /// The account may change the pack (it can send the state event).
    pub own: bool,
    /// Listed in `m.image_pack.rooms`.
    pub enabled: bool,
    pub stickers: Vec<Sticker>,
    /// `None`: cannot be shared (not the account's own, or in a room that holds other packs); `Some(on)`: anyone with the link can join.
    pub shared: Option<bool>,
    /// Where it can be joined, set with `shared`.
    pub link: Option<String>,
}

/// `https://matrix.to/#/!id:server?via=server` for the pack in room `room`; `server` is the account's own (new room IDs carry none).
pub fn share_link(room: &str, server: &str) -> String {
    format!("https://matrix.to/#/{room}?via={server}")
}

/// One explicit change of the packs; `pack` is a `StickerPack::id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackEdit {
    /// Uploads `png` and adds it; with no `pack` the first own pack, created as `default_name` when there is none.
    Add { pack: Option<String>, default_name: String, shortcode: String, png: Vec<u8>, side: u32 },
    /// Uploads an animated file as it is (`sticker_anim::prepare`): its own mimetype and size, no re-encoding; always into the GIF pack (created when missing), `pack` is ignored.
    AddAnimated { pack: Option<String>, default_name: String, shortcode: String, bytes: Vec<u8>, mimetype: String, width: u32, height: u32 },
    /// Adds a picture or sticker message of `room` as it is (its own mxc and mimetype, so a GIF stays animated); a pack as in `Add`; with `gif` always the GIF pack (created when missing), `pack` is then ignored.
    AddMessage { pack: Option<String>, default_name: String, room: String, event: String, gif: bool },
    Remove { pack: String, shortcode: String },
    Move { pack: String, shortcode: String, to: String },
    /// Gives a sticker of the pack another shortcode, keeping its picture; refused when `to` is empty, invalid or already in the pack.
    RenameSticker { pack: String, shortcode: String, to: String },
    Create { name: String },
    Rename { pack: String, name: String },
    /// Anyone with the link may join (`join_rule: public`, never listed in the directory) or no one (`invite`); only a pack alone in its room.
    Share { pack: String, on: bool },
    Delete { pack: String },
    Enable { pack: String, on: bool },
    /// Joins the room of a link (`matrix.to/#/!id?via=…`, `#alias` or `!id`) and enables its pack (one; the one with the empty key first).
    Import { room: String },
    /// A pack received by a link: leaves its pack room (only a room listed in `pack_rooms`) and disables it.
    Leave { pack: String },
}

/// State key of the reserved GIF pack (a plain image pack for every other client); the display name is the user's to change, so the pack is told by this.
pub const GIF_KEY: &str = "chat.gnobbi.gif";
pub const GIF_NAME: &str = "GIF";

/// True for the reserved GIF pack: `id` is a `StickerPack::id` (`<room id>/<state key>`).
pub fn is_gif_pack(id: &str) -> bool {
    id.rsplit_once('/').is_some_and(|(_, key)| key == GIF_KEY)
}

/// The packs of the Sticker tab (`gif == false`) or of the GIF tab (`gif == true`).
pub fn packs_of_kind(packs: Vec<StickerPack>, gif: bool) -> Vec<StickerPack> {
    packs.into_iter().filter(|p| is_gif_pack(&p.id) == gif).collect()
}

/// Lowercase a-z, 0-9 and `_`, 1 to 32 characters.
pub fn valid_shortcode(code: &str) -> bool {
    (1..=32).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// A valid shortcode out of any text (a file name, a description).
pub fn shortcode_from(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars().flat_map(char::to_lowercase) {
        let c = if c.is_ascii_lowercase() || c.is_ascii_digit() { c } else { '_' };
        if (c != '_' || !out.ends_with('_')) && out.len() < 32 {
            out.push(c);
        }
    }
    let out = out.trim_matches('_');
    if out.is_empty() { "sticker".to_owned() } else { out.to_owned() }
}

#[cfg(feature = "sdk")]
mod sdk {
    use matrix_sdk::media::MediaFetcher as _;
    use super::*;
    use matrix_sdk::ruma::events::{GlobalAccountDataEventType, StateEventType, sticker::StickerEventContent};
    use matrix_sdk::ruma::{OwnedMxcUri, OwnedRoomId, UInt};
    use serde_json::{Map, Value, json};

    const PACK: &str = "m.room.image_pack";
    const ROOMS: &str = "m.image_pack.rooms";
    /// An event is at most 65 KB on the wire; the rest is the envelope.
    const MAX_EVENT: usize = 60_000;
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

    fn has_sticker_usage(usage: Option<&Value>) -> bool {
        match usage.and_then(Value::as_array) {
            Some(u) if !u.is_empty() => u.iter().any(|v| v == "sticker"),
            _ => true,
        }
    }

    /// The pack's sticker entries. `None` for a deleted pack (no `images`), an emoticon-only one, or one with no usable
    /// sticker that the account cannot fill. Bad entries (no mxc `url`, not an object) are skipped, never fatal.
    pub fn parse_pack(id: &str, fallback_name: &str, content: &Value, own: bool, enabled: bool) -> Option<StickerPack> {
        let images = content.get("images")?.as_object()?;
        let meta = content.get("pack");
        if !has_sticker_usage(meta.and_then(|m| m.get("usage"))) {
            return None;
        }
        let number = |info: Option<&Value>, key: &str| info.and_then(|i| i.get(key)).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok());
        let stickers: Vec<_> = images
            .iter()
            .filter_map(|(code, image)| {
                let url = image.get("url")?.as_str()?;
                if !OwnedMxcUri::from(url).is_valid() || !has_sticker_usage(image.get("usage")) {
                    return None;
                }
                let info = image.get("info");
                Some(Sticker {
                    shortcode: code.clone(),
                    body: image.get("body").and_then(Value::as_str).filter(|b| !b.is_empty()).unwrap_or(code).to_owned(),
                    url: url.to_owned(),
                    mimetype: info.and_then(|i| i.get("mimetype")).and_then(Value::as_str).map(str::to_owned),
                    width: number(info, "w"),
                    height: number(info, "h"),
                    size: number(info, "size"),
                })
            })
            .collect();
        if stickers.is_empty() && !own {
            return None;
        }
        let text = |key: &str| meta.and_then(|m| m.get(key)).and_then(Value::as_str).filter(|n| !n.is_empty()).map(str::to_owned);
        Some(StickerPack {
            id: id.to_owned(),
            name: text("display_name").unwrap_or_else(|| fallback_name.to_owned()),
            avatar: text("avatar_url").filter(|u| OwnedMxcUri::from(u.as_str()).is_valid()),
            own,
            enabled,
            stickers,
            shared: None,
            link: None,
        })
    }

    fn images(content: &mut Value) -> &mut Map<String, Value> {
        if !content.is_object() {
            *content = json!({});
        }
        let slot = &mut content["images"];
        if !slot.is_object() {
            *slot = json!({});
        }
        slot.as_object_mut().expect("just made an object")
    }

    /// `wanted`, or `wanted_2`, `wanted_3`… when taken.
    pub fn free_shortcode(content: &Value, wanted: &str) -> String {
        let taken = |code: &str| content.get("images").and_then(|i| i.get(code)).is_some();
        if !taken(wanted) {
            return wanted.to_owned();
        }
        (2..).map(|n| { let tail = format!("_{n}"); format!("{}{tail}", &wanted[..wanted.len().min(32 - tail.len())]) }).find(|c| !taken(c)).expect("unbounded")
    }

    /// The pack content with one more image. Refuses a bad or taken shortcode and a pack that would not fit an event;
    /// everything else in the content (other clients' fields) is kept.
    pub fn with_sticker(mut content: Value, sticker: &Sticker) -> Result<Value, OperationError> {
        if !valid_shortcode(&sticker.shortcode) || !OwnedMxcUri::from(sticker.url.as_str()).is_valid() {
            return Err(OperationError::InvalidInput);
        }
        let images = images(&mut content);
        if images.contains_key(&sticker.shortcode) {
            return Err(OperationError::InvalidInput);
        }
        let mut info = Map::new();
        for (key, value) in [("w", sticker.width), ("h", sticker.height), ("size", sticker.size)] {
            if let Some(v) = value {
                info.insert(key.into(), v.into());
            }
        }
        if let Some(mime) = &sticker.mimetype {
            info.insert("mimetype".into(), mime.clone().into());
        }
        images.insert(sticker.shortcode.clone(), json!({"url": sticker.url, "body": sticker.body, "info": info}));
        if content.to_string().len() > MAX_EVENT {
            return Err(OperationError::InvalidInput);
        }
        Ok(content)
    }

    /// The content without `shortcode`, and the removed entry as a sticker (to move it).
    pub fn without_sticker(mut content: Value, id: &str, shortcode: &str) -> (Value, Option<Sticker>) {
        let found = parse_pack(id, "", &content, true, false).and_then(|p| p.stickers.into_iter().find(|s| s.shortcode == shortcode));
        images(&mut content).remove(shortcode);
        (content, found)
    }

    pub fn renamed_sticker(mut content: Value, shortcode: &str, to: &str) -> Result<Value, OperationError> {
        let images = images(&mut content);
        if !valid_shortcode(to) || images.contains_key(to) {
            return Err(OperationError::InvalidInput);
        }
        let image = images.remove(shortcode).ok_or(OperationError::Unavailable)?;
        images.insert(to.to_owned(), image);
        Ok(content)
    }

    pub fn renamed(mut content: Value, name: &str) -> Value {
        images(&mut content);
        if !content["pack"].is_object() {
            content["pack"] = json!({});
        }
        content["pack"]["display_name"] = name.into();
        content
    }

    /// `m.image_pack.rooms` with one pack switched; an emptied room entry is dropped.
    pub fn rooms_with(mut data: Value, room: &str, key: &str, on: bool) -> Value {
        if !data.is_object() || !data["rooms"].is_object() {
            data = json!({"rooms": {}});
        }
        let rooms = data["rooms"].as_object_mut().expect("just checked");
        if on {
            let entry = rooms.entry(room).or_insert_with(|| json!({}));
            if !entry.is_object() {
                *entry = json!({});
            }
            entry[key] = json!({});
        } else if let Some(entry) = rooms.get_mut(room).and_then(Value::as_object_mut) {
            entry.remove(key);
            if entry.is_empty() {
                rooms.remove(room);
            }
        }
        data
    }

    /// The enabled `(room, key)` pairs, tolerant of anything that is not an object.
    pub fn enabled_pairs(data: &Value) -> Vec<(String, String)> {
        let rooms = data.get("rooms").and_then(Value::as_object);
        rooms.into_iter().flatten().flat_map(|(room, keys)| keys.as_object().into_iter().flatten().map(move |(k, _)| (room.clone(), k.clone()))).collect()
    }

    /// A picture ready to be a sticker: square, at most `SIDE`, transparent around a picture that is not square.
    pub struct Prepared {
        pub png: Vec<u8>,
        pub side: u32,
        pub rgba: Vec<u8>,
    }

    /// Any PNG/JPEG/WebP/GIF (first frame) as width, height and RGBA, within the media limits.
    pub fn decode(data: &[u8]) -> Result<(u32, u32, Vec<u8>), OperationError> {
        if data.len() > crate::media::MAX_MEDIA_BYTES {
            return Err(OperationError::InvalidInput);
        }
        if let Some(picture) = crate::media_sdk::avif_picture(data, crate::media::MAX_IMAGE_PIXELS) {
            return Ok((picture.width(), picture.height(), picture.into_raw()));
        }
        let reader = || image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().map_err(|_| OperationError::InvalidInput);
        let (w, h) = reader()?.into_dimensions().map_err(|_| OperationError::InvalidInput)?;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > crate::media::MAX_IMAGE_PIXELS {
            return Err(OperationError::InvalidInput);
        }
        let picture = reader()?.decode().map_err(|_| OperationError::InvalidInput)?.into_rgba8();
        Ok((picture.width(), picture.height(), picture.into_raw()))
    }

    /// A picture as a square PNG: the whole picture on a transparent square, or with `fill` its centre cut square.
    /// Shrinks further until it is under `SOFT_BYTES`; over `MAX_BYTES` even at the smallest size is refused.
    pub fn prepare(w: u32, h: u32, rgba: &[u8], fill: bool) -> Result<Prepared, OperationError> {
        use image::{ImageEncoder as _, imageops};
        let mut picture = image::RgbaImage::from_raw(w, h, rgba.to_vec()).filter(|_| w > 0 && h > 0).ok_or(OperationError::InvalidInput)?;
        if fill {
            let side = w.min(h);
            picture = imageops::crop_imm(&picture, (w - side) / 2, (h - side) / 2, side, side).to_image();
        }
        let mut last = Err(OperationError::InvalidInput);
        for side in [SIDE, 384, 256, 192, 128] {
            let side = side.min(picture.width().max(picture.height()));
            let scale = f64::from(side) / f64::from(picture.width().max(picture.height()));
            let (pw, ph) = (((f64::from(picture.width()) * scale).round() as u32).clamp(1, side), ((f64::from(picture.height()) * scale).round() as u32).clamp(1, side));
            let small = if (pw, ph) == picture.dimensions() { picture.clone() } else { imageops::resize(&picture, pw, ph, imageops::FilterType::Lanczos3) };
            let mut square = image::RgbaImage::new(side, side);
            imageops::overlay(&mut square, &small, i64::from((side - pw) / 2), i64::from((side - ph) / 2));
            let mut png = Vec::new();
            image::codecs::png::PngEncoder::new(&mut png)
                .write_image(square.as_raw(), side, side, image::ExtendedColorType::Rgba8)
                .map_err(|_| OperationError::InvalidInput)?;
            let size = png.len();
            if size <= MAX_BYTES {
                last = Ok(Prepared { png, side, rgba: square.into_raw() });
            }
            if size <= SOFT_BYTES {
                break;
            }
        }
        last
    }

    /// The `m.video` of a GIF that is a video; `None` for a picture.
    pub fn video_content_of(sticker: &Sticker) -> Option<Result<Value, OperationError>> {
        let mime = sticker.mimetype.as_deref().filter(|m| crate::clip::is_video_mime(Some(m)))?;
        Some(content_of(sticker).map(|_| {
            let mut info = Map::new();
            info.insert("mimetype".into(), mime.into());
            for (key, value) in [("w", sticker.width), ("h", sticker.height), ("size", sticker.size)] {
                if let Some(v) = value {
                    info.insert(key.into(), v.into());
                }
            }
            for mark in crate::clip::MARKS {
                info.insert(mark.into(), true.into());
            }
            let ext = if mime == "video/quicktime" { "mov" } else { "mp4" };
            json!({"msgtype": "m.video", "body": format!("{}.{ext}", sticker.body), "url": sticker.url, "info": info})
        }))
    }

    /// `m.sticker` content with the plain `url` only.
    pub fn content_of(sticker: &Sticker) -> Result<StickerEventContent, OperationError> {
        let url = OwnedMxcUri::from(sticker.url.as_str());
        if !url.is_valid() || sticker.body.is_empty() {
            return Err(OperationError::InvalidInput);
        }
        let mut info = matrix_sdk::ruma::events::room::ImageInfo::new();
        info.mimetype = sticker.mimetype.clone();
        info.width = sticker.width.map(UInt::from);
        info.height = sticker.height.map(UInt::from);
        info.size = sticker.size.map(UInt::from);
        Ok(StickerEventContent::new(sticker.body.clone(), info, url))
    }

    async fn timed<T, E: Into<matrix_sdk::Error>>(call: impl std::future::Future<Output = Result<T, E>>) -> Result<T, OperationError> {
        timed_as(crate::operations::classify, call).await
    }

    async fn timed_as<T, E: Into<matrix_sdk::Error>>(map: fn(&matrix_sdk::Error) -> OperationError, call: impl std::future::Future<Output = Result<T, E>>) -> Result<T, OperationError> {
        tokio::time::timeout(LIMIT, call).await.map_err(|_| OperationError::Transport)?.map_err(|e| map(&e.into()))
    }

    /// A server answer that retrying cannot change (client errors other than timeout and rate limit).
    fn read_status(status: u16) -> Option<OperationError> {
        match status {
            403 => Some(OperationError::Forbidden),
            404 => Some(OperationError::Unavailable),
            408 => None,
            // The server's own wait (`retry_after`) is not carried here: a rate limit stays failed until the tab opens again.
            400..500 => Some(OperationError::InvalidInput),
            _ => None,
        }
    }

    /// For reads the app may repeat: `Transport` means transient (network, timeout, 5xx, 408), anything else is permanent (4xx, an answer that is not Matrix).
    fn read_error(error: &matrix_sdk::Error) -> OperationError {
        if let Some(e) = error.as_client_api_error() {
            return read_status(e.status_code.as_u16()).unwrap_or(OperationError::Transport);
        }
        match error {
            matrix_sdk::Error::Http(e) if !matches!(**e, matrix_sdk::HttpError::Reqwest(_)) => OperationError::InvalidInput,
            _ => crate::operations::classify(error),
        }
    }

    /// A download that stopped at the response cap is `TooLarge`; anything else is classified as usual.
    fn fetch_error(error: &matrix_sdk::Error) -> OperationError {
        if matches!(error, matrix_sdk::Error::Http(e) if matches!(**e, matrix_sdk::HttpError::ResponseTooLarge { .. })) {
            OperationError::TooLarge
        } else {
            crate::operations::classify(error)
        }
    }

    /// Whether «add to my stickers» must read the file: a small plain one keeps its mxc.
    /// One declared over the media cap is refused before anything is read.
    fn needs_download(declared: Option<usize>, encrypted: bool) -> Result<bool, OperationError> {
        if declared.is_some_and(|n| n > crate::media::MAX_MEDIA_BYTES) {
            return Err(OperationError::TooLarge);
        }
        Ok(encrypted || declared.is_none_or(|n| n > crate::sticker_anim::KEEP_MAX_BYTES))
    }

    /// What goes up again for a file that was read; `None` keeps the sender's mxc.
    struct Reupload {
        bytes: Vec<u8>,
        mime: &'static str,
        size: Option<(u32, u32)>,
    }

    /// The file read for «add to my stickers» and what `sticker_anim::prepare` said about it. The result never weighs
    /// more than `MAX_BYTES`: a shrunk animation is that small by construction, a still file over it is refused
    /// (the pack limit; the editor path of a new sticker makes a 512 px PNG, this path has no editor).
    fn reupload(bytes: Vec<u8>, prep: crate::sticker_anim::StickerPrep, encrypted: bool) -> Result<Option<Reupload>, OperationError> {
        use crate::sticker_anim::StickerPrep;
        match prep {
            StickerPrep::Animated(a) if a.reencoded => Ok(Some(Reupload { bytes: a.bytes, mime: a.mimetype, size: Some((a.width, a.height)) })),
            StickerPrep::Static { .. } if bytes.len() > MAX_BYTES => Err(OperationError::TooLarge),
            // The same bytes (decrypted, never re-encoded) go up again, with the type they really have.
            _ if encrypted => {
                let mime = image::guess_format(&bytes).map_err(|_| OperationError::Unsupported)?.to_mime_type();
                Ok(Some(Reupload { bytes, mime, size: None }))
            }
            _ => Ok(None),
        }
    }

    /// A video of a message as it goes into the GIF pack: silent. `None` keeps the sender's mxc (already so, unencrypted).
    fn silenced(bytes: &[u8], encrypted: bool) -> Result<Option<Reupload>, OperationError> {
        use crate::clip::Refused;
        let clip = crate::clip::prepare(bytes).map_err(|e| match e {
            Refused::TooLong => OperationError::TooLong,
            Refused::TooLarge => OperationError::TooLarge,
            Refused::Unusable => OperationError::Unsupported,
        })?;
        Ok((encrypted || clip.bytes != bytes).then_some(Reupload { mime: clip.mimetype, size: Some((clip.width, clip.height)), bytes: clip.bytes }))
    }

    fn split(pack: &str) -> Result<(OwnedRoomId, &str), OperationError> {
        let (room, key) = pack.split_once('/').ok_or(OperationError::InvalidInput)?;
        Ok((OwnedRoomId::try_from(room).map_err(|_| OperationError::InvalidInput)?, key))
    }

    /// The pack as the server has it now (sliding sync does not put custom state in the store); `{}` when there is none.
    async fn read_pack(client: &matrix_sdk::Client, room: &OwnedRoomId, key: &str) -> Result<Value, OperationError> {
        let request = matrix_sdk::ruma::api::client::state::get_state_event_for_key::v3::Request::new(room.clone(), StateEventType::from(PACK), key.to_owned());
        match timed(async { client.send(request).await }).await {
            Ok(answer) => Ok(serde_json::from_str(answer.event_or_content.get()).unwrap_or_else(|_| json!({}))),
            Err(OperationError::Unavailable) => Ok(json!({})),
            Err(e) => Err(e),
        }
    }

    async fn write_pack(client: &matrix_sdk::Client, room: &OwnedRoomId, key: &str, content: Value) -> Result<(), OperationError> {
        let room = client.get_room(room).ok_or(OperationError::Unavailable)?;
        timed(async { room.send_state_event_raw(PACK, key, content).await }).await.map(drop)
    }

    /// Read, change, write: always from the server's latest content, so a change made meanwhile by another device is kept.
    // shortcut: Matrix has no compare-and-set, two writes inside the same round trip still overwrite; retry on a hash if it is ever seen.
    async fn change_pack(client: &matrix_sdk::Client, pack: &str, change: impl FnOnce(Value) -> Result<Value, OperationError>) -> Result<(), OperationError> {
        let (room, key) = split(pack)?;
        let content = change(read_pack(client, &room, key).await?)?;
        write_pack(client, &room, key, content).await
    }

    async fn read_rooms(client: &matrix_sdk::Client, map: fn(&matrix_sdk::Error) -> OperationError) -> Result<Value, OperationError> {
        let raw = timed_as(map, client.account().fetch_account_data(GlobalAccountDataEventType::from(ROOMS))).await?;
        Ok(raw.and_then(|r| serde_json::from_str(r.json().get()).ok()).unwrap_or_else(|| json!({})))
    }

    async fn enable(client: &matrix_sdk::Client, pack: &str, on: bool) -> Result<(), OperationError> {
        let (room, key) = split(pack)?;
        let data = rooms_with(read_rooms(client, crate::operations::classify).await?, room.as_str(), key, on);
        let raw = serde_json::value::to_raw_value(&data).map_err(|_| OperationError::InvalidInput)?;
        timed(client.account().set_account_data_raw(GlobalAccountDataEventType::from(ROOMS), matrix_sdk::ruma::serde::Raw::from_json(raw))).await.map(drop)
    }

    async fn can_edit(client: &matrix_sdk::Client, room: &OwnedRoomId) -> bool {
        // A pack room made here a moment ago: we gave ourselves the power, the sync has not brought its levels yet.
        if made_here(client, room) {
            return true;
        }
        let Some(room) = client.get_room(room).filter(|r| r.state() == matrix_sdk::RoomState::Joined) else { return false };
        match (room.power_levels().await, client.user_id()) {
            (Ok(levels), Some(me)) => levels.user_can_send_state(me, StateEventType::from(PACK)),
            _ => false,
        }
    }

    /// The account data listing the rooms that only hold a sticker pack: `{"rooms": ["!id", ...]}`.
    const PACK_ROOMS: &str = "chat.gnobbi.pack_rooms";

    pub fn pack_rooms_in(data: &Value) -> Vec<OwnedRoomId> {
        let rooms = data.get("rooms").and_then(Value::as_array);
        rooms.into_iter().flatten().filter_map(|r| OwnedRoomId::try_from(r.as_str()?).ok()).collect()
    }

    /// `data` plus `room` (once); bad content starts a new list.
    pub fn pack_rooms_with(data: &Value, room: &str) -> Value {
        let mut rooms: Vec<String> = pack_rooms_in(data).into_iter().map(Into::into).collect();
        if !rooms.iter().any(|r| r == room) {
            rooms.push(room.to_owned());
        }
        json!({"rooms": rooms})
    }

    /// Hides `room` from the chat list on every device (also the ones that join a pack later through a link).
    // shortcut: read-modify-write of one list, edits run one at a time on this device; two devices adding at once can lose one, upgrade if it is ever seen.
    pub async fn remember_pack_room(client: &matrix_sdk::Client, room: &OwnedRoomId) -> Result<(), OperationError> {
        let kind = GlobalAccountDataEventType::from(PACK_ROOMS);
        let old = timed(client.account().fetch_account_data(kind.clone())).await?;
        let old = old.and_then(|r| serde_json::from_str(r.json().get()).ok()).unwrap_or_else(|| json!({}));
        let raw = serde_json::value::to_raw_value(&pack_rooms_with(&old, room.as_str())).map_err(|_| OperationError::InvalidInput)?;
        timed(client.account().set_account_data_raw(kind, matrix_sdk::ruma::serde::Raw::from_json(raw))).await.map(drop)
    }

    /// Takes `room` out of the hidden list (a pack room we left).
    async fn forget_pack_room(client: &matrix_sdk::Client, room: &OwnedRoomId) -> Result<(), OperationError> {
        let kind = GlobalAccountDataEventType::from(PACK_ROOMS);
        let old = timed(client.account().fetch_account_data(kind.clone())).await?;
        let rooms: Vec<_> = old.and_then(|r| serde_json::from_str(r.json().get()).ok()).map(|d| pack_rooms_in(&d)).unwrap_or_default().into_iter().filter(|r| r != room).collect();
        let raw = serde_json::value::to_raw_value(&json!({"rooms": rooms})).map_err(|_| OperationError::InvalidInput)?;
        timed(client.account().set_account_data_raw(kind, matrix_sdk::ruma::serde::Raw::from_json(raw))).await.map(drop)
    }

    /// The old shared library: the enabled room this account created and is alone in; the lowest id when there are several.
    fn library_in(client: &matrix_sdk::Client, data: &Value) -> Option<OwnedRoomId> {
        let me = client.user_id()?;
        let mut rooms: Vec<_> = enabled_pairs(data).into_iter().filter_map(|(room, _)| OwnedRoomId::try_from(room).ok()).collect();
        rooms.sort();
        rooms.dedup();
        rooms.into_iter().find(|id| {
            client.get_room(id).is_some_and(|r| r.state() == matrix_sdk::RoomState::Joined && r.joined_members_count() <= 1 && r.invited_members_count() == 0 && r.creators().is_some_and(|c| c.iter().any(|u| u.as_str() == me.as_str())))
        })
    }

    /// Pack rooms just made here: hidden from the room list before the sync brings the account data.
    static MADE: std::sync::Mutex<Vec<OwnedRoomId>> = std::sync::Mutex::new(Vec::new());

    fn made_here(client: &matrix_sdk::Client, room: &OwnedRoomId) -> bool {
        MADE.lock().is_ok_and(|made| made.contains(room)) && client.get_room(room).is_some_and(|r| r.state() == matrix_sdk::RoomState::Joined)
    }

    #[cfg(test)]
    pub fn forget_made() {
        MADE.lock().unwrap().clear();
    }

    /// Every room that is not a conversation: the listed pack rooms, the old library and the ones made a moment ago.
    pub fn hidden_set(listed: &Value, old_library: Option<OwnedRoomId>, made: &[OwnedRoomId]) -> std::collections::HashSet<OwnedRoomId> {
        pack_rooms_in(listed).into_iter().chain(old_library).chain(made.iter().cloned()).collect()
    }

    /// The rooms the room list leaves out, from the synced account data (no network).
    pub async fn hidden_rooms(client: &matrix_sdk::Client) -> std::collections::HashSet<OwnedRoomId> {
        let read = |kind: &'static str| async move {
            match client.account().account_data_raw(GlobalAccountDataEventType::from(kind)).await {
                Ok(Some(raw)) => serde_json::from_str(raw.json().get()).unwrap_or_default(),
                _ => Value::Null,
            }
        };
        let made = MADE.lock().map(|m| m.clone()).unwrap_or_default();
        hidden_set(&read(PACK_ROOMS).await, library_in(client, &read(ROOMS).await), &made)
    }

    /// The `createRoom` power levels of a pack room: the author (the creator, kept at 100 by the server) alone changes anything.
    pub fn pack_power_levels() -> Value {
        json!({"users_default": 0, "state_default": 100, "events_default": 100, "invite": 100, "kick": 100, "ban": 100, "redact": 100,
            "events": {PACK: 100, "im.ponies.room_emotes": 100}})
    }

    /// A new enabled pack named `name`, alone in a room of its own: private, invite-only, not encrypted (the pack is
    /// public state and media by spec), federating so it can be shared later; only the author can write or invite.
    async fn create(client: &matrix_sdk::Client, name: &str) -> Result<String, OperationError> {
        create_keyed(client, name, "").await
    }

    async fn create_keyed(client: &matrix_sdk::Client, name: &str, key: &str) -> Result<String, OperationError> {
        use matrix_sdk::ruma::api::client::room::{Visibility, create_room::v3::{Request, RoomPreset}};
        let name = name.trim();
        if name.is_empty() {
            return Err(OperationError::InvalidInput);
        }
        let mut request = Request::new();
        request.name = Some(name.to_owned());
        (request.preset, request.visibility) = (Some(RoomPreset::PrivateChat), Visibility::Private);
        let levels = serde_json::value::to_raw_value(&pack_power_levels()).map_err(|_| OperationError::InvalidInput)?;
        request.power_level_content_override = Some(matrix_sdk::ruma::serde::Raw::from_json(levels));
        let made = timed(client.create_room(request)).await?;
        let room = made.room_id().to_owned();
        if let Ok(mut made_here) = MADE.lock() {
            made_here.push(room.clone());
        }
        // A server that encrypts new rooms by default (`encryption_enabled_by_default_for_room_type`) cannot be overridden
        // from the request, and an encrypted room cannot be turned back: refuse and leave it rather than keep a pack no one can read.
        let encryption = matrix_sdk::ruma::api::client::state::get_state_event_for_key::v3::Request::new(room.clone(), StateEventType::RoomEncryption, String::new());
        if timed(async { client.send(encryption).await }).await.is_ok() {
            let _ = made.leave().await;
            return Err(OperationError::Unsupported);
        }
        remember_pack_room(client, &room).await?;
        let pack = format!("{room}/{key}");
        write_pack(client, &room, key, json!({"images": {}, "pack": {"display_name": name, "usage": ["sticker"]}})).await?;
        enable(client, &pack, true).await?;
        Ok(pack)
    }

    /// A pack alone in a room of its own that this account made: only these can be shared.
    async fn shareable(client: &matrix_sdk::Client, room: &OwnedRoomId) -> bool {
        if made_here(client, room) {
            return true;
        }
        match client.account().account_data_raw(GlobalAccountDataEventType::from(PACK_ROOMS)).await {
            Ok(Some(raw)) => pack_rooms_in(&serde_json::from_str(raw.json().get()).unwrap_or_default()).contains(room),
            _ => false,
        }
    }

    /// The room's join rule as the server has it now; `None` when it cannot be read.
    async fn is_public(client: &matrix_sdk::Client, room: &OwnedRoomId) -> Option<bool> {
        let request = matrix_sdk::ruma::api::client::state::get_state_event_for_key::v3::Request::new(room.clone(), StateEventType::RoomJoinRules, String::new());
        let answer = timed(async { client.send(request).await }).await.ok()?;
        let content: Value = serde_json::from_str(answer.event_or_content.get()).ok()?;
        Some(content["join_rule"] == "public")
    }

    /// Public = whoever has the link joins (read-only: the pack room's power levels); it is never put in the room directory.
    async fn share(client: &matrix_sdk::Client, pack: &str, on: bool) -> Result<(), OperationError> {
        let (room, _) = split(pack)?;
        if !shareable(client, &room).await || !can_edit(client, &room).await {
            return Err(OperationError::Unsupported);
        }
        let room = client.get_room(&room).ok_or(OperationError::Unavailable)?;
        // Readable by id without joining (the sheet of a pack link) only while shared.
        let (rule, history) = if on { ("public", "world_readable") } else { ("invite", "shared") };
        let join = || timed(async { room.send_state_event_raw("m.room.join_rules", "", json!({"join_rule": rule})).await });
        let visibility = || timed(async { room.send_state_event_raw("m.room.history_visibility", "", json!({"history_visibility": history})).await });
        // Closing writes history first: if a write fails the join rule is still public, so the pack reads as shared and can be retried.
        if on { join().await?; visibility().await.map(drop) } else { visibility().await?; join().await.map(drop) }
    }

    /// The room a link or an address names, with the servers to join through.
    pub fn room_target(input: &str) -> Result<(String, Vec<String>), OperationError> {
        let input = input.trim();
        if input.starts_with('#') || input.starts_with('!') {
            return Ok((input.to_owned(), Vec::new()));
        }
        match crate::matrix_link::parse_matrix_link(input) {
            Ok(matrix_domain::MatrixLink::Room { target, via, .. }) => Ok((target, via)),
            _ => Err(OperationError::InvalidInput),
        }
    }

    /// The one pack a room shares: the one with the empty key (what `create` writes), else the first valid one.
    /// A room with none is `Unavailable`; a pack with no sticker is `Empty`.
    pub fn choose_pack(room: &str, state: &[Value]) -> Result<StickerPack, OperationError> {
        let mut packs: Vec<(bool, StickerPack)> = state
            .iter()
            .filter(|e| e["type"] == PACK)
            .filter_map(|e| Some((e["state_key"].as_str()?.is_empty(), parse_pack(&format!("{room}/{}", e["state_key"].as_str()?), "", &e["content"], true, false)?)))
            .collect();
        packs.sort_by_key(|(plain, _)| !plain);
        match packs.into_iter().next() {
            Some((_, pack)) if pack.stickers.is_empty() => Err(OperationError::Empty),
            Some((_, pack)) => Ok(StickerPack { own: false, ..pack }),
            None => Err(OperationError::Unavailable),
        }
    }

    /// True when `me` cannot send messages in the room whose `state` this is (`events_default` above my level): a pack room, not a chat.
    pub fn read_only_for(state: &[Value], me: &str) -> bool {
        let Some(levels) = state.iter().find(|e| e["type"] == "m.room.power_levels").map(|e| &e["content"]) else { return false };
        let level = |v: &Value| v.as_i64().or_else(|| v.as_str()?.parse().ok());
        let mine = level(&levels["users"][me]).or_else(|| level(&levels["users_default"])).unwrap_or(0);
        level(&levels["events_default"]).unwrap_or(0) > mine
    }

    async fn room_state(client: &matrix_sdk::Client, id: &OwnedRoomId) -> Result<Vec<Value>, OperationError> {
        let state = timed(async { client.send(matrix_sdk::ruma::api::client::state::get_state_events::v3::Request::new(id.clone())).await }).await?;
        Ok(state.room_state.iter().filter_map(|raw| serde_json::from_str(raw.json().get()).ok()).collect())
    }

    async fn room_id_of(client: &matrix_sdk::Client, target: &str) -> Result<OwnedRoomId, OperationError> {
        if target.starts_with('#') {
            let alias = matrix_sdk::ruma::OwnedRoomAliasId::try_from(target).map_err(|_| OperationError::InvalidInput)?;
            Ok(timed(client.resolve_room_alias(&alias)).await?.room_id)
        } else {
            OwnedRoomId::try_from(target).map_err(|_| OperationError::InvalidInput)
        }
    }

    /// What the sheet of a pack link shows before the user joins: read from the room's state (a shared pack room is world-readable).
    pub async fn preview(client: &matrix_sdk::Client, room: &str) -> Result<StickerPack, OperationError> {
        let (target, _) = room_target(room)?;
        let id = room_id_of(client, &target).await?;
        choose_pack(id.as_str(), &room_state(client, &id).await?)
    }

    /// Joins the room of `room` (a link or an address) and enables its pack; a pack room joined this way is hidden from the chat list.
    async fn import(client: &matrix_sdk::Client, room: &str) -> Result<(), OperationError> {
        let (target, via) = room_target(room)?;
        let id = room_id_of(client, &target).await?;
        let member = client.get_room(&id).is_some_and(|r| r.state() == matrix_sdk::RoomState::Joined);
        if !member {
            let via: Vec<_> = via.iter().filter_map(|v| matrix_sdk::ruma::ServerName::parse(v).ok()).collect();
            timed(client.join_room_by_id_or_alias(matrix_sdk::ruma::OwnedRoomOrAliasId::from(id.clone()).as_ref(), &via)).await?;
        }
        let taken = async {
            let state = room_state(client, &id).await?;
            let pack = choose_pack(id.as_str(), &state)?;
            // A chat room whose pack is imported stays in the list: only a pack room (its pack has the empty key) is hidden.
            if !member && pack.id.ends_with('/') && read_only_for(&state, client.user_id().map_or("", |u| u.as_str())) {
                remember_pack_room(client, &id).await?;
            }
            enable(client, &pack.id, true).await
        }
        .await;
        // A room joined for a pack that cannot be taken (empty, not a pack) is not kept.
        if taken.is_err() && !member && let Some(joined) = client.get_room(&id) {
            let _ = joined.leave().await;
        }
        taken
    }

    async fn leave(client: &matrix_sdk::Client, pack: &str) -> Result<(), OperationError> {
        let (room, _) = split(pack)?;
        if can_edit(client, &room).await {
            return Err(OperationError::Unsupported); // an own pack is deleted, not removed
        }
        let listed = match client.account().account_data_raw(GlobalAccountDataEventType::from(PACK_ROOMS)).await {
            Ok(Some(raw)) => pack_rooms_in(&serde_json::from_str(raw.json().get()).unwrap_or_default()).contains(&room),
            _ => false,
        };
        if let Some(joined) = client.get_room(&room).filter(|r| listed && r.state() == matrix_sdk::RoomState::Joined) {
            timed(joined.leave()).await?;
        }
        if listed {
            forget_pack_room(client, &room).await?;
        }
        enable(client, pack, false).await
    }

    /// The sticker a picture message or sticker event stands for, with the encrypted file when its media is encrypted (the url is then the encrypted one).
    pub fn original_of(event: &Value) -> Option<(Sticker, Option<matrix_sdk::ruma::events::room::EncryptedFile>)> {
        let content = event.get("content")?;
        let kind = event.get("type")?.as_str()?;
        let video = kind == "m.room.message" && content.get("msgtype")?.as_str()? == "m.video";
        if kind != "m.sticker" && !video && !(kind == "m.room.message" && content.get("msgtype")?.as_str()? == "m.image") {
            return None;
        }
        let file = content.get("file").and_then(|f| serde_json::from_value::<matrix_sdk::ruma::events::room::EncryptedFile>(f.clone()).ok());
        let url = match &file {
            Some(file) => file.url.to_string(),
            None => content.get("url")?.as_str()?.to_owned(),
        };
        if !url.starts_with("mxc://") {
            return None;
        }
        let info = content.get("info");
        let number = |key| info.and_then(|i| i.get(key)).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
        let mimetype = info.and_then(|i| i.get("mimetype")).and_then(Value::as_str).filter(|m| if video { crate::clip::is_video_mime(Some(m)) } else { m.starts_with("image/") })?.to_owned();
        let body = content.get("body").and_then(Value::as_str).unwrap_or_default();
        let name = std::path::Path::new(body).file_stem().and_then(|n| n.to_str()).unwrap_or(body);
        let shortcode = shortcode_from(name);
        Some((Sticker { body: shortcode.clone(), shortcode, url, mimetype: Some(mimetype), width: number("w"), height: number("h"), size: number("size") }, file))
    }

    /// On a pack image saved as a copy (silenced, shrunk, decrypted): the [`source_hash`] of the file it was made from.
    /// Hashed because a pack can be shared: the mxc would hand out the original, with what the copy left out.
    const SOURCE: &str = "chat.gnobbi.source";

    fn source_hash(mxc: &str) -> String {
        use sha2::Digest as _;
        sha2::Sha256::digest(mxc).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The pack already has the file at `source`, as it is or as a copy of it.
    // shortcut: told by the mxc, so the same bytes uploaded twice by their sender are two GIFs; hash the file if that is ever seen.
    fn holds(content: &Value, source: &str) -> bool {
        let hash = source_hash(source);
        content["images"].as_object().is_some_and(|images| images.values().any(|i| i["url"] == source || i[SOURCE] == hash.as_str()))
    }

    /// The own enabled GIF pack, else a new one.
    async fn gif_pack(client: &matrix_sdk::Client) -> Result<String, OperationError> {
        match find_gif_pack(client).await? {
            Some(pack) => Ok(pack),
            None => create_keyed(client, GIF_NAME, GIF_KEY).await,
        }
    }

    async fn find_gif_pack(client: &matrix_sdk::Client) -> Result<Option<String>, OperationError> {
        for (room, key) in enabled_pairs(&read_rooms(client, crate::operations::classify).await?) {
            if key == GIF_KEY && let Ok(id) = OwnedRoomId::try_from(room.as_str()) && can_edit(client, &id).await {
                return Ok(Some(format!("{room}/{key}")));
            }
        }
        Ok(None)
    }

    /// The given pack, else the first own enabled one (never the GIF pack), else a new one called `default_name`.
    async fn own_pack(client: &matrix_sdk::Client, pack: Option<String>, default_name: &str) -> Result<String, OperationError> {
        if let Some(pack) = pack {
            return Ok(pack);
        }
        for (room, key) in enabled_pairs(&read_rooms(client, crate::operations::classify).await?) {
            if key != GIF_KEY && let Ok(id) = OwnedRoomId::try_from(room.as_str()) && can_edit(client, &id).await {
                return Ok(format!("{room}/{key}"));
            }
        }
        create(client, default_name).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn upload(client: &matrix_sdk::Client, pack: Option<String>, default_name: &str, shortcode: String, bytes: Vec<u8>, mimetype: String, width: u32, height: u32) -> Result<(), OperationError> {
        let mime: mime_guess::mime::Mime = mimetype.parse().map_err(|_| OperationError::InvalidInput)?;
        let video = crate::clip::is_video_mime(Some(&mimetype));
        let (cap, kind) = if video { (crate::clip::MAX_BYTES, mime_guess::mime::VIDEO) } else { (MAX_BYTES, mime_guess::mime::IMAGE) };
        if bytes.len() > cap || mime.type_() != kind || !valid_shortcode(&shortcode) {
            return Err(OperationError::InvalidInput);
        }
        let pack = own_pack(client, pack, default_name).await?;
        let size = u32::try_from(bytes.len()).ok();
        let url = timed(async { client.media().upload(&mime, bytes, None).await }).await?.content_uri;
        let sticker = Sticker { body: shortcode.clone(), shortcode, url: url.to_string(), mimetype: Some(mimetype), width: Some(width), height: Some(height), size };
        change_pack(client, &pack, |content| with_sticker(content, &sticker)).await
    }

    /// Pack edits are read-modify-write on account data (no compare-and-set) and `create` relies on the second
    /// request arriving after the first: they run one at a time, in arrival order, but off the operation loop.
    #[derive(Default)]
    pub struct EditQueue(Option<tokio::sync::oneshot::Receiver<()>>);

    impl EditQueue {
        /// The returned future waits for the previously pushed one (finished, failed or dropped), then runs `job`.
        pub fn push<T, F: std::future::Future<Output = T>>(&mut self, job: F) -> impl std::future::Future<Output = T> + use<T, F> {
            let previous = self.0.take();
            let (done, next) = tokio::sync::oneshot::channel();
            self.0 = Some(next);
            async move {
                if let Some(previous) = previous {
                    let _ = previous.await;
                }
                let result = job.await;
                let _ = done.send(());
                result
            }
        }
    }

    pub async fn edit(client: &matrix_sdk::Client, edit: PackEdit) -> Result<(), OperationError> {
        match edit {
            PackEdit::Add { pack, default_name, shortcode, png, side } => upload(client, pack, &default_name, shortcode, png, "image/png".into(), side, side).await,
            PackEdit::AddAnimated { default_name, shortcode, bytes, mimetype, width, height, .. } => {
                let gif = gif_pack(client).await?;
                upload(client, Some(gif), &default_name, shortcode, bytes, mimetype, width, height).await
            }
            PackEdit::AddMessage { pack, default_name, room, event, gif } => {
                let room = OwnedRoomId::try_from(room.as_str()).ok().and_then(|id| client.get_room(&id)).ok_or(OperationError::InvalidInput)?;
                let event_id = matrix_sdk::ruma::OwnedEventId::try_from(event.as_str()).map_err(|_| OperationError::InvalidInput)?;
                let raw = timed(room.event(&event_id, None)).await?;
                let (mut sticker, encrypted) = original_of(&serde_json::from_str(raw.raw().json().get()).map_err(|_| OperationError::InvalidInput)?).ok_or(OperationError::Unsupported)?;
                let declared = sticker.size.map(|n| n as usize);
                // A small plain file keeps its mxc untouched; an encrypted or big (or of unknown size) one is read to apply the animated-sticker rule.
                // A video is always read: its sound goes and the limits are checked on the file itself.
                let video = crate::clip::is_video_mime(sticker.mimetype.as_deref());
                if video && declared.is_some_and(|n| n > crate::clip::MAX_BYTES) {
                    return Err(OperationError::TooLarge);
                }
                let gif = gif || video;
                let source = sticker.url.clone();
                // Asked before the file is read: a GIF already saved costs nothing and makes no second entry.
                if gif && let Some(pack) = find_gif_pack(client).await? {
                    let (room, key) = split(&pack)?;
                    if holds(&read_pack(client, &room, key).await?, &source) {
                        return Ok(());
                    }
                }
                if needs_download(declared, encrypted.is_some())? || video {
                    let source = match &encrypted {
                        Some(file) => matrix_sdk::ruma::events::room::MediaSource::Encrypted(Box::new(file.clone())),
                        None => matrix_sdk::ruma::events::room::MediaSource::Plain(sticker.url.as_str().into()),
                    };
                    let request = matrix_sdk::media::MediaRequestParameters { source, format: matrix_sdk::media::MediaFormat::File };
                    let config = client.request_config().timeout(Some(std::time::Duration::from_secs(60))).max_response_size(Some(crate::media::MAX_MEDIA_BYTES));
                    let bytes = tokio::time::timeout(std::time::Duration::from_secs(60), matrix_sdk::media::DefaultMediaFetcher.fetch_media_content_with_config(client, &request, config, None))
                        .await
                        .map_err(|_| OperationError::Transport)?
                        .map_err(|e| fetch_error(&e))?;
                    // The bytes go in and come back: no copy of a file that can weigh 25 MiB.
                    let encrypted = encrypted.is_some();
                    let plan = tokio::task::spawn_blocking(move || {
                        if video {
                            return silenced(&bytes, encrypted);
                        }
                        let prep = crate::sticker_anim::prepare(&bytes);
                        reupload(bytes, prep, encrypted)
                    })
                    .await
                    .map_err(|_| OperationError::Transport)??;
                    if let Some(up) = plan {
                        if let Some((w, h)) = up.size {
                            (sticker.width, sticker.height) = (Some(w), Some(h));
                        }
                        sticker.mimetype = Some(up.mime.to_owned());
                        sticker.size = u32::try_from(up.bytes.len()).ok();
                        let mime: mime_guess::mime::Mime = up.mime.parse().map_err(|_| OperationError::Unsupported)?;
                        sticker.url = timed(async { client.media().upload(&mime, up.bytes, None).await }).await?.content_uri.to_string();
                    }
                }
                let pack = if gif { Some(gif_pack(client).await?) } else { pack };
                let pack = own_pack(client, pack, &default_name).await?;
                change_pack(client, &pack, |content| {
                    sticker.shortcode = free_shortcode(&content, &sticker.shortcode);
                    let mut content = with_sticker(content, &sticker)?;
                    if gif && sticker.url != source {
                        content["images"][&sticker.shortcode][SOURCE] = source_hash(&source).into();
                    }
                    Ok(content)
                })
                .await
            }
            PackEdit::Remove { pack, shortcode } => change_pack(client, &pack, |content| Ok(without_sticker(content, &pack, &shortcode).0)).await,
            PackEdit::Move { pack, shortcode, to } => move_sticker(client, pack, shortcode, to).await,
            PackEdit::RenameSticker { pack, shortcode, to } => change_pack(client, &pack, |content| renamed_sticker(content, &shortcode, &to)).await,
            PackEdit::Create { name } => create(client, &name).await.map(drop),
            PackEdit::Rename { pack, name } => {
                let name = name.trim().to_owned();
                if name.is_empty() {
                    return Err(OperationError::InvalidInput);
                }
                change_pack(client, &pack, |content| Ok(renamed(content, &name))).await
            }
            PackEdit::Delete { pack } => {
                let (room, key) = split(&pack)?;
                // Closed first: on failure the pack stays, to be retried, so a deleted pack never leaves an open room behind.
                match share(client, &pack, false).await {
                    Ok(()) | Err(OperationError::Unsupported) => {} // not shareable: nothing to close
                    Err(error) => return Err(error),
                }
                // No `images`: the pack is gone for every reader; then it leaves the account's list.
                write_pack(client, &room, key, json!({})).await?;
                enable(client, &pack, false).await
            }
            PackEdit::Share { pack, on } => share(client, &pack, on).await,
            PackEdit::Enable { pack, on } => enable(client, &pack, on).await,
            PackEdit::Import { room } => import(client, &room).await,
            PackEdit::Leave { pack } => leave(client, &pack).await,
        }
    }

    async fn move_sticker(client: &matrix_sdk::Client, pack: String, shortcode: String, to: String) -> Result<(), OperationError> {
        let (room, key) = split(&pack)?;
        let (rest, moved) = without_sticker(read_pack(client, &room, key).await?, &pack, &shortcode);
        let mut moved = moved.ok_or(OperationError::Unavailable)?;
        // Added first: a failure in between leaves the sticker in both packs, never in none.
        change_pack(client, &to, |content| {
            moved.shortcode = free_shortcode(&content, &shortcode_from(&moved.shortcode)); // a pack made elsewhere may hold any shortcode
            with_sticker(content, &moved)
        })
        .await?;
        write_pack(client, &room, key, rest).await
    }

    /// The packs in a room's full state that the account has not enabled yet: valid, sticker usage, in state order.
    pub fn not_enabled(room: &str, state: &[Value], enabled: &[(String, String)]) -> Vec<StickerPack> {
        state
            .iter()
            .filter(|e| e["type"] == PACK)
            .filter_map(|e| {
                let key = e["state_key"].as_str()?;
                if enabled.iter().any(|(r, k)| r == room && k == key) {
                    return None;
                }
                parse_pack(&format!("{room}/{key}"), "", &e["content"], false, false)
            })
            .collect()
    }

    /// Packs of `scope`'s room (encrypted or not: pack state is never encrypted) that the account has not enabled; one state read.
    pub async fn room_packs(client: &matrix_sdk::Client, account: matrix_domain::AccountId, scope: &matrix_domain::RoomScope) -> Result<Vec<StickerPack>, OperationError> {
        if scope.account_id != account {
            return Err(OperationError::WrongScope);
        }
        let id = OwnedRoomId::try_from(scope.room_id.as_str()).map_err(|_| OperationError::WrongScope)?;
        let state = timed_as(read_error, async { client.send(matrix_sdk::ruma::api::client::state::get_state_events::v3::Request::new(id.clone())).await }).await?;
        let events: Vec<Value> = state.room_state.iter().filter_map(|raw| serde_json::from_str(raw.json().get()).ok()).collect();
        let enabled = enabled_pairs(&read_rooms(client, read_error).await?);
        let mut packs = not_enabled(id.as_str(), &events, &enabled);
        for p in &mut packs {
            if p.name.is_empty() {
                p.name = p.id.rsplit('/').next().unwrap_or_default().to_owned();
            }
        }
        Ok(packs)
    }

    /// Packs enabled by the account (`m.image_pack.rooms`) plus those of the room itself, in that order, no duplicates.
    pub async fn packs(
        client: &matrix_sdk::Client,
        account: matrix_domain::AccountId,
        scope: &matrix_domain::RoomScope,
    ) -> Result<Vec<StickerPack>, OperationError> {
        use matrix_sdk::deserialized_responses::SyncOrStrippedState::Sync;
        use matrix_sdk::ruma::events::SyncStateEvent::Original;
        use matrix_sdk::ruma::events::room::image_pack::RoomImagePackEventContent;
        if scope.account_id != account {
            return Err(OperationError::WrongScope);
        }
        let current = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).map_err(|_| OperationError::WrongScope)?;
        let mut wanted: Vec<(OwnedRoomId, String, bool)> = Vec::new();
        if let Ok(Some(raw)) = client.account().account_data_raw(GlobalAccountDataEventType::from(ROOMS)).await
            && let Ok(data) = serde_json::from_str::<Value>(raw.json().get())
        {
            wanted.extend(enabled_pairs(&data).into_iter().filter_map(|(room, key)| Some((OwnedRoomId::try_from(room).ok()?, key, true))));
        }
        if let Some(room) = client.get_room(&current) {
            for raw in room.get_state_events_static::<RoomImagePackEventContent>().await.unwrap_or_default() {
                if let Ok(Sync(Original(e))) = raw.deserialize() {
                    wanted.push((current.clone(), e.state_key, false));
                }
            }
        }
        // Own packs in the order they were made (the list is in creation order), the others after them.
        if let Ok(Some(raw)) = client.account().account_data_raw(GlobalAccountDataEventType::from(PACK_ROOMS)).await {
            let order = pack_rooms_in(&serde_json::from_str(raw.json().get()).unwrap_or_default());
            wanted.sort_by_key(|(room, _, _)| order.iter().position(|r| r == room).unwrap_or(usize::MAX));
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let (mut read, mut failed) = (false, false);
        for (room_id, key, enabled) in wanted {
            if !seen.insert((room_id.clone(), key.clone())) {
                continue;
            }
            let content = match read_pack(client, &room_id, &key).await {
                Ok(content) => content,
                Err(e) => {
                    failed |= e == OperationError::Transport;
                    continue;
                }
            };
            read = true;
            let room_name = client.get_room(&room_id).and_then(|r| r.cached_display_name()).map(|n| n.to_string()).unwrap_or_default();
            if let Some(mut pack) = parse_pack(&format!("{room_id}/{key}"), &room_name, &content, can_edit(client, &room_id).await, enabled) {
                if pack.own && shareable(client, &room_id).await {
                    pack.shared = is_public(client, &room_id).await;
                    pack.link = client.user_id().map(|me| share_link(room_id.as_str(), me.server_name().as_str()));
                }
                out.push(pack);
            }
        }
        // With nothing read, an empty list would look like «no packs».
        if failed && !read { Err(OperationError::Transport) } else { Ok(out) }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        const ROOM: &str = "!r:fake.test";
        const JSON: &str = "application/json";

        /// The room state read gets the given answer; the account data read is a 404 (no enabled packs yet).
        async fn serve(status: u16, content_type: &'static str, body: &'static str, second: bool) -> String {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move {
                while let Ok((mut s, _)) = listener.accept().await {
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 8192];
                        let n = s.read(&mut buf).await.unwrap_or(0);
                        let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                        let path = head.split(' ').nth(1).unwrap_or("").to_owned();
                        let (status, content_type, body) = if path.contains("/login") {
                            (200, JSON, r#"{"user_id":"@a:fake.test","access_token":"t","device_id":"D"}"#)
                        } else if path.contains("/versions") {
                            (200, JSON, r#"{"versions":["v1.11"],"unstable_features":{}}"#)
                        } else if path.contains("/sync") && second {
                            (200, JSON, r#"{"next_batch":"1","account_data":{"events":[{"type":"m.image_pack.rooms","content":{"rooms":{"!r:fake.test":{"p":{},"z":{}}}}}]}}"#)
                        } else if path.contains("/sync") {
                            (200, JSON, r#"{"next_batch":"1","account_data":{"events":[{"type":"m.image_pack.rooms","content":{"rooms":{"!r:fake.test":{"p":{}}}}}]}}"#)
                        } else if path.contains("/state") && path.ends_with("/z") {
                            (200, JSON, r#"{"images":{"a":{"url":"mxc://fake.test/a"}}}"#)
                        } else if path.contains("/state") {
                            (status, content_type, body)
                        } else {
                            (404, JSON, r#"{"errcode":"M_NOT_FOUND","error":"x"}"#)
                        };
                        let reply = format!("HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        let _ = s.write_all(reply.as_bytes()).await;
                        let _ = s.shutdown().await;
                    });
                }
            });
            url
        }

        async fn read(status: u16, content_type: &'static str, body: &'static str) -> Result<usize, OperationError> {
            let client = signed_in(status, content_type, body, false).await;
            room_packs(&client, matrix_domain::AccountId::new(1), &scope()).await.map(|p| p.len())
        }

        /// The account enables one pack, whose state read gets the given answer; with `second` also a readable one, listed after it.
        async fn listed(status: u16, content_type: &'static str, body: &'static str, second: bool) -> Result<usize, OperationError> {
            let client = signed_in(status, content_type, body, second).await;
            client.sync_once(Default::default()).await.unwrap();
            packs(&client, matrix_domain::AccountId::new(1), &scope()).await.map(|p| p.len())
        }

        fn scope() -> matrix_domain::RoomScope {
            matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new(ROOM) }
        }

        async fn signed_in(status: u16, content_type: &'static str, body: &'static str, second: bool) -> matrix_sdk::Client {
            let client = matrix_sdk::Client::builder()
                .homeserver_url(serve(status, content_type, body, second).await)
                .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
                .request_config(matrix_sdk::config::RequestConfig::new().retry_limit(0)) // as the app: the retries are the app's
                .build()
                .await
                .unwrap();
            client.matrix_auth().login_username("@a:fake.test", "x").send().await.unwrap();
            client
        }

        #[tokio::test(flavor = "current_thread")]
        async fn a_room_packs_read_fails_in_a_way_the_app_can_tell_transient_from_permanent() {
            let cases: [(u16, &str, &str, Result<usize, OperationError>); 8] = [
                (502, "text/html", "<html>bad gateway</html>", Err(OperationError::Transport)),
                (503, JSON, r#"{"errcode":"M_UNKNOWN","error":"down"}"#, Err(OperationError::Transport)),
                (429, JSON, r#"{"errcode":"M_LIMIT_EXCEEDED","error":"slow","retry_after_ms":100}"#, Err(OperationError::InvalidInput)),
                (403, JSON, r#"{"errcode":"M_FORBIDDEN","error":"no"}"#, Err(OperationError::Forbidden)),
                (404, JSON, r#"{"errcode":"M_NOT_FOUND","error":"no"}"#, Err(OperationError::Unavailable)),
                (400, JSON, r#"{"errcode":"M_BAD_JSON","error":"bad"}"#, Err(OperationError::InvalidInput)),
                (200, "text/html", "<html>captive portal</html>", Err(OperationError::InvalidInput)),
                (200, JSON, "[]", Ok(0)),
            ];
            let mut wrong = Vec::new();
            for (status, content_type, body, want) in cases {
                let got = read(status, content_type, body).await;
                if got != want {
                    wrong.push(format!("{status} {body}: got {got:?}, want {want:?}"));
                }
            }
            assert!(wrong.is_empty(), "{wrong:#?}");
        }

        #[test]
        fn a_room_state_read_is_transient_only_for_network_timeout_and_5xx() {
            for status in [408, 500, 502, 503] {
                assert_eq!(read_status(status), None, "{status} is worth another read");
            }
            assert_eq!(read_status(403), Some(OperationError::Forbidden));
            assert_eq!(read_status(404), Some(OperationError::Unavailable));
            for status in [400, 401, 410, 413, 429] {
                assert_eq!(read_status(status), Some(OperationError::InvalidInput), "{status} stays failed");
            }
        }

        #[tokio::test]
        async fn a_pack_the_network_could_not_read_is_skipped_and_fails_the_list_only_when_none_was_read() {
            assert_eq!(listed(502, "text/html", "<html>Bad Gateway</html>", false).await, Err(OperationError::Transport));
            assert_eq!(listed(502, "text/html", "<html>Bad Gateway</html>", true).await, Ok(1), "the other pack still shows");
            // Gone for good (deleted, or a room left): the list is still good, without it.
            assert_eq!(listed(404, JSON, r#"{"errcode":"M_NOT_FOUND","error":"x"}"#, false).await, Ok(0));
            assert_eq!(listed(403, JSON, r#"{"errcode":"M_FORBIDDEN","error":"x"}"#, false).await, Ok(0));
        }

        #[test]
        fn room_packs_offer_only_valid_sticker_packs_not_yet_enabled() {
            let img = json!({"a": {"url": "mxc://s/a"}});
            let ev = |key: &str, content: Value| json!({"type": PACK, "state_key": key, "content": content});
            let state = vec![
                ev("on", json!({"images": img})),
                ev("new", json!({"pack": {"display_name": "GIF"}, "images": img})),
                ev("emoji", json!({"pack": {"usage": ["emoticon"]}, "images": img})),
                ev("gone", json!({})),
                json!({"type": "m.room.name", "state_key": "", "content": {"name": "x"}}),
            ];
            let enabled = vec![("!r:s".to_owned(), "on".to_owned()), ("!other:s".to_owned(), "new".to_owned())];
            let out = not_enabled("!r:s", &state, &enabled);
            assert_eq!(out.iter().map(|p| (p.id.as_str(), p.name.as_str(), p.stickers.len())).collect::<Vec<_>>(), [("!r:s/new", "GIF", 1)]);
        }

        /// Frames of noise do not compress: 30 frames of 480x360 weigh several MB.
        fn noise_gif() -> Vec<u8> {
            use image::{Delay, Frame, RgbaImage, codecs::gif};
            let mut out = Vec::new();
            {
                let mut enc = gif::GifEncoder::new_with_speed(&mut out, 30);
                let mut x = 0x1234_5678_u32;
                for _ in 0..30 {
                    let px: Vec<u8> = (0..480 * 360 * 4).map(|i| { x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); if i % 4 == 3 { 255 } else { (x >> 24) as u8 } }).collect();
                    enc.encode_frame(Frame::from_parts(RgbaImage::from_raw(480, 360, px).unwrap(), 0, 0, Delay::from_numer_denom_ms(50, 1))).unwrap();
                }
            }
            out
        }

        #[test]
        fn a_big_animation_goes_up_shrunk_under_the_pack_limit_in_plain_and_encrypted_rooms() {
            let gif = noise_gif();
            assert!(gif.len() > 4 * MAX_BYTES, "the fixture must be several MB: {}", gif.len());
            for encrypted in [false, true] {
                let up = reupload(gif.clone(), crate::sticker_anim::prepare(&gif), encrypted).unwrap().expect("a big animation is always uploaded again");
                assert!(up.bytes.len() <= MAX_BYTES, "encrypted={encrypted}: {} bytes", up.bytes.len());
                assert_eq!(up.mime, "image/gif");
                assert!(up.size.is_some_and(|(w, h)| w.max(h) <= SIDE));
            }
        }

        #[test]
        fn a_small_animation_keeps_its_mxc_when_plain_and_is_sent_again_unchanged_when_encrypted() {
            let gif = {
                use image::{Delay, Frame, RgbaImage, codecs::gif};
                let mut out = Vec::new();
                {
                    let mut enc = gif::GifEncoder::new(&mut out);
                    for (i, ms) in [30u32, 50].iter().enumerate() {
                        enc.encode_frame(Frame::from_parts(RgbaImage::from_pixel(40, 30, image::Rgba([i as u8 * 90, 9, 9, 255])), 0, 0, Delay::from_numer_denom_ms(*ms, 1))).unwrap();
                    }
                }
                out
            };
            assert!(gif.len() <= MAX_BYTES);
            let plain = reupload(gif.clone(), crate::sticker_anim::prepare(&gif), false).unwrap();
            assert!(plain.is_none());
            let enc = reupload(gif.clone(), crate::sticker_anim::prepare(&gif), true).unwrap().unwrap();
            assert_eq!((enc.bytes, enc.mime, enc.size), (gif, "image/gif", None));
        }

        #[test]
        fn a_still_file_over_the_pack_limit_is_refused_in_plain_and_encrypted_rooms() {
            let big = vec![0u8; MAX_BYTES + 1];
            for encrypted in [false, true] {
                let prep = crate::sticker_anim::StickerPrep::Static { warning: None };
                assert!(matches!(reupload(big.clone(), prep, encrypted), Err(OperationError::TooLarge)), "encrypted={encrypted}");
            }
        }

        #[test]
        fn an_encrypted_file_that_is_not_a_picture_is_unsupported_and_the_declared_size_decides_the_download() {
            let prep = crate::sticker_anim::StickerPrep::Static { warning: None };
            assert!(matches!(reupload(b"not a picture".to_vec(), prep, true), Err(OperationError::Unsupported)));
            assert_eq!(needs_download(Some(1000), false), Ok(false));
            assert_eq!((needs_download(Some(1000), true), needs_download(None, false)), (Ok(true), Ok(true)));
            assert_eq!(needs_download(Some(crate::sticker_anim::KEEP_MAX_BYTES + 1), false), Ok(true));
            assert_eq!(needs_download(Some(crate::media::MAX_MEDIA_BYTES + 1), true), Err(OperationError::TooLarge));
            assert_eq!(needs_download(Some(crate::media::MAX_MEDIA_BYTES + 1), false), Err(OperationError::TooLarge));
        }

        #[test]
        fn a_download_stopped_at_the_response_cap_is_too_large() {
            let capped = matrix_sdk::Error::Http(Box::new(matrix_sdk::HttpError::ResponseTooLarge { limit: 8 }));
            assert_eq!(fetch_error(&capped), OperationError::TooLarge);
            let other = matrix_sdk::Error::AuthenticationRequired;
            assert_ne!(fetch_error(&other), OperationError::TooLarge);
        }

        fn pack(json: &str) -> Value {
            serde_json::from_str(json).unwrap()
        }

        fn sticker(code: &str) -> Sticker {
            Sticker { shortcode: code.into(), body: "Ciao".into(), url: "mxc://x/a".into(), mimetype: Some("image/png".into()), width: Some(64), height: None, size: Some(900) }
        }

        #[test]
        fn a_gif_message_becomes_a_sticker_with_its_own_mxc_and_mimetype() {
            let event = pack(r#"{"type":"m.room.message","content":{"msgtype":"m.image","body":"Gatto Felice.gif","url":"mxc://x/gif","info":{"mimetype":"image/gif","w":320,"h":240,"size":12345}}}"#);
            let (sticker, file) = original_of(&event).unwrap();
            assert_eq!((sticker.url.as_str(), sticker.mimetype.as_deref(), sticker.shortcode.as_str()), ("mxc://x/gif", Some("image/gif"), "gatto_felice"));
            assert_eq!((sticker.width, sticker.height, sticker.size, file.is_none()), (Some(320), Some(240), Some(12345), true));
            let added = with_sticker(json!({}), &sticker).unwrap();
            assert_eq!(added["images"]["gatto_felice"]["url"], "mxc://x/gif");
            assert_eq!(added["images"]["gatto_felice"]["info"]["mimetype"], "image/gif");
            let animated_sticker = pack(r#"{"type":"m.sticker","content":{"body":"ok","url":"mxc://x/s","info":{"mimetype":"image/webp"}}}"#);
            assert_eq!(original_of(&animated_sticker).unwrap().0.mimetype.as_deref(), Some("image/webp"));
            assert!(original_of(&pack(r#"{"type":"m.room.message","content":{"msgtype":"m.text","body":"x","url":"mxc://x/a","info":{"mimetype":"image/gif"}}}"#)).is_none());
            assert!(original_of(&pack(r#"{"type":"m.sticker","content":{"body":"x","url":"https://x/a","info":{"mimetype":"image/gif"}}}"#)).is_none());
        }

        #[test]
        fn usage_filters_and_body_defaults_to_shortcode() {
            let sticker = pack(r#"{"images":{"ciao":{"url":"mxc://x/a","info":{"mimetype":"image/webp","w":512,"h":256,"size":7}},"b":{"url":"mxc://x/b","body":"Bi"},"bad":{"url":"https://x/c"}},"pack":{"display_name":"P","avatar_url":"mxc://x/av","usage":["sticker"]}}"#);
            let p = parse_pack("!r:x/k", "Stanza", &sticker, false, true).unwrap();
            assert_eq!((p.name.as_str(), p.stickers.len(), p.avatar.as_deref(), p.enabled), ("P", 2, Some("mxc://x/av"), true));
            assert_eq!(p.stickers[1].body, "ciao"); // map order: "b" < "bad" < "ciao"
            assert_eq!((p.stickers[1].width, p.stickers[1].size, p.stickers[1].mimetype.as_deref()), (Some(512), Some(7), Some("image/webp")));
            let emoji = pack(r#"{"images":{"a":{"url":"mxc://x/a"}},"pack":{"usage":["emoticon"]}}"#);
            assert!(parse_pack("k", "n", &emoji, true, true).is_none());
            let all = pack(r#"{"images":{"a":{"url":"mxc://x/a"}}}"#);
            assert_eq!(parse_pack("k", "Stanza", &all, false, false).unwrap().name, "Stanza");
        }

        #[test]
        fn malformed_content_never_panics_and_bad_entries_are_skipped() {
            for bad in ["null", "[]", "3", r#"{"images":7}"#, r#"{"images":[]}"#, r#"{"pack":{"display_name":"x"}}"#, "{}"] {
                assert!(parse_pack("k", "n", &pack(bad), true, true).is_none(), "{bad}");
            }
            // Entries: not an object, no url, numeric url, bad info types, emoticon-only image, huge width.
            let mixed = pack(r#"{"images":{"a":3,"b":{},"c":{"url":7},"d":{"url":"mxc://x/d","info":"no","body":5},"e":{"url":"mxc://x/e","usage":["emoticon"]},"f":{"url":"mxc://x/f","info":{"w":99999999999,"h":-1}}},"pack":"no"}"#);
            let p = parse_pack("k", "n", &mixed, false, false).unwrap();
            assert_eq!(p.stickers.iter().map(|s| s.shortcode.as_str()).collect::<Vec<_>>(), ["d", "f"]);
            assert_eq!((p.stickers[0].body.as_str(), p.stickers[0].mimetype.as_deref(), p.stickers[1].width, p.stickers[1].height), ("d", None, None, None));
            // An own pack with no sticker is kept (it can be filled); someone else's is not; a deleted one never.
            let empty = pack(r#"{"images":{},"pack":{"display_name":"Vuoto"}}"#);
            assert_eq!(parse_pack("k", "n", &empty, true, true).unwrap().stickers.len(), 0);
            assert!(parse_pack("k", "n", &empty, false, true).is_none());
        }

        #[test]
        fn adding_keeps_foreign_fields_refuses_duplicates_and_oversized_packs() {
            let base = pack(r#"{"images":{"a":{"url":"mxc://x/a","x.custom":1}},"pack":{"attribution":"me"},"x.other":true}"#);
            let added = with_sticker(base.clone(), &sticker("nuovo_1")).unwrap();
            assert_eq!(added["images"]["nuovo_1"], json!({"url": "mxc://x/a", "body": "Ciao", "info": {"w": 64, "size": 900, "mimetype": "image/png"}}));
            assert_eq!((&added["images"]["a"]["x.custom"], &added["pack"]["attribution"], &added["x.other"]), (&json!(1), &json!("me"), &json!(true)));
            assert_eq!(with_sticker(base.clone(), &sticker("a")).err(), Some(OperationError::InvalidInput));
            for bad in ["", "Maiuscola", "con spazio", "è", &"a".repeat(33)] {
                assert_eq!(with_sticker(base.clone(), &sticker(bad)).err(), Some(OperationError::InvalidInput), "{bad}");
            }
            assert_eq!(with_sticker(base.clone(), &Sticker { url: "https://x/a".into(), ..sticker("b") }).err(), Some(OperationError::InvalidInput));
            // Malformed content is replaced by a usable pack instead of failing.
            assert_eq!(with_sticker(pack("[]"), &sticker("b")).unwrap()["images"].as_object().unwrap().len(), 1);
            let mut full = base;
            let mut n = 0;
            while let Ok(next) = with_sticker(full.clone(), &sticker(&format!("s{n}"))) {
                (full, n) = (next, n + 1);
            }
            assert!(n > 300 && full.to_string().len() <= MAX_EVENT, "{n}");
        }

        #[test]
        fn free_shortcode_remove_rename_and_validation() {
            let base = pack(r#"{"images":{"a":{"url":"mxc://x/a"},"a_2":{"url":"mxc://x/b"}}}"#);
            assert_eq!((free_shortcode(&base, "b"), free_shortcode(&base, "a")), ("b".into(), "a_3".into()));
            let long = "a".repeat(32);
            let taken = pack(&format!(r#"{{"images":{{"{long}":{{"url":"mxc://x/a"}}}}}}"#));
            assert!(valid_shortcode(&free_shortcode(&taken, &long)));
            let (rest, moved) = without_sticker(base.clone(), "k", "a");
            assert_eq!((rest["images"].as_object().unwrap().len(), moved.unwrap().url.as_str()), (1, "mxc://x/a"));
            assert!(without_sticker(base.clone(), "k", "zz").1.is_none());
            let swapped = renamed_sticker(base.clone(), "a", "b").unwrap();
            assert_eq!((swapped["images"]["b"]["url"].as_str(), swapped["images"].get("a")), (Some("mxc://x/a"), None));
            for (from, to, err) in [("a", "a_2", OperationError::InvalidInput), ("a", "", OperationError::InvalidInput), ("a", "No Good", OperationError::InvalidInput), ("zz", "c", OperationError::Unavailable)] {
                assert_eq!(renamed_sticker(base.clone(), from, to).err(), Some(err), "{from} -> {to:?}");
            }
            let named = renamed(base, "Nuovo");
            assert_eq!((named["pack"]["display_name"].as_str(), named["images"].as_object().unwrap().len()), (Some("Nuovo"), 2));
            assert_eq!(renamed(pack("7"), "N")["images"], json!({}));
            assert!(valid_shortcode("ciao_1") && !valid_shortcode("") && !valid_shortcode("Ciao") && !valid_shortcode("a-b"));
            assert_eq!((shortcode_from(" Gatto Felice!.png "), shortcode_from("àè"), shortcode_from(&"x".repeat(50)).len()), ("gatto_felice_png".into(), "sticker".into(), 32));
        }

        #[test]
        fn hidden_rooms_are_the_listed_ones_the_old_library_and_the_new_ones_without_doubles() {
            let id = |s: &str| OwnedRoomId::try_from(s).unwrap();
            let listed = json!({"rooms": ["!a:x", "bad", 3, "!b:x"]});
            assert_eq!(pack_rooms_in(&listed), [id("!a:x"), id("!b:x")]);
            for bad in [Value::Null, json!({}), json!({"rooms": "!a:x"}), json!([1])] {
                assert!(pack_rooms_in(&bad).is_empty(), "{bad}");
            }
            let set = hidden_set(&listed, Some(id("!old:x")), &[id("!new:x"), id("!a:x")]);
            assert_eq!(set, [id("!a:x"), id("!b:x"), id("!old:x"), id("!new:x")].into_iter().collect());
            assert!(hidden_set(&Value::Null, None, &[]).is_empty(), "a plain chat is never hidden");
        }

        #[test]
        fn a_pack_room_is_added_once_and_bad_data_starts_a_list() {
            let one = pack_rooms_with(&Value::Null, "!a:x");
            assert_eq!(one, json!({"rooms": ["!a:x"]}));
            assert_eq!(pack_rooms_with(&pack_rooms_with(&one, "!b:x"), "!a:x"), json!({"rooms": ["!a:x", "!b:x"]}));
        }

        #[test]
        fn an_address_or_a_link_names_the_room_to_join_through() {
            let ok = |s: &str, target: &str, via: &[&str]| assert_eq!(room_target(s), Ok((target.to_owned(), via.iter().map(|v| v.to_string()).collect())), "{s}");
            ok(" #pack:s.org ", "#pack:s.org", &[]);
            ok("!id:s.org", "!id:s.org", &[]);
            ok("https://matrix.to/#/!id:s.org?via=a.org&via=b.org", "!id:s.org", &["a.org", "b.org"]);
            ok("https://matrix.to/#/%23pack:s.org", "#pack:s.org", &[]);
            ok("matrix:roomid/id:s.org?via=a.org", "!id:s.org", &["a.org"]);
            for bad in ["", "pack", "@u:s.org", "https://matrix.to/#/@u:s.org", "https://evil.invalid/#/!id:s.org", "http://matrix.to/#/!id:s.org"] {
                assert_eq!(room_target(bad), Err(OperationError::InvalidInput), "{bad}");
            }
        }

        #[test]
        fn the_pack_of_a_room_is_the_plain_one_else_the_first_and_never_own() {
            let ev = |key: &str, content: Value| json!({"type": PACK, "state_key": key, "content": content});
            let image = json!({"a": {"url": "mxc://x/a"}});
            let state = [ev("z", json!({"images": image, "pack": {"display_name": "Z"}})), ev("", json!({"images": image, "pack": {"display_name": "Plain"}}))];
            let pack = choose_pack("!r:x", &state).unwrap();
            assert_eq!((pack.id.as_str(), pack.name.as_str(), pack.own, pack.stickers.len()), ("!r:x/", "Plain", false, 1));
            assert_eq!(choose_pack("!r:x", &state[..1]).unwrap().id, "!r:x/z");
            assert_eq!(choose_pack("!r:x", &[ev("", json!({"images": {}}))]), Err(OperationError::Empty));
            for none in [vec![], vec![ev("", json!({}))], vec![json!({"type": "m.room.name", "state_key": "", "content": {"name": "x"}})]] {
                assert_eq!(choose_pack("!r:x", &none), Err(OperationError::Unavailable));
            }
        }

        #[test]
        fn only_a_room_read_only_for_me_counts_as_a_pack_room() {
            let state = |content: Value| vec![json!({"type": "m.room.power_levels", "state_key": "", "content": content})];
            assert!(read_only_for(&state(pack_power_levels()), "@bob:x"));
            assert!(!read_only_for(&state(json!({"users_default": 0})), "@bob:x"), "a chat: everyone writes");
            assert!(!read_only_for(&state(json!({"events_default": 50, "users": {"@bob:x": 50}})), "@bob:x"), "my level is enough");
            assert!(read_only_for(&state(json!({"events_default": 50, "users": {"@bob:x": 49}})), "@bob:x"));
            assert!(!read_only_for(&[], "@bob:x"), "no levels: not a pack room");
        }

        #[test]
        fn pack_rooms_give_everything_to_the_author_alone() {
            let levels = pack_power_levels();
            for key in ["state_default", "events_default", "invite", "kick", "ban", "redact"] {
                assert_eq!(levels[key], 100, "{key}");
            }
            assert_eq!((levels["users_default"].as_i64(), levels["events"][PACK].as_i64()), (Some(0), Some(100)));
        }

        #[test]
        fn rooms_merge_keeps_other_packs_and_survives_bad_data() {
            let data = pack(r#"{"rooms":{"!a:x":{"p1":{},"p2":{}},"!b:x":{"q":{}}},"x.keep":1}"#);
            let on = rooms_with(data.clone(), "!c:x", "n", true);
            assert_eq!(enabled_pairs(&on).len(), 4);
            assert_eq!(on["x.keep"], 1);
            assert_eq!(rooms_with(on.clone(), "!c:x", "n", true), on); // twice is the same
            let off = rooms_with(rooms_with(data.clone(), "!a:x", "p1", false), "!b:x", "q", false);
            assert_eq!(enabled_pairs(&off), [("!a:x".to_owned(), "p2".to_owned())]);
            assert!(off["rooms"].get("!b:x").is_none());
            for bad in ["null", "[]", r#"{"rooms":3}"#, r#"{"rooms":{"!a:x":7}}"#] {
                assert_eq!(enabled_pairs(&rooms_with(pack(bad), "!a:x", "p", true)), [("!a:x".to_owned(), "p".to_owned())], "{bad}");
                assert!(enabled_pairs(&rooms_with(pack(bad), "!a:x", "p", false)).is_empty(), "{bad}");
            }
        }

        fn ready(data: &[u8], fill: bool) -> Result<Prepared, OperationError> {
            let (w, h, rgba) = decode(data)?;
            prepare(w, h, &rgba, fill)
        }

        fn png(w: u32, h: u32, noise: bool) -> Vec<u8> {
            use image::ImageEncoder as _;
            let mut seed = 1u32;
            let picture = image::RgbaImage::from_fn(w, h, |x, y| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if noise { image::Rgba([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8, 255]) } else { image::Rgba([x as u8, y as u8, 9, 255]) }
            });
            let mut out = Vec::new();
            image::codecs::png::PngEncoder::new(&mut out).write_image(&picture, w, h, image::ExtendedColorType::Rgba8).unwrap();
            out
        }

        #[test]
        fn pictures_become_a_bounded_square_with_transparent_sides_or_a_centre_cut() {
            let fit = ready(&png(1000, 500, false), false).unwrap();
            assert_eq!((fit.side, fit.rgba.len()), (512, 512 * 512 * 4));
            let alpha = |p: &Prepared, x: u32, y: u32| p.rgba[((y * p.side + x) * 4 + 3) as usize];
            assert_eq!((alpha(&fit, 256, 10), alpha(&fit, 256, 256), alpha(&fit, 256, 500)), (0, 255, 0));
            let fill = ready(&png(1000, 500, false), true).unwrap();
            assert_eq!((fill.side, alpha(&fill, 250, 10)), (500, 255)); // the 500 px centre, not enlarged
            // Small pictures are never enlarged.
            assert_eq!(ready(&png(40, 20, false), false).unwrap().side, 40);
            // Noise does not compress: the side drops until the file is under the soft limit.
            let noisy = ready(&png(600, 600, true), false).unwrap();
            assert!(noisy.side < 512 && noisy.png.len() <= SOFT_BYTES, "{} {}", noisy.side, noisy.png.len());
            assert_eq!(ready(b"not a picture", false).err(), Some(OperationError::InvalidInput));
            assert_eq!(ready(&[], true).err(), Some(OperationError::InvalidInput));
            assert_eq!(prepare(2, 2, &[0; 3], false).err(), Some(OperationError::InvalidInput));
        }

        /// A GIF of the pack that is a video goes out as a silent looping `m.video`, with the marks other clients read.
        #[test]
        fn a_video_of_the_gif_pack_is_sent_as_a_marked_m_video() {
            let s = Sticker { mimetype: Some("video/mp4".into()), ..sticker("a") };
            let json = video_content_of(&s).expect("a video").unwrap();
            assert_eq!((&json["msgtype"], &json["url"], &json["info"]["mimetype"], &json["info"]["size"]), (&json!("m.video"), &json!("mxc://x/a"), &json!("video/mp4"), &json!(900)));
            for mark in ["fi.mau.gif", "fi.mau.loop", "fi.mau.autoplay", "fi.mau.hide_controls", "fi.mau.no_audio"] {
                assert_eq!(json["info"][mark], true, "{mark}");
            }
            assert!(crate::clip::is_marked(&json));
            assert!(video_content_of(&sticker("a")).is_none(), "a picture stays an m.sticker");
        }

        #[test]
        fn a_video_message_can_be_saved_as_a_gif() {
            let event = json!({"type": "m.room.message", "content": {"msgtype": "m.video", "body": "Cat Jump.mp4", "url": "mxc://x/v", "info": {"mimetype": "video/mp4", "size": 10, "w": 64, "h": 48}}});
            let (got, file) = original_of(&event).expect("a video");
            assert_eq!((got.url.as_str(), got.mimetype.as_deref(), got.shortcode.as_str(), file.is_none()), ("mxc://x/v", Some("video/mp4"), "cat_jump", true));
        }

        #[test]
        fn a_video_too_long_to_save_is_not_called_too_large() {
            let mut long = include_bytes!("../tests/fixtures/gif_sound.mp4").to_vec();
            let at = long.windows(4).position(|w| w == b"mvhd").unwrap() + 4;
            long[at + 12..at + 16].copy_from_slice(&1000u32.to_be_bytes());
            long[at + 16..at + 20].copy_from_slice(&11_000u32.to_be_bytes());
            let error = silenced(&long, false).err().expect("refused");
            assert_ne!(error, OperationError::TooLarge);
        }

        /// A room with the account's GIF pack and three video/GIF messages; every request is noted, the pack write sticks
        /// (unless `refuse` is set).
        async fn gif_library(log: std::sync::Arc<std::sync::Mutex<Vec<String>>>, refuse: std::sync::Arc<std::sync::atomic::AtomicBool>) -> matrix_sdk::Client {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let pack = std::sync::Arc::new(std::sync::Mutex::new(json!({})));
            tokio::spawn(async move {
                while let Ok((mut s, _)) = listener.accept().await {
                    let (log, refuse, pack) = (log.clone(), refuse.clone(), pack.clone());
                    tokio::spawn(async move {
                        let mut req = Vec::new();
                        let mut buf = [0u8; 65536];
                        let (head_len, body_len) = loop {
                            let n = s.read(&mut buf).await.unwrap_or(0);
                            if n == 0 { return; }
                            req.extend_from_slice(&buf[..n]);
                            let Some(at) = req.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                            let head = String::from_utf8_lossy(&req[..at]).to_lowercase();
                            let len = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                            if req.len() >= at + 4 + len { break (at + 4, len); }
                        };
                        let head = String::from_utf8_lossy(&req[..head_len]).into_owned();
                        let (method, path) = (head.split(' ').next().unwrap_or("").to_owned(), head.split(' ').nth(1).unwrap_or("").split('?').next().unwrap_or("").to_owned());
                        let message = |msgtype: &str, name: &str, mime: &str, size: usize| json!({"type": "m.room.message", "event_id": format!("${name}"), "sender": "@b:fake.test", "origin_server_ts": 1, "room_id": ROOM,
                            "content": {"msgtype": msgtype, "body": name, "url": format!("mxc://fake.test/{name}"), "info": {"mimetype": mime, "size": size}}}).to_string().into_bytes();
                        let ok = |v: Value| (200, v.to_string().into_bytes());
                        let (status, body) = if path.ends_with("/login") {
                            ok(json!({"user_id": "@a:fake.test", "access_token": "t", "device_id": "D"}))
                        } else if path.ends_with("/versions") {
                            ok(json!({"versions": ["v1.11"], "unstable_features": {}}))
                        } else if path.ends_with("/sync") {
                            let state = |kind: &str, key: &str, content: Value| json!({"type": kind, "state_key": key, "content": content, "sender": "@a:fake.test", "event_id": format!("${kind}"), "origin_server_ts": 1});
                            ok(json!({"next_batch": "1", "rooms": {"join": {ROOM: {"state": {"events": [
                                state("m.room.create", "", json!({"creator": "@a:fake.test", "room_version": "10"})),
                                state("m.room.member", "@a:fake.test", json!({"membership": "join"})),
                                state("m.room.power_levels", "", json!({"users": {"@a:fake.test": 100}}))]}}}}}))
                        } else if path.contains("/account_data/") && path.ends_with(ROOMS) {
                            ok(json!({"rooms": {ROOM: {GIF_KEY: {}}}}))
                        } else if path.contains("/event/") {
                            let (kind, name, mime, size) = match path.rsplit('/').next().unwrap_or("") {
                                p if p.ends_with("clip") => ("m.video", "clip", "video/mp4", 12_483),
                                p if p.ends_with("anim") => ("m.image", "anim", "image/gif", 1_000),
                                p if p.ends_with("huge") => ("m.video", "huge", "video/mp4", 50 << 20),
                                _ => ("m.video", "junk", "video/mp4", 5),
                            };
                            (200, message(kind, name, mime, size))
                        } else if path.contains("/media/") && path.contains("/download/") {
                            log.lock().unwrap().push("download".into());
                            if path.ends_with("junk") { (200, b"junk!".to_vec()) } else { (200, include_bytes!("../tests/fixtures/gif_sound.mp4").to_vec()) }
                        } else if path.ends_with("/media/config") {
                            ok(json!({"m.upload.size": 100_000_000}))
                        } else if path.contains("/media/") && path.ends_with("/upload") {
                            log.lock().unwrap().push("upload".into());
                            ok(json!({"content_uri": "mxc://fake.test/copy"}))
                        } else if path.contains("/state/") && method == "PUT" {
                            if refuse.load(std::sync::atomic::Ordering::SeqCst) {
                                (500, br#"{"errcode":"M_UNKNOWN","error":"x"}"#.to_vec())
                            } else {
                                log.lock().unwrap().push("write".into());
                                *pack.lock().unwrap() = serde_json::from_slice(&req[head_len..head_len + body_len]).unwrap();
                                ok(json!({"event_id": "$w"}))
                            }
                        } else if path.contains("/state/") {
                            ok(pack.lock().unwrap().clone())
                        } else {
                            (404, br#"{"errcode":"M_NOT_FOUND","error":"x"}"#.to_vec())
                        };
                        let reply = format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = s.write_all(reply.as_bytes()).await;
                        let _ = s.write_all(&body).await;
                        let _ = s.shutdown().await;
                    });
                }
            });
            let client = matrix_sdk::Client::builder()
                .homeserver_url(url)
                .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
                .request_config(matrix_sdk::config::RequestConfig::new().retry_limit(0))
                .build()
                .await
                .unwrap();
            client.matrix_auth().login_username("@a:fake.test", "x").send().await.unwrap();
            client.sync_once(Default::default()).await.unwrap();
            client
        }

        fn add(event: &str) -> PackEdit {
            PackEdit::AddMessage { pack: None, default_name: "Stickers".into(), room: ROOM.into(), event: format!("${event}"), gif: true }
        }

        #[tokio::test]
        async fn a_video_or_gif_added_twice_is_in_the_pack_once() {
            let log: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
            let refuse: std::sync::Arc<std::sync::atomic::AtomicBool> = Default::default();
            let client = gif_library(log.clone(), refuse.clone()).await;
            let seen = || std::mem::take(&mut *log.lock().unwrap());
            // A clip with sound goes up again without it.
            assert_eq!(super::edit(&client, add("clip")).await, Ok(()));
            assert_eq!(seen(), ["download", "upload", "write"]);
            // The pack can be shared: the original's address must not be in it.
            let written = super::read_pack(&client, &ROOM.try_into().unwrap(), GIF_KEY).await.unwrap().to_string();
            assert!(written.contains("mxc://fake.test/copy") && !written.contains("mxc://fake.test/clip"), "{written}");
            assert_eq!(super::edit(&client, add("clip")).await, Ok(()));
            assert_eq!(seen(), Vec::<String>::new(), "already there: nothing read, sent or written");
            // A small GIF keeps its mxc.
            assert_eq!(super::edit(&client, add("anim")).await, Ok(()));
            assert_eq!(seen(), ["write"]);
            assert_eq!(super::edit(&client, add("anim")).await, Ok(()));
            assert_eq!(seen(), Vec::<String>::new());
        }

        #[tokio::test]
        async fn a_clip_over_the_limit_unreadable_or_refused_leaves_the_pack_as_it_was() {
            use std::sync::atomic::Ordering::SeqCst;
            let log: std::sync::Arc<std::sync::Mutex<Vec<String>>> = Default::default();
            let refuse: std::sync::Arc<std::sync::atomic::AtomicBool> = Default::default();
            let client = gif_library(log.clone(), refuse.clone()).await;
            let seen = || std::mem::take(&mut *log.lock().unwrap());
            assert_eq!(super::edit(&client, add("huge")).await, Err(OperationError::TooLarge));
            assert_eq!(seen(), Vec::<String>::new());
            assert_eq!(super::edit(&client, add("junk")).await, Err(OperationError::Unsupported));
            assert_eq!(seen(), ["download"]);
            refuse.store(true, SeqCst);
            assert!(super::edit(&client, add("anim")).await.is_err(), "the server refused the write");
            refuse.store(false, SeqCst);
            assert_eq!(super::edit(&client, add("anim")).await, Ok(()), "a failed save is not remembered as done");
            assert_eq!(seen(), ["write"]);
        }

        #[test]
        fn sticker_event_has_plain_url_and_no_file() {
            let s = sticker("a");
            let json = serde_json::to_value(content_of(&s).unwrap()).unwrap();
            assert_eq!(json["url"], "mxc://x/a");
            assert_eq!(json["body"], "Ciao");
            assert_eq!(json["info"]["size"], 900);
            assert!(json.get("file").is_none());
            let bad = Sticker { url: "https://x/a".into(), ..s };
            assert_eq!(content_of(&bad).err(), Some(OperationError::InvalidInput));
        }
    }
}

#[cfg(feature = "sdk")]
pub use sdk::{Prepared, decode, prepare};
#[cfg(feature = "sdk")]
pub(crate) use sdk::{EditQueue, content_of, edit, hidden_rooms, packs, preview, room_packs, video_content_of};
#[cfg(all(test, feature = "sdk"))]
pub(crate) use sdk::forget_made;

#[cfg(test)]
mod gif_pack_tests {
    use super::*;

    fn pack(id: &str, name: &str) -> StickerPack {
        StickerPack { id: id.into(), name: name.into(), avatar: None, own: true, enabled: true, stickers: vec![], shared: None, link: None }
    }

    #[test]
    fn the_gif_pack_is_told_by_its_key_even_renamed() {
        let id = format!("!a:s/{GIF_KEY}");
        assert!(is_gif_pack(&id));
        assert!(is_gif_pack(&pack(&id, "Le mie animazioni").id));
        assert!(!is_gif_pack("!a:s/"));
        assert!(!is_gif_pack("!a:s/other"));
    }

    #[test]
    fn tabs_split_gif_from_sticker_packs() {
        let all = vec![pack("!a:s/", "Gatti"), pack(&format!("!b:s/{GIF_KEY}"), "Rinominato"), pack("!c:s/", "GIF")];
        let names = |gif| packs_of_kind(all.clone(), gif).into_iter().map(|p| p.name).collect::<Vec<_>>();
        assert_eq!(names(true), ["Rinominato"]);
        assert_eq!(names(false), ["Gatti", "GIF"]);
    }
}
