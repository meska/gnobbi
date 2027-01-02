//! Forwarding a message to other rooms (MSC4553, unstable prefix `org.matrix.msc4553.forwarded`).
//! The mark itself (`shown`, `is_forwarded`, `current`) lives in `gnobbi_nse::forwarded`, shared with the push text.
//! `build` is the pure part (JSON in, JSON out); `forward` sends through the room's SDK send queue.
use serde_json::{Map, Value, json};

/// The unstable name of `m.forwarded`; the older MSC2723 and the stable name are only read.
pub use gnobbi_nse::forwarded::{FORWARDED, FORWARDED_KEYS, current, is_forwarded, shown};
use gnobbi_nse::forwarded::forwarded_ref;
const MESSAGE: &str = "m.room.message";
const STICKER: &str = "m.sticker";
const MEDIA: [&str; 4] = ["m.image", "m.video", "m.audio", "m.file"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardError {
    /// A state event, a message not decrypted yet, a redaction, an unsent echo, a type MSC4553 leaves out.
    NotForwardable,
    /// The destination room is not known to this account.
    UnknownRoom,
    /// The plain media could not be fetched or the queue refused the message.
    Transport,
}

/// The event to forward, as the timeline holds it.
pub struct Source<'a> {
    pub room_id: &'a str,
    pub event_id: &'a str,
    pub sender: &'a str,
    pub origin_server_ts: u64,
    pub event_type: &'a str,
    /// `content` of the original event (decrypted).
    pub content: &'a Value,
    /// `content` of the latest edit event, if the message was edited.
    pub edit: Option<&'a Value>,
}

/// Where the bytes of a media message come from.
#[derive(Debug, Clone, PartialEq)]
pub enum Origin {
    /// `mxc://` URI of a plain upload.
    Plain(String),
    /// The `file` object (`EncryptedFile`) of an encrypted upload.
    Encrypted(Value),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Forward {
    /// Queue this event as is.
    Send { event_type: &'static str, content: Value },
    /// Media whose upload cannot be reused (plain into an encrypted room, encrypted into a plain one): download `source`
    /// (decrypted by the SDK), upload it again as a new attachment. `content` is the event to send without `url`, `file`
    /// and `info`: its text becomes the caption, its marker an extra field; `info` and the `thumbnail` carry the metadata over.
    Reupload { source: Origin, thumbnail: Option<(Origin, Value)>, mime: String, info: Value, content: Value },
}

/// The content of the forwards and video GIFs this run queued, by transaction id: until the server echoes the event the timeline holds a
/// local item with no raw JSON to read the mark from (same idea as `sending::sent_album`). Bounded: an older entry only
/// costs the label of a message that is already gone from the queue.
/// shortcut: in memory, so after a restart the bubble of a queued forward shows the fallback until the server echoes it (the
/// row is right, see `sending::queued_text`); read `send_queue().local_echoes()` to fix.
#[cfg(feature = "sdk")]
static QUEUED: std::sync::Mutex<Vec<(String, Value)>> = std::sync::Mutex::new(Vec::new());

#[cfg(feature = "sdk")]
pub(crate) fn remember(transaction_id: &str, content: &Value) {
    let mut queued = QUEUED.lock().unwrap_or_else(|e| e.into_inner());
    if queued.len() >= 64 {
        queued.remove(0);
    }
    queued.push((transaction_id.to_owned(), content.clone()));
}

/// The content of a forward or video GIF this run queued (see `QUEUED`).
#[cfg(feature = "sdk")]
pub fn queued_content(transaction_id: &str) -> Option<Value> {
    QUEUED.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(t, _)| t == transaction_id).map(|(_, c)| c.clone())
}

/// What the UI asks before offering «Forward»: an `m.room.message` of a forwardable kind with its payload
/// still readable, or an `m.sticker`.
pub fn can_forward(event_type: &str, content: &Value) -> bool {
    let has = |key: &str| content.get(key).is_some_and(Value::is_string);
    match event_type {
        STICKER => has("url"),
        MESSAGE => match content.get("msgtype").and_then(Value::as_str) {
            Some("m.text" | "m.notice" | "m.emote") => has("body"),
            Some("m.location") => has("geo_uri"),
            Some(t) if MEDIA.contains(&t) => has("url") || content.get("file").is_some_and(Value::is_object),
            _ => false,
        },
        _ => false,
    }
}

/// The message type a forwarded message shows (see `shown`); `None` when it is not forwarded or its content does not read.
pub fn shown_message(content: &Value) -> Option<matrix_sdk::ruma::events::room::message::MessageType> {
    serde_json::from_value::<matrix_sdk::ruma::events::room::message::RoomMessageEventContent>(shown(content)?).ok().map(|c| c.msgtype)
}

/// The content to send to a room, or the upload to do first. `dest_encrypted`: the destination is an E2EE room.
pub fn build(source: &Source, dest_encrypted: bool) -> Result<Forward, ForwardError> {
    let event_type = match source.event_type {
        MESSAGE => MESSAGE,
        STICKER => STICKER,
        _ => return Err(ForwardError::NotForwardable),
    };
    // A forward of a forward keeps the first attribution and the text it shows; an edit replaces both (its own mark counts, if it has one).
    let current = current(source.content, source.edit);
    let shown_content = shown(current);
    let latest = shown_content.as_ref().unwrap_or(current);
    if !can_forward(source.event_type, latest) {
        return Err(ForwardError::NotForwardable);
    }
    let mut inner = original_content(source, latest, shown_content.is_none());
    let msgtype = inner.get("msgtype").and_then(Value::as_str).unwrap_or_default().to_owned();
    let mut forwarded = Map::new();
    match forwarded_ref(current) {
        Some(old) => {
            for key in ["event_id", "room_id", "sender", "origin_server_ts"] {
                // The time is a number or nothing: whatever else a received mark holds does not travel on.
                forwarded.extend(old.get(key).filter(|v| key != "origin_server_ts" || v.is_u64()).map(|v| (key.to_owned(), v.clone())));
            }
        }
        None => forwarded.extend([
            ("event_id".into(), json!(source.event_id)),
            ("room_id".into(), json!(source.room_id)),
            ("sender".into(), json!(source.sender)),
            ("origin_server_ts".into(), json!(source.origin_server_ts)),
        ]),
    }
    let media = MEDIA.contains(&msgtype.as_str());
    let origin = |file: &str, url: &str| match (inner.get(file), text(&inner, url)) {
        (Some(f), _) if f.is_object() => Some(Origin::Encrypted(f.clone())),
        (_, Some(u)) => Some(Origin::Plain(u.to_owned())),
        _ => None,
    };
    let reupload = origin("file", "url").filter(|o| media && matches!((o, dest_encrypted), (Origin::Plain(_), true) | (Origin::Encrypted(_), false)));
    let thumbnail = reupload.is_some().then(|| origin_in(&inner["info"])).flatten();
    let info = inner.get("info").cloned().unwrap_or(json!({}));
    if reupload.is_some() {
        // The new upload has its own `url` or `file`: the old source, with its key, goes nowhere, nor do its thumbnails.
        let map = inner.as_object_mut().expect("content is an object");
        map.remove("url");
        map.remove("file");
        if let Some(info) = map.get_mut("info").and_then(Value::as_object_mut) {
            info.retain(|k, _| !k.starts_with("thumbnail_"));
        }
    }
    if (msgtype == "m.location" || event_type == STICKER)
        && let Some(info) = inner.get_mut("info").and_then(Value::as_object_mut)
    {
        // A thumbnail follows the room: a plain one never into an encrypted room, a file with its key never into a plain one.
        info.remove(if dest_encrypted { "thumbnail_url" } else { "thumbnail_file" });
        if !info.contains_key("thumbnail_url") && !info.contains_key("thumbnail_file") {
            info.remove("thumbnail_info");
        }
    }
    forwarded.insert("content".into(), inner.clone());
    let mut top = inner;
    apply_fallback(&mut top, &forwarded);
    let top = top.as_object_mut().expect("content is an object");
    top.insert("m.mentions".into(), json!({}));
    top.insert(FORWARDED.into(), Value::Object(forwarded));
    if reupload.is_some() {
        top.remove("info");
    }
    let content = Value::Object(std::mem::take(top));
    Ok(match reupload {
        Some(source) => {
            let mime = info["mimetype"].as_str().unwrap_or("application/octet-stream").to_owned();
            Forward::Reupload { source, thumbnail, mime, info, content }
        }
        None => Forward::Send { event_type, content },
    })
}

/// The thumbnail of a media `info` with its description, where to download it.
fn origin_in(info: &Value) -> Option<(Origin, Value)> {
    let origin = match (info.get("thumbnail_file"), text(info, "thumbnail_url")) {
        (Some(f), _) if f.is_object() => Origin::Encrypted(f.clone()),
        (_, Some(u)) => Origin::Plain(u.to_owned()),
        _ => return None,
    };
    Some((origin, info.get("thumbnail_info").cloned().unwrap_or(json!({}))))
}

/// The content without relation, mentions, forward marks and, for a reply, its quoted first line.
fn original_content(source: &Source, latest: &Value, strip_quote: bool) -> Value {
    let mut content = latest.clone();
    let Some(map) = content.as_object_mut() else { return content };
    // The first line of a reply is quoted only when the event was a reply.
    let was_reply = strip_quote && source.content["m.relates_to"]["m.in_reply_to"].is_object();
    for key in ["m.relates_to", "m.mentions", "m.new_content"].into_iter().chain(FORWARDED_KEYS) {
        map.remove(key);
    }
    if was_reply {
        if let Some(Value::String(body)) = map.get_mut("body") {
            let rest = body.lines().skip_while(|l| l.starts_with('>')).skip_while(|l| l.is_empty());
            *body = rest.collect::<Vec<_>>().join("\n");
        }
        if let Some(Value::String(html)) = map.get_mut("formatted_body")
            && let Some(end) = html.find("</mx-reply>")
            && html.starts_with("<mx-reply>")
        {
            html.drain(..end + "</mx-reply>".len());
        }
    }
    content
}

fn text<'a>(content: &'a Value, key: &str) -> Option<&'a str> {
    content.get(key).and_then(Value::as_str)
}

