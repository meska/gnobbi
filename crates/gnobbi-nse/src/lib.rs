//! Core of the iOS notification service extension: opens ONE account's crypto store, fetches the pushed event, decrypts it,
//! returns sender / text / room name. "Lite" client: real crypto store, NO persistent state store, no room
//! list, no event cache, so memory does not grow with the number of rooms. Never logs or returns keys; never logs text.
mod share;
pub use share::{gnobbi_share_send, hold_lock, send_image};
use matrix_sdk::{
    Client, SqliteCryptoStore,
    authentication::matrix::MatrixSession,
    config::{RequestConfig, StoreConfig},
    cross_process_lock::CrossProcessLockConfig,
    ruma::{
        EventId, MilliSecondsSinceUnixEpoch, RoomId, UInt, UserId,
        api::error::ErrorKind,
        room_version_rules::RoomVersionRules,
        api::client::{
            profile::{get_avatar_url, get_display_name}, membership::joined_members, room::get_room_event, state::get_state_event_for_key,
        },
        events::{
            MessageLikeEventType, StateEventType,
            direct::DirectEventContent,
            room::{encrypted::Relation, power_levels::{RoomPowerLevels, RoomPowerLevelsEventContent}},
            rtc::notification::{NotificationType, RtcNotificationEventContent},
        },
    },
    media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings},
};
use matrix_sdk_store_encryption::StoreCipher;
use serde_json::{Value, json};
use std::{
    ffi::{CStr, CString, c_char},
    path::{Path, PathBuf},
    time::Duration,
};

pub mod forwarded;

/// Must differ from the app's holder name ("main", the SDK default): the cross-process lock is keyed by holder.
pub(crate) const HOLDER: &str = "gnobbi-nse";
/// Empty file in the data dir: «Message preview» is off. The app's settings live in its own container, which the extension cannot read.
pub const NO_PREVIEW_FILE: &str = "push_no_preview";
/// Call texts in the app's language, `{"ring": "Call from {name}", "missed": "Missed call"}`, written by the app in the data dir.
pub const CALL_TEXT_FILE: &str = "push_call_text";
/// `{"receive":bool,"contacts_only":bool}`, written by the app in the data dir only when [`CallFilter`] is not the default.
pub const CALL_FILTER_FILE: &str = "push_call_filter";
/// The system gives the extension about 30 s; the shell falls back to the generic text earlier on its own.
const BUDGET: Duration = Duration::from_secs(20);
/// Rooms with more joined members never ring (the threshold of matrix-engine `call::ringing`).
pub const RING_MAX_MEMBERS: u64 = 10;
/// Event type of a call membership (matrix-engine `call::wire`).
pub const MEMBER_TYPE: &str = "m.rtc.member";
/// Longest a call rings (same as matrix-engine `call::ringing::RING`).
const RING_MS: u64 = 30_000;
/// Extra time for the sender's picture, after the text is ready: 20 + 5 stays under the system's 30 s.
const AVATAR_BUDGET: Duration = Duration::from_secs(5);
/// Sender picture: a square thumbnail this big, and at most this many bytes accepted while receiving (media rule: capped before buffering).
const AVATAR_PX: u32 = 96;
pub const AVATAR_MAX_BYTES: usize = 256 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Plain or decrypted text message.
    Message {
        sender: String,
        /// The sender's MXID (`sender` is the display name when there is one).
        sender_id: String,
        body: String,
        room: Option<String>,
        /// Root event of the thread the message belongs to (`m.relates_to` with `m.thread`); None outside threads.
        thread_root: Option<String>,
    },
    /// Message of another kind (image, file, call...): show the sender, keep the generic text.
    Other {
        sender: String,
        sender_id: String,
        room: Option<String>,
        thread_root: Option<String>,
    },
    /// `m.key.verification.request` in a room (a DM): the other user asks to verify. The app opens on the room and its own
    /// sync raises the verification dialog (a pusher never forwards to-device events, only room events like this one).
    Verification {
        sender: String,
        sender_id: String,
        room: Option<String>,
    },
    /// A call notification of somebody else (MSC4075). `left_ms`: how long it still rings for us (a `ring`, at most
    /// `RING_MAX_MEMBERS` in the room, not expired), 0 when it does not. `contact`: we have a direct chat with the sender ([`CallFilter`]).
    Ring {
        sender: String,
        sender_id: String,
        room: Option<String>,
        left_ms: u64,
        contact: bool,
    },
    /// A ring for us, in a room that would have rung, whose time is over (the push came late). `contact` as in `Ring`.
    MissedCall {
        sender: String,
        sender_id: String,
        room: Option<String>,
        contact: bool,
    },
    /// Encrypted and the key is not (yet) available.
    Encrypted,
    /// Edit or redaction: the user must not be alerted a second time.
    Suppress,
}

/// Who may ring this device: the open app, the Android push and the iOS extension follow this one rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallFilter {
    pub receive: bool,
    /// Only the users we have a direct chat with.
    pub contacts_only: bool,
}

impl Default for CallFilter {
    fn default() -> Self {
        CallFilter { receive: true, contacts_only: false }
    }
}

impl CallFilter {
    /// What the app mirrored in [`CALL_FILTER_FILE`]. No file: the default. The file exists only with a restriction, so one that
    /// cannot be read lets nobody ring.
    pub fn read(data_dir: &Path) -> Self {
        let closed = CallFilter { receive: false, contacts_only: true };
        match std::fs::read(data_dir.join(CALL_FILTER_FILE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(_) => closed,
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| Some(CallFilter { receive: v["receive"].as_bool()?, contacts_only: v["contacts_only"].as_bool()? }))
                .unwrap_or(closed),
        }
    }

    /// The default leaves no file.
    pub fn write(self, data_dir: &Path) -> std::io::Result<()> {
        let path = data_dir.join(CALL_FILTER_FILE);
        if self != Self::default() {
            return std::fs::write(path, json!({"receive": self.receive, "contacts_only": self.contacts_only}).to_string());
        }
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    pub fn allows(self, contact: bool) -> bool {
        self.receive && (contact || !self.contacts_only)
    }
}

/// Why nothing could be read; the shell shows the generic text for all of them (account gone, offline, token refused...).
#[derive(Debug, PartialEq, Eq)]
pub enum Fail {
    BadInput,
    Store,
    Net,
}

/// `gnobbi_account` of the pusher payload: `<catalog>:<worker>:<dir>` (see matrix_engine::push). Returns the account folder
/// relative to the data dir. Only the two shapes the app writes are accepted: no `..`, no absolute paths.
pub fn store_path(tag: &str) -> Option<PathBuf> {
    let mut parts = tag.splitn(3, ':');
    let (catalog, worker, dir) = (parts.next()?, parts.next()?, parts.next()?);
    let digits = |s: &str| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(catalog)
        || !digits(worker)
        || (dir != "profile" && dir != format!("accounts/{catalog}"))
    {
        return None;
    }
    Some(Path::new(dir).join(format!("account-{worker}")))
}

/// `version` of `session.sealed` this reader understands; must equal matrix-engine's `SEALED_VERSION` (contract test).
#[doc(hidden)]
pub const SEALED_VERSION: u64 = 1;

/// Reads the app's `session.sealed` (written by matrix-engine `AccountStore::seal`); public only for the contract test.
#[doc(hidden)]
pub fn unseal(dir: &Path, pass: &str) -> Result<(String, MatrixSession), Fail> {
    let bytes = std::fs::read(dir.join("session.sealed")).map_err(|_| Fail::Store)?;
    let record: Value = serde_json::from_slice(&bytes).map_err(|_| Fail::Store)?;
    if record["version"] != SEALED_VERSION {
        return Err(Fail::Store);
    }
    let exported: Vec<u8> =
        serde_json::from_value(record["cipher"].clone()).map_err(|_| Fail::Store)?;
    let payload: Vec<u8> =
        serde_json::from_value(record["payload"].clone()).map_err(|_| Fail::Store)?;
    let plain: Value = StoreCipher::import(pass, &exported)
        .and_then(|c| c.decrypt_value(&payload))
        .map_err(|_| Fail::Store)?;
    let value = &plain["value"];
    Ok((
        value["homeserver"].as_str().ok_or(Fail::Store)?.to_owned(),
        serde_json::from_value(value["session"].clone()).map_err(|_| Fail::Store)?,
    ))
}

/// One sliding sync "encryption" pass (no lists, e2ee + to-device only, like the SDK's EncryptionSyncService): brings in room keys
/// the app has not stored yet. The NSE keeps no cursor, so the app receives the same to-device events again and discards them.
async fn sync_encryption(client: &Client) -> Result<(), Fail> {
    use matrix_sdk::ruma::{api::client::sync::sync_events::msc4186 as http, assign};
    client.set_sliding_sync_version(matrix_sdk::sliding_sync::Version::Unstable);
    client
        .encryption()
        .enable_cross_process_store_lock(HOLDER.into())
        .await
        .map_err(|_| Fail::Store)?;
    let ss = client
        .sliding_sync("encryption")
        .map_err(|_| Fail::Net)?
        .with_to_device_extension(
            assign!(http::request::ToDevice::default(), { enabled: true }),
        )
        .with_e2ee_extension(assign!(http::request::E2EE::default(), { enabled: true }))
        .poll_timeout(Duration::ZERO)
        .network_timeout(Duration::from_secs(10))
        .build()
        .await
        .map_err(|_| Fail::Net)?;
    let _lock = client
        .encryption()
        .spin_lock_store(Some(10_000))
        .await
        .map_err(|_| Fail::Store)?;
    ss.sync_once().await.map_err(|_| Fail::Net)?;
    Ok(())
}

/// Pure: what to show for an event (already decrypted, or never encrypted).
fn classify(event: &Value, sender_name: Option<String>, room: Option<String>) -> Outcome {
    let content = &event["content"];
    // The rest of a call (who joins, who refuses): the ring is what alerts.
    let in_call = matches!(event["type"].as_str(), Some("m.rtc.member" | "org.matrix.msc4143.rtc.member" | "m.rtc.decline" | "org.matrix.msc4310.rtc.decline"));
    if in_call || event["type"] == "m.room.redaction" || content["m.relates_to"]["rel_type"] == "m.replace" {
        return Outcome::Suppress;
    }
    let thread_root = match serde_json::from_value::<Relation>(content["m.relates_to"].clone()) {
        Ok(Relation::Thread(t)) => Some(t.event_id.to_string()),
        _ => None,
    };
    // A forwarded message notifies with its true text, not the fallback with the `matrix:` link.
    let shown = forwarded::shown(content);
    let content = shown.as_ref().unwrap_or(content);
    let sender_id = event["sender"].as_str().unwrap_or_default().to_owned();
    let sender = sender_name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| sender_id.clone());
    if event["type"] == "m.room.message" && content["msgtype"] == "m.key.verification.request" {
        return Outcome::Verification { sender, sender_id, room };
    }
    let text = event["type"] == "m.room.message"
        && matches!(
            content["msgtype"].as_str(),
            Some("m.text" | "m.notice" | "m.emote")
        );
    match content["body"].as_str() {
        Some(body) if text && !body.is_empty() => Outcome::Message {
            sender,
            sender_id,
            body: body.to_owned(),
            room,
            thread_root,
        },
        _ => Outcome::Other { sender, sender_id, room, thread_root },
    }
}

fn is_call_notification(event: &Value) -> bool {
    matches!(event["type"].as_str(), Some("org.matrix.msc4075.rtc.notification" | "m.rtc.notification"))
}

/// How long the event still rings for `me`, 0 when its time is over; `None` when it is not a ring addressed to us.
fn ring_left(event: &Value, me: &str, now_ms: u64) -> Option<u64> {
    if !is_call_notification(event) || event["sender"] == me {
        return None;
    }
    let content: RtcNotificationEventContent = serde_json::from_value(event["content"].clone()).ok()?;
    if content.notification_type != NotificationType::Ring || !content.mentions.as_ref().is_some_and(|m| m.room || m.user_ids.iter().any(|u| u == me)) {
        return None;
    }
    let sent = MilliSecondsSinceUnixEpoch(UInt::new(event["origin_server_ts"].as_u64()?)?);
    let left = u64::from(content.expiration_ts(sent, None).0).saturating_sub(now_ms).min(RING_MS);
    Some(left)
}

/// Few enough members to ring. A lite client has no state store: the server is asked; not known, no ring.
async fn small_room(client: &Client, room: &RoomId) -> bool {
    let known = client.get_room(room).map(|r| r.joined_members_count()).filter(|n| *n > 0);
    let members = match known {
        Some(n) => Some(n),
        None => client.send(joined_members::v3::Request::new(room.to_owned())).await.ok().map(|r| r.joined.len() as u64),
    };
    members.is_some_and(|n| n <= RING_MAX_MEMBERS)
}

/// Whether `user` may take part in a call: send its membership, and in an encrypted room the
/// envelope the server sees instead. Who may not, neither rings nor is rung.
pub fn may_join(levels: &RoomPowerLevels, user: &UserId, encrypted: bool) -> bool {
    levels.user_can_send_message(user, MessageLikeEventType::from(MEMBER_TYPE))
        && (!encrypted || levels.user_can_send_message(user, MessageLikeEventType::RoomEncrypted))
}

/// [`may_join`] for ourselves. A lite client has no state store: the server is asked; not known, no ring.
async fn may_be_rung(client: &Client, room: &RoomId, me: &UserId, encrypted: bool) -> bool {
    if let Some(room) = client.get_room(room) {
        return may_join(&room.power_levels_or_default().await, me, encrypted);
    }
    let request = get_state_event_for_key::v3::Request::new(room.to_owned(), StateEventType::RoomPowerLevels, String::new());
    let content = match client.send(request).await {
        Ok(r) => serde_json::to_value(&r.event_or_content).ok().and_then(|v| serde_json::from_value::<RoomPowerLevelsEventContent>(v).ok()),
        // No power levels in the room: everybody may.
        Err(e) if e.client_api_error_kind() == Some(&ErrorKind::NotFound) => return true,
        Err(_) => None,
    };
    let Some(content) = content else { return false };
    let levels = RoomPowerLevels::new(content.into(), &RoomVersionRules::V11.authorization, Vec::new());
    may_join(&levels, me, encrypted) || is_privileged_creator(client, room, me).await
}

/// Room version 12: the creators have every power without being listed. There the room id has no server name and is
/// the id of the create event.
async fn is_privileged_creator(client: &Client, room: &RoomId, me: &UserId) -> bool {
    if room.server_name().is_some() {
        return false;
    }
    let Ok(create) = EventId::parse(format!("${}", &room.as_str()[1..])) else { return false };
    let Ok(answer) = client.send(get_room_event::v3::Request::new(room.to_owned(), create)).await else { return false };
    let Ok(event) = serde_json::from_str::<Value>(answer.event.json().get()) else { return false };
    event["type"] == "m.room.create"
        && (event["sender"] == me.as_str()
            || event["content"]["additional_creators"].as_array().is_some_and(|c| c.iter().any(|u| u == me.as_str())))
}

/// `m.direct`: from the store, else asked to the server (a lite client has no state store).
async fn direct_chats(client: &Client) -> Option<DirectEventContent> {
    let account = client.account();
    let raw = match account.account_data::<DirectEventContent>().await.ok().flatten() {
        Some(raw) => raw,
        None => account.fetch_account_data_static::<DirectEventContent>().await.ok()??,
    };
    raw.deserialize().ok()
}

/// A contact: somebody we have a direct chat with (`m.direct`).
pub async fn is_contact(client: &Client, user: &str) -> bool {
    listed(direct_chats(client).await.as_ref(), user)
}

fn listed(direct: Option<&DirectEventContent>, user: &str) -> bool {
    direct.is_some_and(|d| d.iter().any(|(id, rooms)| id.as_str() == user && !rooms.is_empty()))
}

/// Body for display: trimmed, and every run of line breaks (blank lines, spaces between them) collapsed into one `\n`.
pub fn trim_body(body: &str) -> String {
    // Every Unicode line break (not only \n / \r\n: lone \r, NEL, LS, PS) counts; inner indentation is kept.
    let brk = |c: char| matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
    body.split(brk).map(str::trim_end).filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n").trim().to_owned()
}

/// What a notification shows. Title: the sender's name, else the MXID. Subtitle: the MXID (none when it is the title). A room
/// name that is not the sender's own name (a group; in a bridged DM the room is named after the contact) prefixes the text.
#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    pub title: String,
    pub subtitle: Option<String>,
    pub body: String,
}

pub fn shown(sender: &str, sender_id: &str, room: Option<&str>, body: &str) -> Shown {
    let body = trim_body(body);
    // A blank sender name falls back to the MXID (the title is never empty).
    let sender = if sender.trim().is_empty() { sender_id } else { sender };
    let body = match room.filter(|r| !r.trim().is_empty() && *r != sender) {
        Some(r) => format!("{r}: {body}"),
        None => body,
    };
    Shown {
        title: sender.to_owned(),
        subtitle: Some(sender_id.to_owned()).filter(|id| !id.is_empty() && id != sender),
        body,
    }
}

/// HTTP client of the extension: no redirects, HTTPS only unless the sealed homeserver is `http://` (only loopback can be, see
/// matrix-engine `http_builder_for`; the host is not checked here because the only writer of `session.sealed` goes through
/// `HomeserverUrl` in persistence.rs). Same settings as the SDK default otherwise (platform TLS roots, TLS >= 1.2, UA).
/// `embedded_roots` (Android): the platform verifier is never initialised in a process the push started, so TLS verifies
/// against the embedded Mozilla roots, like matrix-engine's `secure_http_builder`.
fn http_for(homeserver: &str, embedded_roots: bool) -> Result<matrix_sdk::reqwest::Client, Fail> {
    use matrix_sdk::reqwest;
    let mut builder = reqwest::Client::builder();
    if embedded_roots {
        builder = builder.tls_certs_only(
            webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().filter_map(|der| reqwest::Certificate::from_der(der).ok()),
        );
    }
    builder
        .user_agent("matrix-rust-sdk")
        .min_tls_version(reqwest::tls::Version::TLS_1_2)
        .redirect(reqwest::redirect::Policy::none())
        .https_only(!homeserver.starts_with("http://"))
        .build()
        .map_err(|e| log_fail("http client", format_args!("{e:?}"), Fail::Store))
}

/// Logs why a read failed and returns `fail`. SDK errors only: never keys, tokens or message text.
fn log_fail(step: &str, why: impl std::fmt::Display, fail: Fail) -> Fail {
    log::warn!("push read: {step} failed: {why}");
    fail
}