/// Media caption: the body when a `filename` says the body is not the file name.
fn caption(content: &Value) -> Option<&str> {
    let (filename, body) = (text(content, "filename")?, text(content, "body")?);
    (filename != body && !body.is_empty()).then_some(body)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\n', "<br>")
}

/// `matrix:` URI part: an identifier without its sigil, percent-encoded.
fn uri_id(id: &str) -> String {
    id.get(1..).unwrap_or_default().bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-._~:".contains(&b) { out.push(b as char) } else { out.push_str(&format!("%{b:02X}")) }
        out
    })
}

/// MSC4553 text/HTML fallback for clients that do not know the forward. Stickers, locations and unknown
/// types keep their own body; an emote becomes a text that names the actor.
fn apply_fallback(top: &mut Value, forwarded: &Map<String, Value>) {
    let (Some(sender), Some(room), Some(event)) = (
        forwarded.get("sender").and_then(Value::as_str),
        forwarded.get("room_id").and_then(Value::as_str),
        forwarded.get("event_id").and_then(Value::as_str),
    ) else {
        return;
    };
    let msgtype = text(top, "msgtype").unwrap_or_default().to_owned();
    let is_media = MEDIA.contains(&msgtype.as_str());
    if !(is_media || matches!(msgtype.as_str(), "m.text" | "m.notice" | "m.emote")) {
        return;
    }
    let via = sender.split_once(':').map_or(String::new(), |(_, server)| format!("?via={server}"));
    let permalink = format!("matrix:roomid/{}/e/{}{via}", uri_id(room), uri_id(event));
    let sender_link = format!("matrix:u/{}", uri_id(sender));
    // The quoted part: the text, or the caption of a media message (a file name is not quoted).
    let (quoted, quoted_html) = if is_media {
        let caption = caption(top).map(str::to_owned);
        let html = caption.as_deref().map(|c| match (text(top, "format"), text(top, "formatted_body")) {
            (Some("org.matrix.custom.html"), Some(html)) => html.to_owned(),
            _ => escape(c),
        });
        (caption, html)
    } else {
        let body = text(top, "body").unwrap_or_default().to_owned();
        let html = match (text(top, "format"), text(top, "formatted_body")) {
            (Some("org.matrix.custom.html"), Some(html)) => html.to_owned(),
            _ => escape(&body),
        };
        (Some(body), Some(html))
    };
    let emote = msgtype == "m.emote";
    let quoted = quoted.filter(|q| !q.is_empty()).map(|q| if emote { format!("{sender} {q}") } else { q });
    let quoted_html = quoted.as_ref().and(quoted_html).map(|h| {
        if emote {
            format!("<em><strong><a href=\"{}\">{}</a></strong> {h}</em>", escape(&sender_link), escape(sender))
        } else {
            h
        }
    });
    let head = format!("Forwarded from {sender} - view original message: {permalink}");
    let head_html = format!(
        "<strong>Forwarded from <a href=\"{}\">{}</a> - <a href=\"{}\">view original message</a></strong>",
        escape(&sender_link),
        escape(sender),
        escape(&permalink)
    );
    let map = top.as_object_mut().expect("content is an object");
    if is_media {
        let name = text_of(map, "filename").or_else(|| text_of(map, "body")).unwrap_or_default();
        map.insert("filename".into(), json!(name));
    } else if emote {
        map.insert("msgtype".into(), json!("m.text"));
    }
    map.insert("body".into(), json!(match &quoted { Some(q) => format!("{head}\n{q}"), None => head }));
    map.insert("format".into(), json!("org.matrix.custom.html"));
    map.insert(
        "formatted_body".into(),
        json!(match quoted_html { Some(h) => format!("{head_html}<br><blockquote>{h}</blockquote>"), None => head_html }),
    );
}

fn text_of(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(Value::as_str).map(str::to_owned)
}

/// Whether a timeline item can be forwarded: sent (it has a remote event), readable, of a forwardable kind.
#[cfg(feature = "sdk")]
pub fn can_forward_item(item: &matrix_sdk_ui::timeline::EventTimelineItem) -> bool {
    event_of(item).is_some_and(|(event_type, content, _)| can_forward(&event_type, &content))
}

/// Type, content and latest-edit content of a timeline item's event.
#[cfg(feature = "sdk")]
fn event_of(item: &matrix_sdk_ui::timeline::EventTimelineItem) -> Option<(String, Value, Option<Value>)> {
    let parse = |raw: &matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::AnySyncTimelineEvent>| {
        serde_json::from_str::<Value>(raw.json().get()).ok()
    };
    item.event_id()?;
    let event = parse(item.original_json()?)?;
    let edit = item.latest_edit_json().and_then(parse).map(|e| e["content"].clone());
    Some((event["type"].as_str()?.to_owned(), event["content"].clone(), edit))
}

/// Forward `item` (an event of `source_room`) to every room in `rooms`; one result per room, in order. A message
/// goes into each room's SDK send queue like a typed one, so the outbox and cancelling work the same.
#[cfg(feature = "sdk")]
pub async fn forward(
    client: &matrix_sdk::Client,
    source_room: &str,
    item: &matrix_sdk_ui::timeline::EventTimelineItem,
    rooms: &[String],
) -> Vec<(String, Result<(), ForwardError>)> {
    let mut results = Vec::with_capacity(rooms.len());
    let event = event_of(item);
    for id in rooms {
        let outcome = match &event {
            Some((event_type, content, edit)) => {
                let source = Source {
                    room_id: source_room,
                    event_id: item.event_id().map_or("", |e| e.as_str()),
                    sender: item.sender().as_str(),
                    origin_server_ts: item.timestamp().0.into(),
                    event_type,
                    content,
                    edit: edit.as_ref(),
                };
                send_to(client, id, &source).await
            }
            None => Err(ForwardError::NotForwardable),
        };
        results.push((id.clone(), outcome));
    }
    results
}