/// The extensions' "lite" client: real crypto store, in-memory state store, session restored from `session.sealed`.
pub(crate) async fn lite_client(dir: &Path, pass: &str, holder: &str) -> Result<Client, Fail> {
    let (homeserver, session) = unseal(dir, pass)?;
    let crypto = SqliteCryptoStore::open(dir, Some(pass))
        .await
        .map_err(|e| log_fail("crypto store open", e, Fail::Store))?;
    let lock = CrossProcessLockConfig::MultiProcess {
        holder_name: holder.into(),
    };
    let client = Client::builder()
        .http_client(http_for(&homeserver, cfg!(target_os = "android"))?)
        .homeserver_url(homeserver)
        .disable_well_known_lookup(true)
        // The extension has little memory and never reads the event cache.
        .with_event_cache(false)
        .request_config(
            RequestConfig::new()
                .retry_limit(0)
                .timeout(Duration::from_secs(10)),
        )
        .cross_process_store_config(lock.clone())
        .store_config(StoreConfig::new(lock).crypto_store(crypto))
        .build()
        .await
        .map_err(|e| log_fail("client build", e, Fail::Store))?;
    client
        .restore_session(session)
        .await
        .map_err(|e| log_fail("session restore", e, Fail::Store))?;
    Ok(client)
}

async fn fetch(dir: &Path, pass: &str, room_id: &str, event_id: &str, avatar: bool) -> Result<(Outcome, Option<Vec<u8>>), Fail> {
    // Refused before any IO.
    <&RoomId>::try_from(room_id).map_err(|_| Fail::BadInput)?;
    <&EventId>::try_from(event_id).map_err(|_| Fail::BadInput)?;
    let client = lite_client(dir, pass, HOLDER).await?;
    let outcome = read_event(&client, room_id, event_id, true).await?;
    let picture = match &outcome {
        Outcome::Message { sender_id, .. } | Outcome::Other { sender_id, .. } | Outcome::Ring { sender_id, .. } | Outcome::MissedCall { sender_id, .. } if avatar => {
            // Any failure or timeout: no picture, the notification stays as it is.
            tokio::time::timeout(AVATAR_BUDGET, sender_avatar(&client, room_id, sender_id)).await.ok().flatten()
        }
        _ => None,
    };
    Ok((outcome, picture))
}

/// The `mxc://` URI in a member event's content or a profile answer; blank or missing = none.
fn avatar_uri(v: &Value) -> Option<String> {
    v["avatar_url"].as_str().or(v["content"]["avatar_url"].as_str()).filter(|u| u.starts_with("mxc://")).map(str::to_owned)
}

/// The sender's picture as a small thumbnail (the per-room one first, then the profile's), or None on any failure.
#[allow(deprecated)] // the profile-field endpoint is newer than many homeservers
async fn sender_avatar(client: &Client, room_id: &str, sender_id: &str) -> Option<Vec<u8>> {
    let rid = <&RoomId>::try_from(room_id).ok()?;
    let user = <&matrix_sdk::ruma::UserId>::try_from(sender_id).ok()?.to_owned();
    let member = client
        .send(get_state_event_for_key::v3::Request::new(rid.to_owned(), StateEventType::RoomMember, user.to_string()))
        .await
        .ok()
        .and_then(|r| serde_json::to_value(&r.event_or_content).ok())
        .and_then(|v| avatar_uri(&v));
    let uri = match member {
        Some(u) => u,
        None => client.send(get_avatar_url::v3::Request::new(user)).await.ok()?.avatar_url?.to_string(),
    };
    download_avatar(client, &uri, AVATAR_MAX_BYTES).await
}

/// Thumbnail of `mxc`, refused as soon as more than `max_bytes` arrive (SDK `max_response_size`); only plausible pictures pass.
async fn download_avatar(client: &Client, mxc: &str, max_bytes: usize) -> Option<Vec<u8>> {
    let uri = <&matrix_sdk::ruma::MxcUri>::from(mxc);
    uri.validate().ok()?;
    let request = MediaRequestParameters {
        source: matrix_sdk::ruma::events::room::MediaSource::Plain(uri.to_owned()),
        format: MediaFormat::Thumbnail(MediaThumbnailSettings::with_method(
            matrix_sdk::ruma::api::client::media::get_content_thumbnail::v3::Method::Crop,
            AVATAR_PX.into(),
            AVATAR_PX.into(),
        )),
    };
    use matrix_sdk::media::MediaFetcher as _;
    let config = client.request_config().timeout(Some(AVATAR_BUDGET)).max_response_size(Some(max_bytes));
    let bytes = matrix_sdk::media::DefaultMediaFetcher.fetch_media_content_with_config(client, &request, config, None).await.ok()?;
    plausible_picture(bytes, max_bytes)
}

/// PNG or JPEG magic and within the cap (INImage reads those); the server may return anything.
fn plausible_picture(bytes: Vec<u8>, max_bytes: usize) -> Option<Vec<u8>> {
    let known = bytes.starts_with(&[0x89, b'P', b'N', b'G']) || bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    (known && bytes.len() <= max_bytes).then_some(bytes)
}

/// Fetches, decrypts and classifies one pushed event with an already logged-in `client`. `sync_keys`: when the key is missing, run one
/// encryption sync (the lite client of the extension); false for the app's own client, whose sync brings the keys: then `Encrypted`.
pub async fn read_event(client: &Client, room_id: &str, event_id: &str, sync_keys: bool) -> Result<Outcome, Fail> {
    let rid = <&RoomId>::try_from(room_id).map_err(|_| Fail::BadInput)?;
    let eid = <&EventId>::try_from(event_id).map_err(|_| Fail::BadInput)?;
    let mut synced = false;
    let mut encrypted = false;
    let event = loop {
        let raw = client
            .send(get_room_event::v3::Request::new(
                rid.to_owned(),
                eid.to_owned(),
            ))
            .await
            .map_err(|e| {
                // Without the URL (it carries the room and event ids); Debug keeps the TLS / DNS cause.
                let why = match e {
                    matrix_sdk::HttpError::Reqwest(e) => format!("{:?}", e.without_url()),
                    e => e.to_string(),
                };
                log_fail("event request", why, Fail::Net)
            })?
            .event;
        let plain: Value = serde_json::from_str(raw.json().get()).map_err(|_| Fail::Net)?;
        if plain["type"] != "m.room.encrypted" {
            break plain;
        }
        encrypted = true;
        if let Some(d) = client.decrypt_room_event_raw(&raw, rid).await {
            break serde_json::from_str(d.json().get()).map_err(|_| Fail::Net)?;
        }
        // Key missing: one sync of keys, then one more try; a failed or useless sync leaves the message undecryptable.
        if !sync_keys || synced || sync_encryption(client).await.is_err() {
            return Ok(Outcome::Encrypted);
        }
        synced = true;
    };
    // Cheap early exit: no names for something we do not show.
    if classify(&event, None, None) == Outcome::Suppress {
        return Ok(Outcome::Suppress);
    }
    // No state store: sender name and room name by two small requests.
    let sender =
        <&matrix_sdk::ruma::UserId>::try_from(event["sender"].as_str().unwrap_or_default())
            .ok()
            .map(ToOwned::to_owned);
    let (who, room) = tokio::join!(
        async {
            let Some(user) = sender else { return None };
            // The per-room name first (bridge ghosts often have no global profile name), then the profile.
            let member = client
                .send(get_state_event_for_key::v3::Request::new(
                    rid.to_owned(),
                    StateEventType::RoomMember,
                    user.to_string(),
                ))
                .await
                .ok()
                .and_then(|r| serde_json::to_value(&r.event_or_content).ok())
                .and_then(|v| {
                    v["displayname"]
                        .as_str()
                        .or(v["content"]["displayname"].as_str())
                        .filter(|n| !n.trim().is_empty())
                        .map(str::to_owned)
                });
            if member.is_some() {
                return member;
            }
            #[allow(deprecated)] // the profile-field endpoint is newer than many homeservers
            client
                .send(get_display_name::v3::Request::new(user))
                .await
                .ok()
                .and_then(|r| r.displayname)
        },
        async {
            let r = client
                .send(get_state_event_for_key::v3::Request::new(
                    rid.to_owned(),
                    StateEventType::RoomName,
                    String::new(),
                ))
                .await
                .ok()?;
            let v = serde_json::to_value(&r.event_or_content).ok()?;
            v["name"]
                .as_str()
                .or(v["content"]["name"].as_str())
                .filter(|n| !n.is_empty())
                .map(str::to_owned)
        }
    );
    let outcome = for_me(classify(&event, who, room), &event, client.user_id().map(|u| u.as_str()));
    let now = u64::from(MilliSecondsSinceUnixEpoch::now().0);
    if let Some(me) = client.user_id()
        && is_call_notification(&event)
        && event["sender"] != me.as_str()
        && let Outcome::Other { sender, sender_id, room, .. } = &outcome
    {
        let (sender, sender_id, room) = (sender.clone(), sender_id.clone(), room.clone());
        // A ring of ours that this room would have rung; anything else is an ordinary notification.
        let left = match ring_left(&event, me.as_str(), now) {
            Some(left) if small_room(client, rid).await && may_be_rung(client, rid, me, encrypted).await => Some(left),
            _ => None,
        };
        let contact = is_contact(client, &sender_id).await;
        return Ok(match left {
            Some(0) => Outcome::MissedCall { sender, sender_id, room, contact },
            left => Outcome::Ring { sender, sender_id, room, left_ms: left.unwrap_or(0), contact },
        });
    }
    Ok(outcome)
}

/// The lite client with `room` brought in by one sliding sync pass, ready to send to it (encryption included): `then` runs with the
/// crypto store lock held.
pub async fn with_room<T>(dir: &Path, pass: &str, holder: &str, room: &RoomId, then: impl AsyncFnOnce(matrix_sdk::Room) -> T) -> Result<T, Fail> {
    use matrix_sdk::ruma::{api::client::sync::sync_events::msc4186 as http, assign};
    let client = lite_client(dir, pass, holder).await?;
    client.set_sliding_sync_version(matrix_sdk::sliding_sync::Version::Unstable);
    client.encryption().enable_cross_process_store_lock(holder.into()).await.map_err(|_| Fail::Store)?;
    let ss = client
        .sliding_sync("send")
        .map_err(|_| Fail::Net)?
        .with_to_device_extension(assign!(http::request::ToDevice::default(), { enabled: true }))
        .with_e2ee_extension(assign!(http::request::E2EE::default(), { enabled: true }))
        .poll_timeout(Duration::ZERO)
        .network_timeout(Duration::from_secs(10))
        .build()
        .await
        .map_err(|_| Fail::Net)?;
    ss.add_room_subscriptions(
        &[room],
        Some(assign!(http::request::RoomSubscription::default(), {
            required_state: vec![(StateEventType::RoomEncryption, String::new()), (StateEventType::RoomMember, "$LAZY".into())],
            timeline_limit: UInt::from(0u32),
        })),
        false,
    );
    // Held until the block ends (also on error): matrix-sdk 0.21 locks the store only inside preshare_room_key
    // (room/mod.rs:2520), not around query_keys or encrypt_room_event_raw (room/futures.rs:418). Reentrant: the SDK's own take nests.
    let _lock = client.encryption().spin_lock_store(Some(10_000)).await.map_err(|_| Fail::Store)?;
    ss.sync_once().await.map_err(|_| Fail::Net)?;
    Ok(then(client.get_room(room).ok_or(Fail::Net)?).await)
}

/// A verification request for another member of a group is an ordinary event for us, not a request to us.
fn for_me(outcome: Outcome, event: &Value, me: Option<&str>) -> Outcome {
    match (outcome, event["content"]["to"].as_str()) {
        (Outcome::Verification { sender, sender_id, room }, Some(to)) if me.is_some_and(|me| me != to) => Outcome::Other { sender, sender_id, room, thread_root: None },
        (o, _) => o,
    }
}

/// Blocking entry point: a current-thread runtime (no worker pool inside the extension) bounded by [`BUDGET`].
pub fn run(
    data_dir: &Path,
    tag: &str,
    pass: &str,
    room_id: &str,
    event_id: &str,
) -> Result<Outcome, Fail> {
    run_for(BUDGET, data_dir, tag, pass, room_id, event_id)
}

/// [`run`] plus the sender's picture (PNG/JPEG, at most [`AVATAR_MAX_BYTES`]) when there is one: iOS Communication Notifications.
pub fn run_with_avatar(
    data_dir: &Path,
    tag: &str,
    pass: &str,
    room_id: &str,
    event_id: &str,
) -> Result<(Outcome, Option<Vec<u8>>), Fail> {
    run_inner(BUDGET + AVATAR_BUDGET, data_dir, tag, pass, room_id, event_id, true)
}

/// [`run`] with another time budget (Android: onMessageReceived has about 10 s).
pub fn run_for(
    budget: Duration,
    data_dir: &Path,
    tag: &str,
    pass: &str,
    room_id: &str,
    event_id: &str,
) -> Result<Outcome, Fail> {
    run_inner(budget, data_dir, tag, pass, room_id, event_id, false).map(|(o, _)| o)
}

fn run_inner(
    budget: Duration,
    data_dir: &Path,
    tag: &str,
    pass: &str,
    room_id: &str,
    event_id: &str,
    avatar: bool,
) -> Result<(Outcome, Option<Vec<u8>>), Fail> {
    let dir = data_dir.join(store_path(tag).ok_or(Fail::BadInput)?);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Fail::Net)?
        .block_on(async {
            tokio::time::timeout(budget, fetch(&dir, pass, room_id, event_id, avatar))
                .await
                .unwrap_or_else(|e| Err(log_fail("time budget", e, Fail::Net)))
        })
        // Also the failures with no detail of their own (unseal).
        .inspect_err(|f| log::warn!("push read: no content ({f:?})"))
}

/// The room name when the room is a group: any name that is not the sender's own (same rule as the body prefix in [`shown`]).
fn group_name<'a>(sender: &str, room: Option<&'a str>) -> Option<&'a str> {
    room.filter(|r| !r.trim().is_empty() && *r != sender)
}

fn to_json(o: &Outcome) -> Value {
    match o {
        Outcome::Message { sender, sender_id, body, room, thread_root } => {
            let s = shown(sender, sender_id, room.as_deref(), body);
            // `text`: the body without the room prefix, for the group intent (iOS shows the group name itself).
            json!({"kind": "message", "title": s.title, "subtitle": s.subtitle, "body": s.body, "text": trim_body(body),
                   "sender_id": sender_id, "group": group_name(sender, room.as_deref()), "thread_root": thread_root})
        }
        Outcome::Other { sender, sender_id, room, thread_root } => {
            json!({"kind": "other", "title": sender, "sender_id": sender_id, "group": group_name(sender, room.as_deref()), "thread_root": thread_root})
        }
        // The shell words the text (it has the phone's language); the title is the name, else the MXID.
        Outcome::Verification { sender, sender_id, room } => {
            json!({"kind": "verification", "title": sender, "sender_id": sender_id, "group": group_name(sender, room.as_deref()), "thread_root": null})
        }
        // Not ringing (large room, not addressed to us): the event shows like any other that is not text.
        Outcome::Ring { sender, sender_id, room, left_ms: 0, .. } => {
            json!({"kind": "other", "title": sender, "sender_id": sender_id, "group": group_name(sender, room.as_deref()), "thread_root": null})
        }
        Outcome::Ring { sender, sender_id, room, .. } => {
            json!({"kind": "ring", "title": sender, "sender_id": sender_id, "group": group_name(sender, room.as_deref()), "thread_root": null})
        }
        Outcome::MissedCall { sender, sender_id, room, .. } => {
            json!({"kind": "missed", "title": sender, "sender_id": sender_id, "group": group_name(sender, room.as_deref()), "thread_root": null})
        }
        Outcome::Encrypted => json!({"kind": "encrypted"}),
        Outcome::Suppress => json!({"kind": "suppress"}),
    }
}

/// [`to_json`] plus the text of a call notification; a call [`CallFilter`] refuses is suppressed.
fn push_json(o: &Outcome, data_dir: &Path) -> Value {
    if let Outcome::Ring { contact, .. } | Outcome::MissedCall { contact, .. } = o
        && !CallFilter::read(data_dir).allows(*contact)
    {
        return to_json(&Outcome::Suppress);
    }
    let mut j = to_json(o);
    let (key, english, sender) = match o {
        Outcome::Ring { sender, left_ms: 1.., .. } => ("ring", "Call from {name}", sender),
        Outcome::MissedCall { sender, .. } => ("missed", "Missed call", sender),
        _ => return j,
    };
    let texts: Value = std::fs::read(data_dir.join(CALL_TEXT_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    j["body"] = texts[key].as_str().unwrap_or(english).replace("{name}", sender).into();
    j
}

/// C ABI. Returns 0 and a malloc'd JSON `{kind, title?, subtitle?, body?, text?, sender_id?, group?, thread_root?}` in `*out` (and, when the sender
/// has a picture, its bytes in `*avatar`/`*avatar_len`, freed with [`gnobbi_nse_free_bytes`]), or 1 with `*out` NULL (the shell then shows
/// the generic text). Free with [`gnobbi_nse_free`]. `data_dir` is the App Group data dir (`.../Library/Application Support/Gnobbi`).
///
/// # Safety
/// All string pointers must be valid NUL-terminated strings; `out` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gnobbi_nse_fetch(
    data_dir: *const c_char,
    tag: *const c_char,
    pass: *const c_char,
    room: *const c_char,
    event: *const c_char,
    out: *mut *mut c_char,
    avatar: *mut *mut u8,
    avatar_len: *mut usize,
) -> i32 {
    unsafe {
        *out = std::ptr::null_mut();
        *avatar = std::ptr::null_mut();
        *avatar_len = 0;
    }
    let s = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let (dir, tag, pass, room, event) = (s(data_dir), s(tag), s(pass), s(room), s(event));
    // Preview off (or unknown): nothing is read, the generic text stays.
    if Path::new(&dir).join(NO_PREVIEW_FILE).try_exists().unwrap_or(true) {
        return 1;
    }
    match std::panic::catch_unwind(|| run_with_avatar(Path::new(&dir), &tag, &pass, &room, &event)) {
        Ok(Ok((o, picture))) => {
            unsafe {
                *out = CString::new(push_json(&o, Path::new(&dir)).to_string())
                    .unwrap_or_default()
                    .into_raw()
            };
            if let Some(bytes) = picture {
                let boxed = bytes.into_boxed_slice();
                unsafe {
                    *avatar_len = boxed.len();
                    *avatar = Box::into_raw(boxed) as *mut u8;
                }
            }
            0
        }
        _ => 1,
    }
}

/// # Safety
/// `p`/`len` come from the `avatar` out parameters of [`gnobbi_nse_fetch`] (or `p` is NULL).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gnobbi_nse_free_bytes(p: *mut u8, len: usize) {
    if !p.is_null() {
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(p, len)) })
    }
}