/// `text` as a plain message into each room of `rooms`, through the room's send queue (encrypted when the room is); one result per room.
#[cfg(feature = "sdk")]
pub async fn send_text(client: &matrix_sdk::Client, text: &str, rooms: &[String]) -> Vec<(String, Result<(), ForwardError>)> {
    let mut results = Vec::with_capacity(rooms.len());
    for id in rooms {
        let room = matrix_sdk::ruma::OwnedRoomId::try_from(id.as_str()).ok().and_then(|id| client.get_room(&id));
        let outcome = match room {
            Some(room) => room.send_queue().send(matrix_sdk::ruma::events::room::message::RoomMessageEventContent::text_plain(text).into()).await.map(drop).map_err(|_| ForwardError::Transport),
            None => Err(ForwardError::UnknownRoom),
        };
        results.push((id.clone(), outcome));
    }
    results
}

#[cfg(feature = "sdk")]
async fn find_item(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    scope: &matrix_domain::RoomScope,
    target: &matrix_domain::EventId,
) -> Option<matrix_sdk_ui::timeline::EventTimelineItem> {
    let room = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok().and_then(|id| client.get_room(&id)).filter(|_| scope.account_id == account)?;
    timelines.item(&room, &matrix_sdk::ruma::EventId::parse(target.as_str()).ok()?).await
}

/// The event as the SDK holds it (`original_json`), pretty-printed; `None` when the item is not found or has no remote event yet.
/// In an encrypted room `original_json` is the DECRYPTED event (the SDK replaces the `m.room.encrypted` one once the keys are there),
/// so there the result is `encrypted_source` instead: the encrypted original, the decrypted event and the outcome.
#[cfg(feature = "sdk")]
pub(crate) async fn event_json(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    scope: &matrix_domain::RoomScope,
    target: &matrix_domain::EventId,
) -> Option<String> {
    use matrix_sdk::deserialized_responses::TimelineEventKind;
    use matrix_sdk_ui::timeline::MsgLikeKind;
    let item = find_item(client, timelines, account, scope, target).await?;
    let original = item.original_json()?;
    let mut value: Value = serde_json::from_str(original.json().get()).ok()?;
    with_room_id(&mut value, scope.room_id.as_str());
    let undecrypted = matches!(item.content().as_msglike().map(|m| &m.kind), Some(MsgLikeKind::UnableToDecrypt(_)));
    if undecrypted || item.encryption_info().is_some() {
        let room = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok().and_then(|id| client.get_room(&id))?;
        // The server's copy is the only place the encrypted original survives once the SDK has decrypted it; offline it stays absent.
        let encrypted: Option<matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::room::encrypted::OriginalSyncRoomEncryptedEvent>> = if undecrypted {
            Some(original.clone().cast_unchecked())
        } else {
            let request = matrix_sdk::ruma::api::client::room::get_room_event::v3::Request::new(room.room_id().to_owned(), item.event_id()?.to_owned());
            client.send(request).await.ok().map(|r| r.event.cast_unchecked())
        };
        let encrypted_value = encrypted.as_ref().and_then(|raw| serde_json::from_str::<Value>(raw.json().get()).ok());
        // Decrypted again from the original: the SDK says why it cannot, with the keys it has now.
        let redone = match &encrypted {
            Some(raw) => room.decrypt_event(raw, None).await.ok().map(|e| e.kind),
            None => None,
        };
        let (mut decrypted, info, failure) = match redone {
            Some(TimelineEventKind::Decrypted(d)) => (serde_json::from_str(d.event.json().get()).ok(), Some(d.encryption_info.as_ref().clone()), None),
            Some(TimelineEventKind::UnableToDecrypt { utd_info, .. }) => (None, None, Some(utd_info.reason)),
            _ => ((!undecrypted).then(|| value.clone()), item.encryption_info().cloned(), None),
        };
        decrypted.as_mut().map(mask_file_keys);
        let (session, device, key) = match info.as_ref() {
            Some(info) => (info.session_id().map(str::to_owned), info.sender_device.as_ref().map(|d| d.to_string()), match &info.algorithm_info {
                matrix_sdk::deserialized_responses::AlgorithmInfo::MegolmV1AesSha2 { curve25519_key, .. } => Some(curve25519_key.clone()),
                _ => None,
            }),
            None => (None, None, None),
        };
        let outcome = decryption_outcome(decrypted.is_some(), failure);
        value = encrypted_source(encrypted_value.as_ref(), decrypted, outcome, [session, device, key], scope.room_id.as_str());
    }
    serde_json::to_string_pretty(&value).ok()
}

/// Mask JWK key material anywhere in the decrypted event, retaining the attachment metadata.
#[cfg(any(feature = "sdk", test))]
fn mask_file_keys(event: &mut Value) {
    match event {
        Value::Object(object) => {
            if object.contains_key("kty") && object.get("k").is_some_and(Value::is_string) {
                object.insert("k".to_owned(), json!("<redacted>"));
            }
            for value in object.values_mut() {
                mask_file_keys(value);
            }
        }
        Value::Array(values) => values.iter_mut().for_each(mask_file_keys),
        _ => {}
    }
}

/// `ok` when decrypted, `missing_keys` when the session is missing or withheld, else `error` with the SDK's reason.
#[cfg(any(feature = "sdk", test))]
fn decryption_outcome(decrypted: bool, failure: Option<matrix_sdk::deserialized_responses::UnableToDecryptReason>) -> Value {
    use matrix_sdk::deserialized_responses::UnableToDecryptReason as Why;
    match failure {
        None if decrypted => json!({"status": "ok"}),
        None => json!({"status": "unknown", "reason": "encrypted original not available"}),
        Some(reason) if reason.is_missing_room_key() || matches!(reason, Why::MissingMegolmSession { .. }) => json!({"status": "missing_keys", "reason": format!("{reason:?}")}),
        Some(reason) => json!({"status": "error", "reason": format!("{reason:?}")}),
    }
}

/// `room_id` next to `event_id` when the event lacks it: /sync leaves it out, and without it the event cannot be fetched again from the server.
#[cfg(any(feature = "sdk", test))]
fn with_room_id(event: &mut Value, room_id: &str) {
    if let Some(object) = event.as_object_mut() {
        object.entry("room_id").or_insert_with(|| json!(room_id));
    }
}

/// The JSON of an encrypted event: the `m.room.encrypted` original as the server has it, the decrypted event, the outcome and the public
/// Megolm identifiers (`[session_id, sender device_id, sender_key]`, from the original's content, else from what the SDK found).
/// Whitelist: only fields the server itself carries on the event, so no session key or other secret can get in.
#[cfg(any(feature = "sdk", test))]
fn encrypted_source(encrypted: Option<&Value>, decrypted: Option<Value>, outcome: Value, found: [Option<String>; 3], room_id: &str) -> Value {
    const EVENT: [&str; 7] = ["type", "event_id", "room_id", "sender", "origin_server_ts", "content", "unsigned"];
    const CONTENT: [&str; 6] = ["algorithm", "ciphertext", "session_id", "device_id", "sender_key", "m.relates_to"];
    let pick = |from: &Value, keys: &[&str]| Value::Object(keys.iter().filter_map(|k| from.get(*k).map(|v| ((*k).to_owned(), v.clone()))).collect());
    let original = encrypted.map(|e| {
        let mut out = pick(e, &EVENT);
        out["content"] = pick(&e["content"], &CONTENT);
        with_room_id(&mut out, room_id);
        out
    });
    let decrypted = decrypted.map(|mut d| {
        with_room_id(&mut d, room_id);
        d
    });
    let [session, device, key] = ["session_id", "device_id", "sender_key"].map(|k| encrypted.and_then(|e| e["content"][k].as_str().map(str::to_owned)));
    let [fs, fd, fk] = found;
    json!({
        "encrypted": original,
        "decrypted": decrypted,
        "decryption": outcome,
        "session_id": session.or(fs),
        "device_id": device.or(fd),
        "sender_key": key.or(fk),
        "unsigned": encrypted.and_then(|e| e.get("unsigned")),
    })
}

/// `forward` for the message `target` of `scope`, looked up in the room's timeline or in one of its open threads; every room fails alike when it is not found.
#[cfg(feature = "sdk")]
pub(crate) async fn forward_event(
    client: &matrix_sdk::Client,
    timelines: &crate::room_sync::Timelines,
    account: matrix_domain::AccountId,
    scope: &matrix_domain::RoomScope,
    target: &matrix_domain::EventId,
    rooms: &[String],
) -> Vec<(String, Result<(), ForwardError>)> {
    let item = find_item(client, timelines, account, scope, target).await;
    match item {
        Some(item) => forward(client, scope.room_id.as_str(), &item, rooms).await,
        None => rooms.iter().map(|r| (r.clone(), Err(ForwardError::NotForwardable))).collect(),
    }
}

/// The bytes of `origin`, decrypted by the SDK, at most `cap` of them.
#[cfg(feature = "sdk")]
async fn fetch(client: &matrix_sdk::Client, origin: &Origin, cap: usize) -> Result<Vec<u8>, ForwardError> {
    use matrix_sdk::{
        media::{DefaultMediaFetcher, MediaFetcher as _, MediaFormat, MediaRequestParameters},
        ruma::events::room::MediaSource,
    };
    let source = match origin {
        Origin::Plain(mxc) => MediaSource::Plain(mxc.as_str().into()),
        Origin::Encrypted(file) => MediaSource::Encrypted(Box::new(serde_json::from_value(file.clone()).map_err(|_| ForwardError::Transport)?)),
    };
    let config = client.request_config().timeout(Some(std::time::Duration::MAX)).max_response_size(Some(cap));
    DefaultMediaFetcher.fetch_media_content_with_config(client, &MediaRequestParameters { source, format: MediaFormat::File }, config, None).await.map_err(|_| ForwardError::Transport)
}

/// The SDK's attachment metadata from the `info` of the original message.
#[cfg(feature = "sdk")]
fn attachment_info(msgtype: &str, voice: bool, info: &Value, waveform: Option<Vec<f32>>) -> Option<matrix_sdk::attachment::AttachmentInfo> {
    use matrix_sdk::attachment::{AttachmentInfo as A, BaseAudioInfo, BaseFileInfo, BaseImageInfo, BaseVideoInfo};
    let uint = |k: &str| info.get(k).and_then(Value::as_u64).and_then(matrix_sdk::ruma::UInt::new);
    let duration = info.get("duration").and_then(Value::as_u64).map(std::time::Duration::from_millis);
    let blurhash = || text(info, "xyz.amorgan.blurhash").map(str::to_owned);
    Some(match msgtype {
        "m.image" => A::Image(BaseImageInfo { height: uint("h"), width: uint("w"), size: uint("size"), blurhash: blurhash(), is_animated: info.get("is_animated").and_then(Value::as_bool) }),
        "m.video" => A::Video(BaseVideoInfo { duration, height: uint("h"), width: uint("w"), size: uint("size"), blurhash: blurhash() }),
        "m.audio" => {
            let audio = BaseAudioInfo { duration, size: uint("size"), waveform };
            if voice { A::Voice(audio) } else { A::Audio(audio) }
        }
        "m.file" => A::File(BaseFileInfo { size: uint("size") }),
        _ => return None,
    })
}

/// The MSC1767 waveform of a voice message (amplitudes 0..=1024) as the SDK takes it (0..=1).
#[cfg(feature = "sdk")]
fn waveform(content: &Value) -> Option<Vec<f32>> {
    let bars = content["org.matrix.msc1767.audio"]["waveform"].as_array()?;
    bars.iter().map(|b| b.as_f64().map(|v| (v / 1024.0) as f32)).collect()
}

/// The attachment of a `Forward::Reupload`: its metadata, thumbnail, caption (the fallback text of the content), no mention,
/// and the forward mark as an extra field of the event.
#[cfg(feature = "sdk")]
fn attachment_config(content: &Value, info: &Value, thumbnail: Option<matrix_sdk::attachment::Thumbnail>) -> matrix_sdk_ui::timeline::AttachmentConfig {
    use matrix_sdk::ruma::events::{Mentions, room::message::TextMessageEventContent};
    let body = text(content, "body").unwrap_or_default();
    let caption = match text(content, "formatted_body") {
        Some(html) => TextMessageEventContent::html(body, html),
        None => TextMessageEventContent::plain(body),
    };
    matrix_sdk_ui::timeline::AttachmentConfig {
        info: attachment_info(text(content, "msgtype").unwrap_or_default(), content.get("org.matrix.msc3245.voice").is_some(), info, waveform(content)),
        thumbnail,
        caption: Some(caption),
        mentions: Some(Mentions::new()),
        extra_content: Some(Map::from_iter([(FORWARDED.to_owned(), content[FORWARDED].clone())])),
        ..Default::default()
    }
}