/// # Safety
/// `p` comes from [`gnobbi_nse_fetch`] (or is NULL).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gnobbi_nse_free(p: *mut c_char) {
    if !p.is_null() {
        drop(unsafe { CString::from_raw(p) })
    }
}

/// Peak `phys_footprint` of this process in bytes (what jetsam enforces); 0 off Apple. The shell logs the number, nothing else.
#[unsafe(no_mangle)]
pub extern "C" fn gnobbi_nse_peak_footprint() -> u64 {
    #[cfg(target_vendor = "apple")]
    {
        unsafe extern "C" {
            fn proc_pid_rusage(pid: i32, flavor: i32, buf: *mut u64) -> i32;
            fn getpid() -> i32;
        }
        let mut b = [0u64; 64];
        // RUSAGE_INFO_V4: ri_lifetime_max_phys_footprint is u64 #28 after the 16-byte uuid.
        if unsafe { proc_pid_rusage(getpid(), 4, b.as_mut_ptr()) } == 0 {
            return b[2 + 28];
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(v: Value) -> Value {
        v
    }

    /// Loopback server: counts connections, answers every request with `reply`.
    fn serve(reply: String) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::{io::{Read, Write}, sync::{Arc, atomic::{AtomicUsize, Ordering}}};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let n = hits.clone();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                n.fetch_add(1, Ordering::SeqCst);
                let _ = s.read(&mut [0u8; 2048]);
                let _ = s.write_all(reply.as_bytes());
            }
        });
        (url, hits)
    }

    #[tokio::test]
    async fn http_client_does_not_follow_redirects() {
        use std::sync::atomic::Ordering;
        let (target, target_hits) = serve("HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into());
        let (hs, hs_hits) = serve(format!("HTTP/1.1 302 Found\r\nlocation: {target}/x\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"));
        let r = http_for(&hs, false).unwrap().get(&hs).send().await.unwrap();
        assert_eq!(r.status().as_u16(), 302);
        assert_eq!(hs_hits.load(Ordering::SeqCst), 1);
        assert_eq!(target_hits.load(Ordering::SeqCst), 0);
    }

    /// Homeserver stand-in routed by path; paths containing `redirect_on` get a 307 to `target`.
    fn homeserver(redirect_on: &'static str, target: String, direct: Option<&'static str>) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::{io::{Read, Write}, sync::{Arc, atomic::{AtomicUsize, Ordering}}};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let n = hits.clone();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                n.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let got = s.read(&mut buf).unwrap_or(0);
                let path = String::from_utf8_lossy(&buf[..got]).split(' ').nth(1).unwrap_or("").to_owned();
                let (status, extra, body) = if path.contains(redirect_on) {
                    ("307 Temporary Redirect", format!("location: {target}/x\r\n"), String::new())
                } else if let (true, Some(direct)) = (path.contains("m.direct"), direct) {
                    ("200 OK", String::new(), direct.into())
                } else if path.contains("/versions") {
                    ("200 OK", String::new(), r#"{"versions":["v1.11"]}"#.into())
                } else if path.contains("/event/") {
                    ("200 OK", String::new(), r#"{"type":"m.room.message","event_id":"$e","room_id":"!r:h","sender":"@ann:h","origin_server_ts":1,"content":{"msgtype":"m.text","body":"hi"}}"#.into())
                } else if path.contains("m.room.member") {
                    ("200 OK", String::new(), r#"{"membership":"join","displayname":"Ann","avatar_url":"mxc://h/abc"}"#.into())
                } else {
                    ("404 Not Found", String::new(), r#"{"errcode":"M_NOT_FOUND","error":"no"}"#.into())
                };
                let _ = s.write_all(format!("HTTP/1.1 {status}\r\n{extra}content-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        (url, hits)
    }

    /// `fetch()` itself must not follow a redirect from the homeserver (event or media), whatever the SDK does by default.
    #[tokio::test]
    async fn fetch_follows_no_redirect() {
        use std::sync::atomic::Ordering;
        use matrix_sdk_store_encryption::StoreCipher;
        for redirect_on in ["/event/", "/media/"] {
            let (target, target_hits) = serve("HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into());
            let (hs, hs_hits) = homeserver(redirect_on, target, None);
            let dir = std::env::temp_dir().join(format!("nse-redirect-{}-{}", std::process::id(), redirect_on.trim_matches('/')));
            std::fs::create_dir_all(&dir).unwrap();
            let cipher = StoreCipher::new().unwrap();
            let session = serde_json::json!({"user_id": "@me:h", "device_id": "DEV", "access_token": "tok"});
            let payload = cipher.encrypt_value(&serde_json::json!({"account": 1, "value": {"homeserver": hs, "session": session}})).unwrap();
            let record = serde_json::json!({"version": 1, "cipher": cipher.export("pw").unwrap(), "payload": payload});
            std::fs::write(dir.join("session.sealed"), serde_json::to_vec(&record).unwrap()).unwrap();
            let _ = fetch(&dir, "pw", "!r:h", "$e", true).await;
            std::fs::remove_dir_all(&dir).unwrap();
            assert!(hs_hits.load(Ordering::SeqCst) >= 1, "{redirect_on}: homeserver never reached");
            assert_eq!(target_hits.load(Ordering::SeqCst), 0, "{redirect_on}: redirect followed");
        }
    }

    #[test]
    fn a_contact_is_somebody_listed_with_a_direct_chat() {
        let direct: DirectEventContent = serde_json::from_value(json!({"@a:h": ["!r:h"], "@b:h": []})).unwrap();
        assert!(listed(Some(&direct), "@a:h"));
        assert!(!listed(Some(&direct), "@b:h"), "no chat left");
        assert!(!listed(Some(&direct), "@c:h"), "absent");
        assert!(!listed(None, "@a:h"), "no m.direct");
    }

    /// A ring rings in any room small enough, direct or not; over `RING_MAX_MEMBERS` it is an ordinary event.
    /// Once over it is a missed call only where it would have rung.
    #[tokio::test]
    async fn a_group_ring_rings_only_in_small_rooms() {
        use matrix_sdk_store_encryption::StoreCipher;
        use std::io::{Read, Write};
        // `None`: the server does not say how many, so nothing rings.
        for (members, rings, age) in [(Some(RING_MAX_MEMBERS), true, 0), (Some(RING_MAX_MEMBERS + 1), false, 0), (None, false, 0),
            (Some(RING_MAX_MEMBERS), true, 60_000), (Some(RING_MAX_MEMBERS + 1), false, 60_000), (None, false, 60_000)] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let hs = format!("http://{}", listener.local_addr().unwrap());
            let now = u64::from(MilliSecondsSinceUnixEpoch::now().0) - age;
            std::thread::spawn(move || {
                for mut s in listener.incoming().flatten() {
                    let mut buf = [0u8; 4096];
                    let got = s.read(&mut buf).unwrap_or(0);
                    let path = String::from_utf8_lossy(&buf[..got]).split(' ').nth(1).unwrap_or("").to_owned();
                    let (status, body) = if path.contains("/versions") {
                        ("200 OK", json!({"versions": ["v1.11"]}))
                    } else if path.contains("/event/") {
                        ("200 OK", json!({"type": "m.rtc.notification", "event_id": "$e", "room_id": "!r:h", "sender": "@ann:h", "origin_server_ts": now,
                            "content": {"sender_ts": now, "lifetime": 30_000, "notification_type": "ring", "m.mentions": {"user_ids": ["@me:h"]}}}))
                    } else if let (true, Some(members)) = (path.contains("/joined_members"), members) {
                        let joined: serde_json::Map<_, _> = (0..members).map(|n| (format!("@u{n}:h"), json!({}))).collect();
                        ("200 OK", json!({ "joined": joined }))
                    } else {
                        ("404 Not Found", json!({"errcode": "M_NOT_FOUND", "error": "no"}))
                    };
                    let body = body.to_string();
                    let _ = write!(s, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                }
            });
            let dir = std::env::temp_dir().join(format!("nse-group-ring-{}-{members:?}-{age}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let cipher = StoreCipher::new().unwrap();
            let session = json!({"user_id": "@me:h", "device_id": "DEV", "access_token": "tok"});
            let payload = cipher.encrypt_value(&json!({"account": 1, "value": {"homeserver": hs, "session": session}})).unwrap();
            let record = json!({"version": 1, "cipher": cipher.export("pw").unwrap(), "payload": payload});
            std::fs::write(dir.join("session.sealed"), serde_json::to_vec(&record).unwrap()).unwrap();
            let outcome = fetch(&dir, "pw", "!r:h", "$e", false).await;
            std::fs::remove_dir_all(&dir).unwrap();
            let outcome = outcome.unwrap().0;
            let told = match (rings, age) {
                (true, 0) => matches!(outcome, Outcome::Ring { left_ms: 1.., .. }),
                (true, _) => matches!(outcome, Outcome::MissedCall { .. }),
                (false, _) => matches!(outcome, Outcome::Ring { left_ms: 0, .. }),
            };
            assert!(told, "{members:?} members, {age} ms old: {outcome:?}");
        }
    }

    /// Without the power to take part the ring would only offer an «Answer» that fails: an ordinary notification.
    #[tokio::test]
    async fn a_ring_rings_only_who_may_take_part() {
        use matrix_sdk_store_encryption::StoreCipher;
        use std::io::{Read, Write};
        let closed = json!({"events": {"m.rtc.member": 50}});
        let open_to_me = json!({"events": {"m.rtc.member": 50}, "users": {"@me:h": 50}});
        // (room, power levels answer, who created it, rings)
        let v11 = "!r:h";
        for (n, (room, status, power, creator, rings)) in [
            (v11, "200 OK", closed.clone(), "@me:h", false),
            (v11, "200 OK", open_to_me, "@ann:h", true),
            (v11, "404 Not Found", json!({"errcode": "M_NOT_FOUND", "error": "no"}), "@ann:h", true),
            // Not known: no ring, like the room size.
            (v11, "500 Internal Server Error", json!({"errcode": "M_UNKNOWN", "error": "no"}), "@ann:h", false),
            // Room version 12: the creators have the power without being listed.
            ("!hash", "200 OK", closed.clone(), "@me:h", true),
            ("!hash", "200 OK", closed, "@ann:h", false),
        ]
        .into_iter()
        .enumerate()
        {
            for age in [0, 60_000] {
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let hs = format!("http://{}", listener.local_addr().unwrap());
                let now = u64::from(MilliSecondsSinceUnixEpoch::now().0) - age;
                let power = power.clone();
                std::thread::spawn(move || {
                    for mut s in listener.incoming().flatten() {
                        let mut buf = [0u8; 4096];
                        let got = s.read(&mut buf).unwrap_or(0);
                        let path = String::from_utf8_lossy(&buf[..got]).split(' ').nth(1).unwrap_or("").to_owned();
                        let (status, body) = if path.contains("/versions") {
                            ("200 OK", json!({"versions": ["v1.11"]}))
                        } else if path.contains("/event/%24hash") || path.contains("/event/$hash") {
                            ("200 OK", json!({"type": "m.room.create", "state_key": "", "event_id": "$hash", "sender": creator, "origin_server_ts": 1, "content": {"room_version": "12"}}))
                        } else if path.contains("/event/") {
                            ("200 OK", json!({"type": "m.rtc.notification", "event_id": "$e", "room_id": room, "sender": "@ann:h", "origin_server_ts": now,
                                "content": {"sender_ts": now, "lifetime": 30_000, "notification_type": "ring", "m.mentions": {"user_ids": ["@me:h"]}}}))
                        } else if path.contains("/joined_members") {
                            ("200 OK", json!({"joined": {"@me:h": {}, "@ann:h": {}}}))
                        } else if path.contains("m.room.power_levels") {
                            (status, power.clone())
                        } else {
                            ("404 Not Found", json!({"errcode": "M_NOT_FOUND", "error": "no"}))
                        };
                        let body = body.to_string();
                        let _ = write!(s, "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    }
                });
                let dir = std::env::temp_dir().join(format!("nse-power-{}-{n}-{age}", std::process::id()));
                std::fs::create_dir_all(&dir).unwrap();
                let cipher = StoreCipher::new().unwrap();
                let session = json!({"user_id": "@me:h", "device_id": "DEV", "access_token": "tok"});
                let payload = cipher.encrypt_value(&json!({"account": 1, "value": {"homeserver": hs, "session": session}})).unwrap();
                let record = json!({"version": 1, "cipher": cipher.export("pw").unwrap(), "payload": payload});
                std::fs::write(dir.join("session.sealed"), serde_json::to_vec(&record).unwrap()).unwrap();
                let outcome = fetch(&dir, "pw", room, "$e", false).await;
                std::fs::remove_dir_all(&dir).unwrap();
                let outcome = outcome.unwrap().0;
                let told = match (rings, age) {
                    (true, 0) => matches!(outcome, Outcome::Ring { left_ms: 1.., .. }),
                    (true, _) => matches!(outcome, Outcome::MissedCall { .. }),
                    (false, _) => matches!(outcome, Outcome::Ring { left_ms: 0, .. }),
                };
                assert!(told, "case {n}, {age} ms old: {outcome:?}");
            }
        }
    }

    #[tokio::test]
    async fn https_homeserver_never_sends_plain_http() {
        use std::sync::atomic::Ordering;
        let (url, hits) = serve("HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n".into());
        assert!(http_for("https://hs.example", false).unwrap().get(&url).send().await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    /// Android: the platform verifier is never initialised in a process the push started. Stand-in on Linux: a child
    /// process without any system root, where the platform TLS client cannot be built either.
    #[cfg(target_os = "linux")]
    #[test]
    fn android_client_needs_no_platform_tls() {
        if std::env::var_os("NSE_NO_SYSTEM_ROOTS").is_some() {
            assert!(http_for("https://hs.example", false).is_err(), "stand-in broken: platform TLS still works");
            assert!(http_for("https://hs.example", true).is_ok(), "embedded roots not used");
            return;
        }
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::android_client_needs_no_platform_tls"])
            .envs([("NSE_NO_SYSTEM_ROOTS", "1"), ("SSL_CERT_FILE", "/nonexistent"), ("SSL_CERT_DIR", "/nonexistent")])
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success() && out.contains("1 passed"), "{out}");
    }

    #[test]
    fn tag_maps_to_the_account_folder_and_nothing_else() {
        assert_eq!(
            store_path("3:7:accounts/3"),
            Some(PathBuf::from("accounts/3/account-7"))
        );
        assert_eq!(
            store_path("1:1:profile"),
            Some(PathBuf::from("profile/account-1"))
        );
        for bad in [
            "",
            "3:7",
            "3:7:accounts/4",
            "3:7:../x",
            "3:7:/etc",
            "a:7:profile",
            "3::profile",
            "3:7:accounts/3/..",
            "3:7:accounts/3:x",
        ] {
            assert_eq!(store_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn classifies_what_the_server_pushed() {
        let msg = |t: &str, body: &str| {
            ev(
                json!({"type": "m.room.message", "sender": "@a:h", "content": {"msgtype": t, "body": body}}),
            )
        };
        assert_eq!(
            classify(
                &msg("m.text", "hi"),
                Some("Ann".into()),
                Some("Team".into())
            ),
            Outcome::Message {
                sender: "Ann".into(),
                sender_id: "@a:h".into(),
                body: "hi".into(),
                room: Some("Team".into()),
                thread_root: None
            }
        );
        assert_eq!(
            classify(&msg("m.text", "hi"), None, None),
            Outcome::Message {
                sender: "@a:h".into(),
                sender_id: "@a:h".into(),
                body: "hi".into(),
                room: None,
                thread_root: None
            }
        );
        assert_eq!(
            classify(&msg("m.image", "x.png"), None, None),
            Outcome::Other {
                sender: "@a:h".into(),
                sender_id: "@a:h".into(),
                room: None,
                thread_root: None
            }
        );
        assert_eq!(
            classify(&msg("m.text", ""), None, None),
            Outcome::Other {
                sender: "@a:h".into(),
                sender_id: "@a:h".into(),
                room: None,
                thread_root: None
            }
        );
        let edit = json!({"type": "m.room.message", "sender": "@a:h", "content": {"msgtype": "m.text", "body": "* hi", "m.relates_to": {"rel_type": "m.replace", "event_id": "$e"}}});
        assert_eq!(classify(&edit, None, None), Outcome::Suppress);
        assert_eq!(
            classify(
                &json!({"type": "m.room.redaction", "sender": "@a:h", "content": {}}),
                None,
                None
            ),
            Outcome::Suppress
        );
    }

    fn ring(kind: &str, content: Value) -> Value {
        json!({"type": kind, "sender": "@bob:t", "origin_server_ts": 1_000_000, "content": content})
    }

    fn ring_content() -> Value {
        json!({"sender_ts": 1_000_000, "lifetime": 30_000, "notification_type": "ring", "m.mentions": {"user_ids": ["@me:t"]}})
    }

    #[test]
    fn only_a_live_ring_for_us_rings() {
        for kind in ["org.matrix.msc4075.rtc.notification", "m.rtc.notification"] {
            assert_eq!(ring_left(&ring(kind, ring_content()), "@me:t", 1_010_000), Some(20_000), "{kind}");
        }
        let e = |content| ring("m.rtc.notification", content);
        assert_eq!(ring_left(&e(ring_content()), "@me:t", 1_030_000), Some(0), "expired");
        assert_eq!(ring_left(&e(ring_content()), "@bob:t", 1_010_000), None, "our own");
        assert_eq!(ring_left(&e(ring_content()), "@other:t", 1_010_000), None, "not mentioned");
        let mut c = ring_content();
        c["notification_type"] = "notification".into();
        assert_eq!(ring_left(&e(c), "@me:t", 1_010_000), None, "not a ring");
        let mut c = ring_content();
        c["m.mentions"] = json!({"room": true});
        assert_eq!(ring_left(&e(c), "@me:t", 1_010_000), Some(20_000));
        // A wrong clock of the caller does not keep it ringing, and no ring lasts more than 30 s.
        let mut c = ring_content();
        (c["sender_ts"], c["lifetime"]) = (json!(9_000_000), json!(600_000));
        assert_eq!(ring_left(&e(c), "@me:t", 1_000_000), Some(30_000));
        assert_eq!(ring_left(&ring("m.room.message", ring_content()), "@me:t", 1_010_000), None);
        assert_eq!(ring_left(&e(json!({})), "@me:t", 1_010_000), None);
    }

    #[test]
    fn a_call_says_who_calls_in_the_app_language() {
        let dir = std::env::temp_dir().join(format!("gnobbi-nse-call-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ring = Outcome::Ring { sender: "Ann".into(), sender_id: "@a:t".into(), room: None, left_ms: 20_000, contact: true };
        let silent = Outcome::Ring { sender: "Ann".into(), sender_id: "@a:t".into(), room: None, left_ms: 0, contact: true };
        let missed = Outcome::MissedCall { sender: "Ann".into(), sender_id: "@a:t".into(), room: None, contact: true };
        let said = |o: &Outcome| {
            let j = push_json(o, &dir);
            (j["kind"].as_str().unwrap().to_owned(), j["title"].as_str().unwrap().to_owned(), j["body"].as_str().unwrap_or_default().to_owned())
        };
        let s = |k: &str, b: &str| (k.to_owned(), "Ann".to_owned(), b.to_owned());
        // no file yet, or unreadable: English
        for file in [None, Some("not json"), Some(r#"{"ring": 5}"#)] {
            if let Some(file) = file {
                std::fs::write(dir.join(CALL_TEXT_FILE), file).unwrap();
            }
            assert_eq!(said(&ring), s("ring", "Call from Ann"), "{file:?}");
            assert_eq!(said(&missed), s("missed", "Missed call"), "{file:?}");
        }
        std::fs::write(dir.join(CALL_TEXT_FILE), r#"{"ring": "Chiamata da {name}", "missed": "Chiamata persa"}"#).unwrap();
        assert_eq!(said(&ring), s("ring", "Chiamata da Ann"));
        assert_eq!(said(&missed), s("missed", "Chiamata persa"));
        // a call that does not ring is neither «Call from» nor «Missed call»
        assert_eq!(said(&silent), s("other", ""));
        // anything else is untouched
        assert_eq!(push_json(&Outcome::Encrypted, &dir), json!({"kind": "encrypted"}));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_call_filter_silences_ring_and_missed() {
        let dir = std::env::temp_dir().join(format!("gnobbi-nse-filter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let call = |contact, left_ms| Outcome::Ring { sender: "Ann".into(), sender_id: "@a:t".into(), room: None, left_ms, contact };
        let missed = |contact| Outcome::MissedCall { sender: "Ann".into(), sender_id: "@a:t".into(), room: None, contact };
        let kinds = |contact| [call(contact, 20_000), call(contact, 0), missed(contact)].map(|o| push_json(&o, &dir)["kind"].as_str().unwrap().to_owned());
        let shown = ["ring", "other", "missed"];
        let hidden = ["suppress"; 3];
        assert_eq!(kinds(false), shown, "no file: everybody");
        for (file, contact, stranger) in [
            (r#"{"receive":false,"contacts_only":false}"#, hidden, hidden),
            (r#"{"receive":true,"contacts_only":true}"#, shown, hidden),
            (r#"{"receive":true,"contacts_only":false}"#, shown, shown),
            ("not json", hidden, hidden),
            (r#"{"receive":true}"#, hidden, hidden),
        ] {
            std::fs::write(dir.join(CALL_FILTER_FILE), file).unwrap();
            assert_eq!(kinds(true), contact, "contact, {file}");
            assert_eq!(kinds(false), stranger, "stranger, {file}");
        }
        // There but unreadable (a folder in its place): nobody rings.
        std::fs::remove_file(dir.join(CALL_FILTER_FILE)).unwrap();
        std::fs::create_dir(dir.join(CALL_FILTER_FILE)).unwrap();
        assert_eq!(kinds(true), hidden, "unreadable");
        assert_eq!(kinds(false), hidden, "unreadable");
        // Nothing but the calls is filtered.
        assert_eq!(push_json(&Outcome::Encrypted, &dir), json!({"kind": "encrypted"}));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn a_contact_is_who_we_have_a_direct_chat_with() {
        use matrix_sdk_store_encryption::StoreCipher;
        for (n, (direct, contact)) in [
            (None, false),
            (Some(r#"["not a map"]"#), false),
            (Some(r#"{"@a:h":["!r:h"]}"#), true),
            (Some(r#"{"@a:h":[]}"#), false),
            (Some(r#"{"@b:h":["!r:h"]}"#), false),
        ]
        .into_iter()
        .enumerate()
        {
            let (hs, _) = homeserver("/nothing/", String::new(), direct);
            let dir = std::env::temp_dir().join(format!("nse-contact-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let cipher = StoreCipher::new().unwrap();
            let session = json!({"user_id": "@me:h", "device_id": "DEV", "access_token": "tok"});
            let payload = cipher.encrypt_value(&json!({"account": 1, "value": {"homeserver": hs, "session": session}})).unwrap();
            let record = json!({"version": 1, "cipher": cipher.export("pw").unwrap(), "payload": payload});
            std::fs::write(dir.join("session.sealed"), serde_json::to_vec(&record).unwrap()).unwrap();
            let client = lite_client(&dir, "pw", HOLDER).await.unwrap();
            assert_eq!(is_contact(&client, "@a:h").await, contact, "{direct:?}");
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn the_rest_of_a_call_does_not_notify() {
        for kind in ["m.rtc.member", "org.matrix.msc4143.rtc.member", "org.matrix.msc4310.rtc.decline", "m.rtc.decline"] {
            assert_eq!(classify(&ring(kind, json!({})), None, None), Outcome::Suppress, "{kind}");
        }
    }

    #[test]
    fn a_verification_request_in_a_dm_is_its_own_outcome() {
        let req = json!({"type": "m.room.message", "sender": "@a:h", "content": {"msgtype": "m.key.verification.request", "body": "a:h is requesting to verify your key", "from_device": "D", "methods": ["m.sas.v1"]}});
        let dm = Outcome::Verification { sender: "Ann".into(), sender_id: "@a:h".into(), room: Some("Ann".into()) };
        assert_eq!(classify(&req, Some("Ann".into()), Some("Ann".into())), dm);
        // no display name: the MXID stands in
        let bare = classify(&req, None, None);
        assert_eq!(bare, Outcome::Verification { sender: "@a:h".into(), sender_id: "@a:h".into(), room: None });
        assert_eq!(to_json(&dm), json!({"kind": "verification", "title": "Ann", "sender_id": "@a:h", "group": null, "thread_root": null}));
        assert_eq!(to_json(&bare)["title"], "@a:h");
        // addressed to someone else in a group: not ours
        let mut other = req.clone();
        other["content"]["to"] = "@b:h".into();
        assert!(matches!(for_me(classify(&req, None, None), &other, Some("@me:h")), Outcome::Other { .. }));
        assert!(matches!(for_me(classify(&req, None, None), &other, Some("@b:h")), Outcome::Verification { .. }));
        assert!(matches!(for_me(classify(&req, None, None), &req, Some("@me:h")), Outcome::Verification { .. }));
    }

    #[test]
    fn a_verification_request_with_an_empty_or_blank_name_shows_the_mxid() {
        let req = json!({"type": "m.room.message", "sender": "@a:h", "content": {"msgtype": "m.key.verification.request", "from_device": "D", "methods": ["m.sas.v1"]}});
        for name in ["", " ", "\t\n"] {
            assert!(matches!(classify(&req, Some(name.into()), None), Outcome::Verification { sender, .. } if sender == "@a:h"), "{name:?}");
        }
        // a name is shown as is, whatever it holds
        for name in ["{name}", "Ann <b>&</b>", "مرحبا 😀", &"x".repeat(2000)] {
            assert!(matches!(classify(&req, Some(name.into()), None), Outcome::Verification { sender, .. } if sender == name));
        }
        // an edit or a redaction of the request never alerts again
        let edit = json!({"type": "m.room.message", "sender": "@a:h", "content": {"msgtype": "m.key.verification.request", "m.relates_to": {"rel_type": "m.replace", "event_id": "$x"}, "m.new_content": {"msgtype": "m.text", "body": "e"}}});
        assert!(!matches!(classify(&edit, None, None), Outcome::Verification { .. }), "{:?}", classify(&edit, None, None));
    }

    #[test]
    fn thread_root_comes_from_the_thread_relation_only() {
        let msg = |rel: Value| json!({"type": "m.room.message", "sender": "@a:h", "content": {"msgtype": "m.text", "body": "hi", "m.relates_to": rel}});
        let root = |e: &Value| match classify(e, None, None) {
            Outcome::Message { thread_root, .. } | Outcome::Other { thread_root, .. } => thread_root,
            o => panic!("{o:?}"),
        };
        let thread = msg(json!({"rel_type": "m.thread", "event_id": "$root", "is_falling_back": true, "m.in_reply_to": {"event_id": "$last"}}));
        assert_eq!(root(&thread), Some("$root".into()));
        assert_eq!(to_json(&classify(&thread, None, None))["thread_root"], "$root");
        // a plain reply (not in a thread), a reference and a plain message have no thread root
        assert_eq!(root(&msg(json!({"m.in_reply_to": {"event_id": "$x"}}))), None);
        assert_eq!(root(&msg(json!({"rel_type": "m.reference", "event_id": "$x"}))), None);
        let plain = json!({"type": "m.room.message", "sender": "@a:h", "content": {"msgtype": "m.text", "body": "hi"}});
        assert_eq!(root(&plain), None);
        assert_eq!(to_json(&classify(&plain, None, None))["thread_root"], Value::Null);
    }

    #[test]
    fn malformed_thread_relation_gives_no_thread_root_and_keeps_the_message() {
        let msg = |rel: Value| json!({"type": "m.room.message", "sender": "@a:h", "content": {"msgtype": "m.text", "body": "hi", "m.relates_to": rel}});
        for rel in [json!({"rel_type": "m.thread"}), json!({"rel_type": "m.thread", "event_id": 5}), json!({"rel_type": "m.thread", "event_id": null}), json!("x"), json!([])] {
            match classify(&msg(rel.clone()), None, None) {
                Outcome::Message { thread_root: None, body, .. } => assert_eq!(body, "hi", "{rel}"),
                o => panic!("{rel}: {o:?}"),
            }
        }
        // a non-text thread message (image) keeps its root on the generic path
        let img = json!({"type": "m.room.message", "sender": "@a:h", "content": {"msgtype": "m.image", "body": "i.png", "m.relates_to": {"rel_type": "m.thread", "event_id": "$r"}}});
        assert!(matches!(classify(&img, None, None), Outcome::Other { thread_root: Some(r), .. } if r == "$r"));
    }

    #[test]
    fn a_forwarded_message_notifies_with_its_true_text() {
        let mark = json!({"sender": "@bob:h", "room_id": "!o:h", "event_id": "$o", "content": {"msgtype": "m.text", "body": "the real text"}});
        let fwd = json!({"type": "m.room.message", "sender": "@a:h", "content": {"msgtype": "m.text", "body": "Forwarded from @bob:h - view original message: matrix:roomid/o:h/e/o\nthe real text", "org.matrix.msc4553.forwarded": mark}});
        match classify(&fwd, None, None) {
            Outcome::Message { body, .. } => assert_eq!(body, "the real text"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn body_is_trimmed_and_line_breaks_collapse() {
        assert_eq!(trim_body("\n\n  ciao\n\n\nmondo  "), "ciao\nmondo");
        assert_eq!(trim_body("a\n \t\n\nb"), "a\nb");
        assert_eq!(trim_body(" \n "), "");
    }

    #[test]
    fn dm_and_group_titles() {
        // name present: name + MXID; bridged DM room named after the contact adds nothing
        assert_eq!(
            shown("Idealmedica", "@wa_1:h", Some("Idealmedica"), "\n\nciao"),
            Shown { title: "Idealmedica".into(), subtitle: Some("@wa_1:h".into()), body: "ciao".into() }
        );
        // name absent: MXID alone, no subtitle
        assert_eq!(
            shown("@a:h", "@a:h", None, "hi"),
            Shown { title: "@a:h".into(), subtitle: None, body: "hi".into() }
        );
        // group: sender stays the title, the room name leads the text
        assert_eq!(
            shown("Ann", "@a:h", Some("Team"), " hi "),
            Shown { title: "Ann".into(), subtitle: Some("@a:h".into()), body: "Team: hi".into() }
        );
    }

    #[test]
    fn body_edge_cases() {
        assert_eq!(trim_body(""), "");
        assert_eq!(trim_body("\n\n\r\n \u{2028}\u{85}"), "");
        assert_eq!(trim_body("a\r\n\r\nb\rc"), "a\nb\nc");
        assert_eq!(trim_body("a\u{2028}\u{2029}\u{85}b"), "a\nb");
        assert_eq!(trim_body("a\n\n\n\n\nb"), "a\nb");
        assert_eq!(trim_body("a\nb\nc"), "a\nb\nc"); // single inner breaks stay
        assert_eq!(trim_body("  \n  riga\n    indentata  \n"), "riga\n    indentata");
        assert_eq!(trim_body("\n 🎉 ciao à 日本語 \n\n👩\u{200d}👩\u{200d}👧 \n"), "🎉 ciao à 日本語\n👩\u{200d}👩\u{200d}👧");
        let long = "x".repeat(10_000);
        assert_eq!(trim_body(&format!("\n{long}\n")), long);
    }

    #[test]
    fn title_and_subtitle_edge_cases() {
        // blank name: MXID is the title, no subtitle
        for blank in ["", "   ", "\t\n"] {
            assert_eq!(
                shown(blank, "@a:h", None, "hi"),
                Shown { title: "@a:h".into(), subtitle: None, body: "hi".into() },
                "{blank:?}"
            );
        }
        // name == MXID: no duplicate subtitle
        assert_eq!(shown("@a:h", "@a:h", None, "hi").subtitle, None);
        // blank room name adds no prefix; empty body stays empty
        assert_eq!(shown("Ann", "@a:h", Some("  "), "hi").body, "hi");
        assert_eq!(shown("Ann", "@a:h", Some("Team"), " \n ").body, "Team: ");
        // MXID of a WhatsApp bridge ghost, very long: passed through untouched
        let id = format!("@whatsapp_{}:bridge.example.org", "3".repeat(200));
        let s = shown("Mario Rossi 🇮🇹", &id, None, "ciao");
        assert_eq!((s.title.as_str(), s.subtitle.as_deref()), ("Mario Rossi 🇮🇹", Some(id.as_str())));
        // JSON handed to the Swift shell
        let j = to_json(&Outcome::Message { sender: "Ann".into(), sender_id: "@a:h".into(), body: "\n\nhi\n\n\nyo".into(), room: Some("Team".into()), thread_root: None });
        assert_eq!(
            j,
            json!({"kind": "message", "title": "Ann", "subtitle": "@a:h", "body": "Team: hi\nyo", "text": "hi\nyo", "sender_id": "@a:h", "group": "Team", "thread_root": null})
        );
        // DM (room named like the sender) or no room: not a group
        let dm = to_json(&Outcome::Other { sender: "Ann".into(), sender_id: "@a:h".into(), room: Some("Ann".into()), thread_root: None });
        assert_eq!(dm, json!({"kind": "other", "title": "Ann", "sender_id": "@a:h", "group": null, "thread_root": null}));
    }

    #[test]
    fn bad_input_is_refused_before_any_io() {
        assert_eq!(
            run(Path::new("/nonexistent"), "9:9:profile", "p", "!r:h", "$e"),
            Err(Fail::Store)
        ); // valid shape, no store: generic text
        assert_eq!(
            run(Path::new("/nonexistent"), "../..", "p", "!r:h", "$e"),
            Err(Fail::BadInput)
        );
        assert_eq!(
            run(
                Path::new("/nonexistent"),
                "1:1:profile",
                "p",
                "not a room",
                "$e"
            ),
            Err(Fail::BadInput)
        );
    }

    #[test]
    fn avatar_uri_from_member_or_profile() {
        assert_eq!(avatar_uri(&json!({"content": {"avatar_url": "mxc://h/abc"}})).as_deref(), Some("mxc://h/abc"));
        assert_eq!(avatar_uri(&json!({"avatar_url": "mxc://h/abc"})).as_deref(), Some("mxc://h/abc"));
        for none in [json!({}), json!({"avatar_url": ""}), json!({"avatar_url": "https://h/x.png"}), json!({"avatar_url": null})] {
            assert_eq!(avatar_uri(&none), None, "{none}");
        }
    }

    #[test]
    fn picture_must_be_png_or_jpeg_within_the_cap() {
        let png = [&[0x89u8, b'P', b'N', b'G'][..], &[0; 10]].concat();
        let jpg = [&[0xFFu8, 0xD8, 0xFF][..], &[0; 10]].concat();
        assert_eq!(plausible_picture(png.clone(), 100), Some(png.clone()));
        assert_eq!(plausible_picture(jpg.clone(), 100), Some(jpg));
        assert_eq!(plausible_picture(png.clone(), png.len() - 1), None); // over the cap
        assert_eq!(plausible_picture(b"<html>not found".to_vec(), 100), None); // junk
        assert_eq!(plausible_picture(vec![], 100), None);
    }

    #[test]
    fn failure_leaves_both_abi_outputs_empty() {
        // no store: failure (generic text), the avatar out parameters stay empty
        let c = |s: &str| CString::new(s).unwrap();
        let (dir, tag, pass, room, ev) = (c("/nonexistent"), c("9:9:profile"), c("p"), c("!r:h"), c("$e"));
        let (mut out, mut av, mut len) = (std::ptr::null_mut(), std::ptr::null_mut(), 7usize);
        let rc = unsafe { gnobbi_nse_fetch(dir.as_ptr(), tag.as_ptr(), pass.as_ptr(), room.as_ptr(), ev.as_ptr(), &mut out, &mut av, &mut len) };
        assert_eq!((rc, out.is_null(), av.is_null(), len), (1, true, true, 0));
    }

    #[test]
    fn avatar_bytes_are_freed_with_their_length() {
        let b = vec![1u8, 2, 3].into_boxed_slice();
        let len = b.len();
        let p = Box::into_raw(b) as *mut u8;
        unsafe { gnobbi_nse_free_bytes(p, len) };
        unsafe { gnobbi_nse_free_bytes(std::ptr::null_mut(), 0) };
    }
}