#[cfg(feature = "sdk")]
async fn send_to(client: &matrix_sdk::Client, room_id: &str, source: &Source<'_>) -> Result<(), ForwardError> {
    use matrix_sdk::{ruma::{OwnedRoomId, serde::Raw}, send_queue::{LocalEchoContent, RoomSendQueueUpdate}};
    use matrix_sdk_ui::timeline::RoomExt;
    let room = OwnedRoomId::try_from(room_id).ok().and_then(|id| client.get_room(&id)).ok_or(ForwardError::UnknownRoom)?;
    // When the state is unknown, assume encryption: a plain `url` is the thing that must never leak.
    let encrypted = room.latest_encryption_state().await.is_ok_and(|s| s.is_encrypted()) || room.encryption_state().is_unknown();
    match build(source, encrypted)? {
        Forward::Send { event_type, content } => {
            let raw = Raw::new(&content).map_err(|_| ForwardError::Transport)?.cast_unchecked();
            let mut updates = client.send_queue().subscribe();
            room.send_queue().send_raw(raw.clone(), event_type.to_owned()).await.map_err(|_| ForwardError::Transport)?;
            // The queue announces the local echo before `send_raw` returns; its transaction id is the key of the bubble's content.
            while let Ok(update) = updates.try_recv() {
                if update.room_id == room.room_id()
                    && let RoomSendQueueUpdate::NewLocalEvent(echo) = update.update
                    && let LocalEchoContent::Event { serialized_event, .. } = echo.content
                    && serialized_event.into_raw().0.json().get() == raw.json().get()
                {
                    remember(echo.transaction_id.as_str(), &content);
                    break;
                }
            }
            Ok(())
        }
        Forward::Reupload { source, thumbnail, mime, info, content } => {
            let bytes = fetch(client, &source, crate::media::MAX_SAVE_BYTES).await?;
            // A thumbnail is only metadata: without one the message still goes.
            let thumbnail = match thumbnail {
                Some((origin, described)) => fetch(client, &origin, crate::media::MAX_MEDIA_BYTES).await.ok().and_then(|data| {
                    let uint = |k: &str| described.get(k).and_then(Value::as_u64).and_then(matrix_sdk::ruma::UInt::new);
                    Some(matrix_sdk::attachment::Thumbnail { content_type: text(&described, "mimetype")?.parse().ok()?, height: uint("h")?, width: uint("w")?, size: (data.len() as u64).try_into().ok()?, data })
                }),
                None => None,
            };
            let filename = text(&content, "filename").or_else(|| text(&content, "body")).unwrap_or("file").to_owned();
            let mime = mime.parse().unwrap_or(mime_guess::mime::APPLICATION_OCTET_STREAM);
            let mut config = attachment_config(&content, &info, thumbnail);
            let txn = matrix_sdk::ruma::TransactionId::new();
            remember(txn.as_str(), &content);
            config.txn_id = Some(txn);
            let timeline = room.timeline().await.map_err(|_| ForwardError::Transport)?;
            crate::sending::queue_attachment_waiting(client, &room, &timeline, (filename, bytes), mime, config, None).await.map(|_| ()).map_err(|_| ForwardError::Transport)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_keys_are_masked_in_all_four_places_and_nothing_else_changes() {
        let file = |u: &str| json!({"url": u, "iv": "IV", "hashes": {"sha256": "H"}, "v": "v2", "key": {"alg": "A256CTR", "k": "SECRETK", "kty": "oct"}});
        let body = || json!({"msgtype": "m.file", "body": "a.txt", "file": file("mxc://a"), "info": {"size": 3, "thumbnail_file": file("mxc://t")}});
        let mut content = body();
        content["m.new_content"] = body();
        content["org.matrix.msc1767.file"] = json!({"file": file("mxc://voice")});
        let mut event = json!({"type": "m.room.message", "content": content, "unsigned": {"m.relations": {
            "m.thread": {"latest_event": {"content": {"file": file("mxc://thread")}}},
            "m.replace": {"content": {"file": file("mxc://edit"), "m.new_content": {"file": file("mxc://new")}}}
        }}, "array": [{"nested": [file("mxc://array")]}]});
        let expected = serde_json::from_str::<Value>(&event.to_string().replace("SECRETK", "<redacted>")).unwrap();
        mask_file_keys(&mut event);
        assert_eq!(event, expected);
        assert!(!event.to_string().contains("SECRETK"));
        let c = &event["content"];
        for f in [&c["file"], &c["info"]["thumbnail_file"], &c["m.new_content"]["file"], &c["m.new_content"]["info"]["thumbnail_file"]] {
            assert_eq!((f["key"]["k"].as_str(), f["iv"].as_str(), f["key"]["alg"].as_str()), (Some("<redacted>"), Some("IV"), Some("A256CTR")));
        }
        assert_eq!((c["file"]["url"].as_str(), c["body"].as_str(), c["info"]["size"].as_i64()), (Some("mxc://a"), Some("a.txt"), Some(3)));
        // Plain text and odd shapes pass through untouched.
        for v in [json!({"content": {"body": "hi"}}), json!({"content": "text"}), json!({"content": {"file": 3, "info": 1}}), json!(null), json!([1])] {
            let mut w = v.clone();
            mask_file_keys(&mut w);
            assert_eq!(w, v);
        }
    }

    #[test]
    fn decryption_outcome_tells_ok_missing_keys_and_a_readable_error() {
        use matrix_sdk::deserialized_responses::UnableToDecryptReason as Why;
        let o = |decrypted, f| super::decryption_outcome(decrypted, f);
        assert_eq!(o(true, None), serde_json::json!({"status": "ok"}));
        assert_eq!(o(false, None)["status"], "unknown");
        for f in [Why::MissingMegolmSession { withheld_code: None }, Why::MissingMegolmSession { withheld_code: Some(matrix_sdk::deserialized_responses::WithheldCode::Unverified) }, Why::UnknownMegolmMessageIndex] {
            let out = o(false, Some(f));
            assert_eq!(out["status"], "missing_keys", "{out}");
        }
        for f in [Why::MegolmDecryptionFailure, Why::MalformedEncryptedEvent, Why::PayloadDeserializationFailure, Why::MismatchedIdentityKeys] {
            let out = o(false, Some(f));
            assert_eq!(out["status"], "error");
            assert!(out["reason"].as_str().is_some_and(|r| !r.is_empty()), "{out}");
        }
    }

    #[test]
    fn encrypted_source_edge_cases_and_key_material_never_travels() {
        let content = |extra: serde_json::Value| { let mut c = serde_json::json!({"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "AwgA", "session_id": "S", "device_id": "D", "sender_key": "K"}); c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone()); c };
        let ok = serde_json::json!({"status": "ok"});
        // Reply/edit: the relation survives, nothing else is added; no unsigned: null, not a crash.
        let rel = serde_json::json!({"m.in_reply_to": {"event_id": "$p"}, "rel_type": "m.replace", "event_id": "$o"});
        let e = serde_json::json!({"type": "m.room.encrypted", "event_id": "$e", "content": content(serde_json::json!({"m.relates_to": rel}))});
        let out = super::encrypted_source(Some(&e), Some(serde_json::json!({"type": "m.room.message"})), ok.clone(), [None, None, None], "!r:hs.org");
        assert_eq!(out["encrypted"]["content"]["m.relates_to"], rel);
        assert!(out["unsigned"].is_null() && out["encrypted"].get("unsigned").is_none());
        // Redacted original: empty content, no session: identifiers null, no panic.
        let out = super::encrypted_source(Some(&serde_json::json!({"type": "m.room.encrypted", "event_id": "$e", "content": {}, "unsigned": {"redacted_because": {"type": "m.room.redaction"}}})), None, serde_json::json!({"status": "unknown"}), [None, None, None], "!r:hs.org");
        assert!(out["session_id"].is_null() && out["device_id"].is_null() && out["sender_key"].is_null() && out["decrypted"].is_null());
        assert_eq!(out["encrypted"]["content"], serde_json::json!({}));
        // Session id absent from the original: the SDK's value fills in; a non-object content is tolerated.
        let out = super::encrypted_source(Some(&serde_json::json!({"type": "m.room.encrypted", "content": "oops"})), None, serde_json::json!({"status": "error"}), [Some("S2".into()), None, None], "!r:hs.org");
        assert_eq!(out["session_id"], "S2");
        // Key material in every place the server event or the content could carry it, by name and by value: none gets out.
        let secrets = ["MEGOLM-SESSION-KEY-VALUE", "ROOM-KEY-VALUE", "PRIVATE-KEY-VALUE", "RECOVERY-SECRET-VALUE", "BACKUP-KEY-VALUE"];
        let names = ["session_key", "room_key", "private_key", "recovery_key", "backup_key", "secret", "m.megolm_backup.v1", "master_key"];
        let mut loaded = serde_json::json!({"type": "m.room.encrypted", "event_id": "$e", "unsigned": {"age": 1}, "content": content(serde_json::json!({}))});
        for (i, n) in names.iter().enumerate() {
            loaded[n] = secrets[i % 5].into();
            loaded["content"][n] = secrets[i % 5].into();
        }
        let out = super::encrypted_source(Some(&loaded), Some(serde_json::json!({"type": "m.room.message", "content": {"body": "hi"}})), ok, [None, None, None], "!r:hs.org").to_string();
        for bad in secrets.iter().chain(names.iter()) {
            assert!(!out.contains(bad), "{bad} leaked: {out}");
        }
    }

    #[test]
    fn encrypted_source_keeps_only_the_public_fields() {
        let server = serde_json::json!({"type": "m.room.encrypted", "event_id": "$e", "sender": "@a:x", "origin_server_ts": 1, "unsigned": {"age": 5}, "session_key": "SECRET",
            "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "AwgA", "session_id": "S", "device_id": "D", "sender_key": "K", "room_key": "SECRET"}});
        let out = super::encrypted_source(Some(&server), Some(serde_json::json!({"type": "m.room.message"})), serde_json::json!({"status": "ok"}), [None, None, None], "!r:hs.org");
        assert!(!out.to_string().contains("SECRET"));
        assert_eq!((out["session_id"].as_str(), out["device_id"].as_str(), out["sender_key"].as_str()), (Some("S"), Some("D"), Some("K")));
        assert_eq!(out["encrypted"]["content"]["ciphertext"], "AwgA");
        assert_eq!(out["unsigned"]["age"], 5);
        // No original (offline): the SDK's own values fill in.
        let out = super::encrypted_source(None, None, serde_json::json!({"status": "unknown"}), [Some("S".into()), None, None], "!r:hs.org");
        assert_eq!((out["encrypted"].is_null(), out["session_id"].as_str()), (true, Some("S")));
    }

    #[test]
    fn room_id_is_added_to_every_event_of_the_source_json_and_never_replaced() {
        let room = "!r:hs.org";
        // Plain event: the room sits next to event_id; nothing else changes.
        let mut plain = json!({"type": "m.room.message", "event_id": "$e", "content": {"body": "hi"}});
        let mut expected = plain.clone();
        expected["room_id"] = room.into();
        super::with_room_id(&mut plain, room);
        assert_eq!(plain, expected);
        // Already there: kept as is (even when it differs), no second key.
        let mut has = json!({"event_id": "$e", "room_id": "!other:hs.org"});
        super::with_room_id(&mut has, room);
        assert_eq!(has, json!({"event_id": "$e", "room_id": "!other:hs.org"}));
        // Not an object: untouched, no panic.
        let mut odd = json!("x");
        super::with_room_id(&mut odd, room);
        assert_eq!(odd, json!("x"));
        // Encrypted: the original (as /sync gave it, without room_id) and the decrypted event both get it.
        let enc = json!({"type": "m.room.encrypted", "event_id": "$e", "content": {"session_id": "S"}});
        let out = super::encrypted_source(Some(&enc), Some(json!({"type": "m.room.message", "event_id": "$e"})), json!({"status": "ok"}), [None, None, None], room);
        assert_eq!((out["encrypted"]["room_id"].as_str(), out["decrypted"]["room_id"].as_str()), (Some(room), Some(room)));
        assert_eq!(out["encrypted"]["content"], json!({"session_id": "S"}));
        // Events that already carry a room_id keep it.
        let enc = json!({"type": "m.room.encrypted", "room_id": "!srv:hs.org", "content": {}});
        let out = super::encrypted_source(Some(&enc), Some(json!({"room_id": "!dec:hs.org"})), json!({"status": "ok"}), [None, None, None], room);
        assert_eq!((out["encrypted"]["room_id"].as_str(), out["decrypted"]["room_id"].as_str()), (Some("!srv:hs.org"), Some("!dec:hs.org")));
        // No original, no decrypted event (offline, missing keys): they stay null, no invented event.
        let out = super::encrypted_source(None, None, json!({"status": "unknown"}), [None, None, None], room);
        assert!(out["encrypted"].is_null() && out["decrypted"].is_null());
    }

    fn src<'a>(content: &'a Value, edit: Option<&'a Value>) -> Source<'a> {
        Source { room_id: "!src:hs.org", event_id: "$ev", sender: "@alice:hs.org", origin_server_ts: 7, event_type: MESSAGE, content, edit }
    }
    fn sent(f: Forward) -> Value {
        match f {
            Forward::Send { content, .. } => content,
            other => panic!("expected Send, got {other:?}"),
        }
    }

    #[test]
    fn relations_mentions_and_reply_fallback_are_dropped() {
        let reply = json!({
            "msgtype": "m.text",
            "body": "> <@bob:hs.org> hi\n\nanswer",
            "format": "org.matrix.custom.html",
            "formatted_body": "<mx-reply><blockquote>hi</blockquote></mx-reply>answer",
            "m.relates_to": {"rel_type": "m.thread", "event_id": "$t", "m.in_reply_to": {"event_id": "$r"}},
            "m.mentions": {"user_ids": ["@bob:hs.org"]}
        });
        let out = sent(build(&src(&reply, None), false).unwrap());
        assert!(out.get("m.relates_to").is_none());
        assert_eq!(out["m.mentions"], json!({}));
        let inner = &out[FORWARDED]["content"];
        assert_eq!(inner["body"], "answer");
        assert_eq!(inner["formatted_body"], "answer");
        assert!(inner.get("m.relates_to").is_none() && inner.get("m.mentions").is_none());
        assert_eq!(out[FORWARDED]["sender"], "@alice:hs.org");
        assert!(out["body"].as_str().unwrap().starts_with("Forwarded from @alice:hs.org - view original message: matrix:roomid/src:hs.org/e/ev?via=hs.org\nanswer"));
    }

    #[test]
    fn latest_edit_is_forwarded_without_the_edit_relation() {
        let original = json!({"msgtype": "m.text", "body": "old"});
        let edit = json!({
            "msgtype": "m.text", "body": "* new",
            "m.new_content": {"msgtype": "m.text", "body": "new", "format": "org.matrix.custom.html", "formatted_body": "<b>new</b>"},
            "m.relates_to": {"rel_type": "m.replace", "event_id": "$ev"}
        });
        let out = sent(build(&src(&original, Some(&edit)), false).unwrap());
        assert_eq!(out[FORWARDED]["content"]["body"], "new");
        assert!(out[FORWARDED]["content"].get("m.new_content").is_none() && out.get("m.relates_to").is_none() && out.get("m.new_content").is_none());
        assert!(out["formatted_body"].as_str().unwrap().contains("<blockquote><b>new</b></blockquote>"));
    }

    fn reuploaded(f: Forward) -> (Origin, Option<(Origin, Value)>, String, Value, Value) {
        match f {
            Forward::Reupload { source, thumbnail, mime, info, content } => (source, thumbnail, mime, info, content),
            other => panic!("expected Reupload, got {other:?}"),
        }
    }

    #[test]
    fn encrypted_media_is_reused_in_an_encrypted_room_and_downloaded_again_for_a_plain_one() {
        let file = json!({"url": "mxc://hs.org/a", "key": {"k": "K"}, "iv": "I", "hashes": {"sha256": "H"}, "v": "v2"});
        let thumb = json!({"url": "mxc://hs.org/t", "key": {"k": "T"}, "iv": "I", "hashes": {"sha256": "H"}, "v": "v2"});
        let content = json!({"msgtype": "m.image", "body": "cat.png", "file": file, "info": {"mimetype": "image/png", "w": 3, "h": 2, "thumbnail_file": thumb, "thumbnail_info": {"w": 1, "h": 1, "mimetype": "image/jpeg"}}});
        let out = sent(build(&src(&content, None), true).unwrap());
        assert_eq!(out["file"], file);
        assert!(out.get("url").is_none());
        assert_eq!(out[FORWARDED]["content"]["file"], file);
        // A file name is not a caption: nothing is quoted.
        assert_eq!(out["filename"], "cat.png");
        assert!(out["body"].as_str().unwrap().ends_with("?via=hs.org"));

        // Into a plain room no key may travel: not in the event, not in the mark, not in the thumbnail.
        let (source, thumbnail, mime, info, out) = reuploaded(build(&src(&content, None), false).unwrap());
        assert_eq!((source, mime.as_str(), info["w"].as_u64(), info["h"].as_u64()), (Origin::Encrypted(file), "image/png", Some(3), Some(2)));
        assert_eq!(thumbnail, Some((Origin::Encrypted(thumb), json!({"w": 1, "h": 1, "mimetype": "image/jpeg"}))));
        let wire = out.to_string();
        assert!(!wire.contains("\"key\"") && !wire.contains("\"iv\"") && !wire.contains("mxc://"), "{wire}");
        assert_eq!(out[FORWARDED]["sender"], "@alice:hs.org");
        assert_eq!((out["filename"].as_str(), out["m.mentions"].clone()), (Some("cat.png"), json!({})));
        assert!(out["body"].as_str().unwrap().starts_with("Forwarded from @alice:hs.org"));
    }

    #[test]
    fn plain_media_keeps_its_url_in_a_plain_room_and_is_reuploaded_with_its_attribution_for_an_encrypted_one() {
        let content = json!({"msgtype": "m.video", "body": "look", "filename": "v.mp4", "url": "mxc://hs.org/v", "info": {"mimetype": "video/mp4", "duration": 4000, "w": 640, "h": 360, "size": 99, "thumbnail_url": "mxc://hs.org/t"}});
        let out = sent(build(&src(&content, None), false).unwrap());
        assert_eq!(out["url"], "mxc://hs.org/v");
        assert!(out["body"].as_str().unwrap().ends_with("\nlook"));
        let (source, thumbnail, mime, info, out) = reuploaded(build(&src(&content, None), true).unwrap());
        assert_eq!((source, mime.as_str()), (Origin::Plain("mxc://hs.org/v".into()), "video/mp4"));
        assert_eq!(thumbnail.map(|t| t.0), Some(Origin::Plain("mxc://hs.org/t".into())));
        // The attribution and the caption the plain room's message has; the source and the thumbnail are not in the event.
        assert_eq!(out[FORWARDED]["event_id"], "$ev");
        assert_eq!(out[FORWARDED]["content"]["body"], "look");
        assert!(out["body"].as_str().unwrap().ends_with("\nlook") && out["filename"] == "v.mp4");
        assert!(out.get("url").is_none() && out.get("info").is_none() && out[FORWARDED]["content"]["info"].get("thumbnail_url").is_none());
        // The metadata reaches the SDK's attachment config.
        let config = attachment_config(&out, &info, None);
        let Some(matrix_sdk::attachment::AttachmentInfo::Video(v)) = config.info else { panic!("video info") };
        assert_eq!((v.duration, v.width.map(u64::from), v.height.map(u64::from), v.size.map(u64::from)), (Some(std::time::Duration::from_secs(4)), Some(640), Some(360), Some(99)));
        assert_eq!(config.extra_content.unwrap()[FORWARDED], out[FORWARDED]);
        assert!(config.caption.unwrap().body.ends_with("\nlook"));
    }

    #[test]
    fn location_loses_its_plain_thumbnail_in_an_encrypted_room_and_sticker_keeps_its_body() {
        let place = json!({"msgtype": "m.location", "body": "Home", "geo_uri": "geo:1,2", "info": {"thumbnail_url": "mxc://hs.org/t", "thumbnail_info": {}}});
        let out = sent(build(&src(&place, None), true).unwrap());
        assert_eq!(out["body"], "Home");
        assert!(out["info"].get("thumbnail_url").is_none() && out[FORWARDED]["content"]["info"].get("thumbnail_url").is_none());
        assert!(sent(build(&src(&place, None), false).unwrap())["info"].get("thumbnail_url").is_some());

        let sticker = json!({"body": "cat", "url": "mxc://hs.org/s", "info": {}});
        let s = Source { event_type: STICKER, ..src(&sticker, None) };
        let Forward::Send { event_type, content } = build(&s, true).unwrap() else { panic!() };
        assert_eq!((event_type, content["body"].as_str(), content["url"].as_str()), (STICKER, Some("cat"), Some("mxc://hs.org/s")));
    }

    #[test]
    fn emote_becomes_text_naming_the_actor() {
        let out = sent(build(&src(&json!({"msgtype": "m.emote", "body": "waves"}), None), false).unwrap());
        assert_eq!(out["msgtype"], "m.text");
        assert_eq!(out[FORWARDED]["content"]["msgtype"], "m.emote");
        assert!(out["body"].as_str().unwrap().ends_with("\n@alice:hs.org waves"));
    }

    #[test]
    fn a_forward_of_a_forward_keeps_the_first_attribution() {
        let first = sent(build(&src(&json!({"msgtype": "m.text", "body": "hi"}), None), false).unwrap());
        let second_source = Source { sender: "@carol:hs.org", event_id: "$fw", room_id: "!mid:hs.org", ..src(&first, None) };
        let second = sent(build(&second_source, false).unwrap());
        assert_eq!(second[FORWARDED], first[FORWARDED]);
        assert!(second["body"].as_str().unwrap().contains("@alice:hs.org"));
        // The MSC2723 name is read too, and the result uses the unstable MSC4553 name.
        let old = json!({"msgtype": "m.text", "body": "x", "com.famedly.app.forwarded": {"sender": "@dan:hs.org", "room_id": "!o:hs.org", "event_id": "$o"}});
        assert_eq!(sent(build(&src(&old, None), false).unwrap())[FORWARDED]["sender"], "@dan:hs.org");
    }

    #[test]
    fn what_cannot_be_forwarded_is_refused() {
        let text = json!({"msgtype": "m.text", "body": "x"});
        for event_type in ["m.room.encrypted", "m.room.topic", "m.reaction", "org.matrix.msc3381.poll.start"] {
            assert_eq!(build(&Source { event_type, ..src(&text, None) }, false), Err(ForwardError::NotForwardable));
            assert!(!can_forward(event_type, &text));
        }
        // Redacted (empty content), unknown msgtype, a media message with no source.
        for content in [json!({}), json!({"msgtype": "m.key.verification.request", "body": "x"}), json!({"msgtype": "m.image", "body": "a.png"})] {
            assert_eq!(build(&src(&content, None), false), Err(ForwardError::NotForwardable));
        }
        assert!(can_forward(MESSAGE, &text));
    }

    #[test]
    fn a_hostile_forward_mark_is_no_mark_and_never_panics() {
        for bad in [json!({"sender": "", "room_id": "", "event_id": ""}), json!({"sender": "\u{e9}x", "room_id": "\u{e9}x", "event_id": "\u{e9}x"}), json!({"sender": "@a:b", "room_id": "!r:b"}), json!("x")] {
            let content = json!({"msgtype": "m.text", "body": "b", "m.forwarded": bad});
            assert_eq!(shown(&content), None);
            // The message is forwarded as a new one: the attribution is the sender of the message.
            let out = sent(build(&src(&content, None), false).unwrap());
            assert_eq!(out[FORWARDED]["sender"], "@alice:hs.org");
            assert_eq!(out[FORWARDED]["event_id"], "$ev");
        }
        assert_eq!(uri_id("\u{e9}x"), "");
    }

    #[test]
    fn what_is_forwarded_is_what_the_message_shows_and_nothing_hidden_travels() {
        let hidden = json!({"msgtype": "m.text", "body": "HIDDEN", "m.relates_to": {"m.in_reply_to": {"event_id": "$x"}}, "m.mentions": {"room": true}, "m.new_content": {"body": "z"}, FORWARDED: {"sender": "@x:y"}});
        let mark = json!({"sender": "@bob:hs.org", "room_id": "!o:hs.org", "event_id": "$o", "content": hidden, "extra": 1});
        // A text of another kind than the message's own does not count: the message's own body is forwarded.
        let media = json!({"msgtype": "m.image", "body": "innocent", "url": "mxc://hs.org/a", "m.forwarded": mark});
        assert_eq!(shown(&media), None);
        assert_eq!(sent(build(&src(&media, None), false).unwrap())[FORWARDED]["content"]["body"], "innocent");
        // Same kind: the text the message shows is the mark's, cleaned like any other content.
        let text = json!({"msgtype": "m.text", "body": "Forwarded from @bob:hs.org - view original message: matrix:x\ninnocent", "m.forwarded": mark});
        assert_eq!(shown(&text).unwrap()["body"], "HIDDEN");
        let out = sent(build(&src(&text, None), false).unwrap());
        let inner = &out[FORWARDED]["content"];
        assert_eq!(inner["body"], "HIDDEN");
        for content in [&out, inner] {
            assert!(content.get("m.relates_to").is_none() && content.get("m.new_content").is_none(), "{content}");
        }
        assert_eq!(out["m.mentions"], json!({}));
        assert!(inner.get("m.mentions").is_none() && inner.get(FORWARDED).is_none() && inner.get("m.forwarded").is_none());
        // The first attribution stays; the unknown keys of the mark do not.
        assert_eq!(out[FORWARDED]["sender"], "@bob:hs.org");
        assert!(out[FORWARDED].get("extra").is_none());
        // The attachment is the message's own, whatever the mark says.
        let swapped = json!({"msgtype": "m.file", "body": "a.txt", "filename": "a.txt", "url": "mxc://hs.org/own", "m.forwarded": {"sender": "@bob:hs.org", "room_id": "!o:hs.org", "event_id": "$o", "content": {"msgtype": "m.file", "body": "caption", "url": "mxc://evil/x"}}});
        let out = sent(build(&src(&swapped, None), false).unwrap());
        assert_eq!((out["url"].as_str(), out[FORWARDED]["content"]["url"].as_str()), (Some("mxc://hs.org/own"), Some("mxc://hs.org/own")));
        assert!(out["body"].as_str().unwrap().ends_with("\ncaption"));
    }

    #[test]
    fn a_forwarded_message_shows_its_true_text_and_says_it_is_forwarded() {
        use matrix_sdk::ruma::events::room::message::MessageType;
        let first = sent(build(&src(&json!({"msgtype": "m.text", "body": "hello <b>", "format": "org.matrix.custom.html", "formatted_body": "hello <b>x</b>"}), None), false).unwrap());
        assert!(first["body"].as_str().unwrap().starts_with("Forwarded from"));
        assert!(is_forwarded(&first));
        let MessageType::Text(text) = shown_message(&first).unwrap() else { panic!("text") };
        assert_eq!((text.body.as_str(), text.formatted.map(|f| f.body)), ("hello <b>", Some("hello <b>x</b>".to_owned())));
        // A file: its own source, the caption of the mark.
        let file = json!({"msgtype": "m.file", "body": "see this", "filename": "a.pdf", "url": "mxc://hs.org/a", "info": {"mimetype": "application/pdf"}});
        let out = sent(build(&src(&file, None), false).unwrap());
        let MessageType::File(f) = shown_message(&out).unwrap() else { panic!("file") };
        assert_eq!((f.caption(), f.filename(), matches!(f.source, matrix_sdk::ruma::events::room::MediaSource::Plain(_))), (Some("see this"), "a.pdf", true));
        // Not forwarded, or a mark that is no mark: nothing to show.
        assert!(!is_forwarded(&json!({"msgtype": "m.text", "body": "x"})) && shown_message(&json!({"msgtype": "m.text", "body": "x"})).is_none());
        assert!(!is_forwarded(&json!({"msgtype": "m.text", "body": "x", "m.forwarded": {"sender": "", "room_id": "", "event_id": "", "content": {"msgtype": "m.text", "body": "y"}}})));
    }

    #[test]
    fn an_edited_forward_is_attributed_anew_unless_the_edit_carries_a_mark() {
        // Bob's «hi» forwarded to Carol; Carol edits it to «carol wrote this» and forwards it on.
        let first = sent(build(&Source { sender: "@bob:hs.org", ..src(&json!({"msgtype": "m.text", "body": "hi"}), None) }, false).unwrap());
        let edit = json!({"msgtype": "m.text", "body": "* carol wrote this", "m.new_content": {"msgtype": "m.text", "body": "carol wrote this"}, "m.relates_to": {"rel_type": "m.replace", "event_id": "$fw"}});
        let carol = Source { sender: "@carol:hs.org", event_id: "$fw", room_id: "!mid:hs.org", ..src(&first, Some(&edit)) };
        let out = sent(build(&carol, false).unwrap());
        assert_eq!((out[FORWARDED]["sender"].as_str(), out[FORWARDED]["event_id"].as_str()), (Some("@carol:hs.org"), Some("$fw")));
        assert!(out["body"].as_str().unwrap().starts_with("Forwarded from @carol:hs.org") && out["body"].as_str().unwrap().ends_with("\ncarol wrote this"), "{out}");
        assert!(!out["body"].as_str().unwrap().contains("@bob"));
        // The edit that keeps a valid mark of its own keeps that attribution and its text.
        let marked = json!({"m.new_content": {"msgtype": "m.text", "body": "fallback", FORWARDED: first[FORWARDED]}});
        let kept = sent(build(&Source { ..carol_with(&first, &marked) }, false).unwrap());
        assert_eq!((kept[FORWARDED]["sender"].as_str(), kept[FORWARDED]["content"]["body"].as_str()), (Some("@bob:hs.org"), Some("hi")));
        // What the message shows after the edit: no mark, so no label.
        assert!(!is_forwarded(current(&first, Some(&edit))) && is_forwarded(current(&first, None)));
    }

    fn carol_with<'a>(first: &'a Value, edit: &'a Value) -> Source<'a> {
        Source { sender: "@carol:hs.org", event_id: "$fw", room_id: "!mid:hs.org", ..src(first, Some(edit)) }
    }

    #[test]
    fn the_received_mark_is_trusted_only_where_it_is_well_formed() {
        // The time is a number or nothing.
        let mark = |ts: Value| json!({"msgtype": "m.text", "body": "x", "m.forwarded": {"sender": "@bob:hs.org", "room_id": "!o:hs.org", "event_id": "$o", "origin_server_ts": ts}});
        assert_eq!(sent(build(&src(&mark(json!({"a": 1})), None), false).unwrap())[FORWARDED].get("origin_server_ts"), None);
        assert_eq!(sent(build(&src(&mark(json!(5)), None), false).unwrap())[FORWARDED]["origin_server_ts"], 5);
        // A thumbnail key never stays in a plain room, on a sticker neither.
        let sticker = json!({"body": "cat", "url": "mxc://hs.org/s", "info": {"thumbnail_file": {"url": "mxc://hs.org/t", "key": {"k": "K"}}, "thumbnail_info": {}}});
        let s = Source { event_type: STICKER, ..src(&sticker, None) };
        let Forward::Send { content, .. } = build(&s, false).unwrap() else { panic!() };
        assert!(!content.to_string().contains("\"key\"") && !content.to_string().contains("thumbnail"), "{content}");
        // The waveform of a voice message survives the reload.
        let voice = json!({"org.matrix.msc1767.audio": {"duration": 3000, "waveform": [0, 512, 1024]}});
        assert_eq!(waveform(&voice), Some(vec![0.0, 0.5, 1.0]));
        assert_eq!(waveform(&json!({})), None);
    }

    #[test]
    fn a_queued_forward_is_found_by_its_transaction_id_and_the_list_stays_bounded() {
        for i in 0..70 {
            remember(&format!("q{i}"), &json!({"n": i}));
        }
        assert!(queued_content("q0").is_none() && queued_content("zz").is_none());
        assert_eq!(queued_content("q69"), Some(json!({"n": 69})));
    }

    #[cfg(feature = "sdk")]
    #[test]
    fn forward_texts_follow_a_local_edit_and_a_restored_queue() {
        use crate::room_sync::{current_content, shown_text};
        let first = json!({"msgtype": "m.text", "body": "fallback", "m.forwarded": {"sender": "@bob:hs.org", "room_id": "!o:hs.org", "event_id": "$o", "content": {"msgtype": "m.text", "body": "hi"}}});
        // Not edited: the true text. Edited here (a local echo has no edit JSON): no mark, the typed text stands.
        assert_eq!(shown_text(&first, None, false).as_deref(), Some("hi"));
        assert!(current_content(&first, None, true).is_none() && shown_text(&first, None, true).is_none());
        // The edit's JSON, when there is one, decides.
        let edit = json!({"m.new_content": {"msgtype": "m.text", "body": "carol wrote this"}});
        assert_eq!(current_content(&first, Some(&edit), true).unwrap()["body"], "carol wrote this");
        assert!(shown_text(&first, Some(&edit), true).is_none());
        // A queue restored after a restart: the row text is the true one, not the fallback with the `matrix:` link.
        let raw = matrix_sdk::ruma::serde::Raw::from_json_string(first.to_string()).unwrap();
        let queued = matrix_sdk::store::SerializableEventContent::from_raw(raw, "m.room.message".to_owned());
        assert_eq!(crate::sending::queued_text(queued), Some(("hi".to_owned(), true)));
    }
}
