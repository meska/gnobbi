//! A view of the chat around one message, not joined to the live one: «Go to message» (pin, quote, search hit, link,
//! gallery) and «Go to date», where the standard `timestamp_to_event` endpoint (Matrix 1.6) finds where a day starts, an SDK timeline focused on
//! that message shows it. Which instant a local day starts at is the app's business (`matrix_desktop::calendar`).
use crate::history::{HistoryEvent, ReactionCount};
use crate::media_sdk::THUMB_SIZE;
use crate::operations::{OperationCommand, OperationResult, SharedTab};
use crate::room_sync::Timelines;
use matrix_domain::{AccountId, EventId, RoomScope};
use matrix_sdk::{
    Client, Room, RoomState,
    media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings},
    ruma::{
        MilliSecondsSinceUnixEpoch, OwnedEventId, UInt,
        api::{
            Direction,
            client::room::get_event_by_timestamp,
            error::ErrorKind,
        },
        events::room::MediaSource,
    },
};
use matrix_sdk_ui::timeline::{Timeline, TimelineEventFocusThreadMode, TimelineFocus};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

/// Events around the chosen message, and per further page.
const PAGE: u16 = 50;
/// Pages of `/messages` read past the server's answer while it holds no message (joins, reactions, thread replies).
const SKIP_PAGES: usize = 10;
const DEADLINE: Duration = Duration::from_secs(30);
/// Largest picture taken from the store as a day's thumbnail (the original of an image sent without one).
const THUMB_MAX: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateError {
    /// The server has no `timestamp_to_event`: hide the button.
    Unsupported,
    /// Nothing to show from that day on.
    NoMessage,
    Unavailable,
}

/// The chat around the chosen day, oldest first. Replaced whole by every page.
pub struct DateView {
    /// The first message of the day, or the first one after it: scroll here.
    pub target: EventId,
    pub events: Vec<HistoryEvent>,
    pub reactions: Vec<ReactionCount>,
    /// Nothing older / newer to page. At `at_end` the live chat continues from here, unless this is a `thread`.
    pub at_start: bool,
    pub at_end: bool,
    /// The rows are a thread's: its end is not the live end of the room.
    pub thread: bool,
}

/// One picture already on the device for a day of the asked bounds.
pub struct DayThumb {
    /// Index of the day: `bounds[day]..bounds[day + 1]`.
    pub day: usize,
    pub event_id: EventId,
    pub bytes: Vec<u8>,
}

/// The view held between pages: one per account.
pub(crate) struct Open {
    scope: RoomScope,
    timeline: Arc<Timeline>,
    target: EventId,
    thread: bool,
    // Kept here: a focused SDK timeline shows no «start of room» item.
    at_start: bool,
    at_end: bool,
}
pub(crate) type Slot = Arc<tokio::sync::Mutex<Option<Open>>>;

fn error_of(status: Option<u16>, kind: Option<&ErrorKind>) -> DateError {
    match kind {
        Some(ErrorKind::NotFound) => DateError::NoMessage,
        Some(ErrorKind::Unrecognized) => DateError::Unsupported,
        None if matches!(status, Some(404 | 405)) => DateError::Unsupported,
        _ => DateError::Unavailable,
    }
}

/// The first event of the room at or after `since_ms`, of any type, and its time.
async fn event_at(room: &Room, since_ms: u64) -> Result<(OwnedEventId, u64), DateError> {
    let ts = MilliSecondsSinceUnixEpoch(UInt::new(since_ms).ok_or(DateError::Unavailable)?);
    let request = get_event_by_timestamp::v1::Request::new(room.room_id().to_owned(), ts, Direction::Forward);
    let found = room
        .client()
        .send(request)
        .await
        .map_err(|e| error_of(e.as_client_api_error().map(|e| e.status_code.as_u16()), e.client_api_error_kind()))?;
    Ok((found.event_id, u64::from(found.origin_server_ts.0)))
}

/// A row of the main chat: not an edit, a reaction, a state change, a deleted message or a thread reply.
fn is_message(event: &Value) -> bool {
    let rel = event["content"]["m.relates_to"]["rel_type"].as_str();
    matches!(
        event["type"].as_str(),
        Some("m.room.message" | "m.room.encrypted" | "m.sticker" | "m.poll.start" | "org.matrix.msc3381.poll.start")
    ) && !matches!(rel, Some("m.replace" | "m.thread"))
        && event["unsigned"]["redacted_because"].is_null()
}

fn value(event: &matrix_sdk::deserialized_responses::TimelineEvent) -> Value {
    serde_json::from_str(event.raw().json().get()).unwrap_or_default()
}

fn message_id(event: &matrix_sdk::deserialized_responses::TimelineEvent) -> Option<OwnedEventId> {
    is_message(&value(event)).then(|| event.event_id().map(ToOwned::to_owned)).flatten()
}

/// When our current membership began (profile changes are joins too: they are walked back).
async fn joined_at(room: &Room) -> Option<u64> {
    use matrix_sdk::{deserialized_responses::RawSyncOrStrippedState, ruma::events::room::member::RoomMemberEventContent};
    let state = room.get_state_event_static_for_key::<RoomMemberEventContent, _>(room.own_user_id()).await.ok()??;
    let RawSyncOrStrippedState::Sync(raw) = state else { return None };
    let mut event: Value = serde_json::from_str(raw.json().get()).ok()?;
    for _ in 0..20 {
        let unsigned = &event["unsigned"];
        if unsigned["prev_content"]["membership"] != "join" {
            break;
        }
        let Some(older) = unsigned["replaces_state"].as_str().and_then(|id| OwnedEventId::try_from(id).ok()) else { break };
        let Ok(older) = room.event(&older, None).await else { break };
        event = value(&older);
    }
    event["origin_server_ts"].as_u64()
}

/// The server's answer for `since_ms` with the events around it.
async fn context_at(room: &Room, since_ms: u64, events: u32) -> Result<matrix_sdk::room::EventWithContextResponse, DateError> {
    let (found, _) = event_at(room, since_ms).await?;
    room.event_with_context(&found, true, UInt::from(events), None).await.map_err(|_| DateError::Unavailable)
}

/// `context_at`, starting at our join when the history before it is hidden from us.
async fn context_from(room: &Room, since_ms: u64, events: u32) -> Result<matrix_sdk::room::EventWithContextResponse, DateError> {
    match context_at(room, since_ms, events).await {
        // History hidden before we joined: Tuwunel refuses the lookup itself, Synapse the event it named. Start at our join.
        Err(DateError::Unavailable) => {
            let joined = joined_at(room).await.filter(|joined| *joined > since_ms).ok_or(DateError::Unavailable)?;
            context_at(room, joined, events).await
        }
        context => context,
    }
}

/// The room cut at an instant, for a list read on both sides of it.
pub(crate) struct Around {
    /// The first event from the instant on: neither token is asked to bring it again.
    pub event: Value,
    /// Token towards the room's start, and towards its live end.
    pub older: Option<String>,
    pub newer: Option<String>,
}

/// `None` when nothing was written from `since_ms` on: the instant is past the live end.
pub(crate) async fn around(room: &Room, since_ms: u64) -> Result<Option<Around>, DateError> {
    let context = match context_from(room, since_ms, 0).await {
        Err(DateError::NoMessage) => return Ok(None),
        context => context?,
    };
    Ok(Some(Around { event: context.event.as_ref().map(value).unwrap_or_default(), older: context.prev_batch_token, newer: context.next_batch_token }))
}

/// The first message of the main chat at or after `since_ms`, among those we can read.
async fn first_message(room: &Room, since_ms: u64) -> Result<OwnedEventId, DateError> {
    let context = context_from(room, since_ms, 100).await?;
    if let Some(id) = context.event.iter().chain(&context.events_after).find_map(message_id) {
        return Ok(id);
    }
    let mut from = context.next_batch_token;
    for _ in 0..SKIP_PAGES {
        let Some(token) = from else { break };
        let mut options = matrix_sdk::room::MessagesOptions::forward();
        options.from = Some(token);
        options.limit = UInt::from(100u32);
        let page = room.messages(options).await.map_err(|_| DateError::Unavailable)?;
        if let Some(id) = page.chunk.iter().find_map(message_id) {
            return Ok(id);
        }
        from = if page.chunk.is_empty() { None } else { page.end };
    }
    Err(DateError::NoMessage)
}

/// A timeline on `target`, holding all its event cache does. The SDK applies a page to a live timeline in a task of its own,
/// so right after `paginate_*` it may still miss it: build a new one to read it (no request; drop the old one after).
async fn focused(room: &Room, target: &EventId) -> Result<Arc<Timeline>, DateError> {
    use matrix_sdk_ui::timeline::RoomExt;
    let target = OwnedEventId::try_from(target.as_str()).map_err(|_| DateError::Unavailable)?;
    let timeline = room
        .timeline_builder()
        .with_focus(TimelineFocus::Event {
            target,
            num_context_events: PAGE,
            thread_mode: TimelineEventFocusThreadMode::Automatic { hide_threaded_events: true },
        })
        .build()
        .await
        .map_err(|_| DateError::Unavailable)?;
    Ok(Arc::new(timeline))
}

/// Whether `target` can be opened; `true` when it is a reply in a thread. A deleted or unreadable one is `NoMessage`.
async fn check(room: &Room, target: &EventId) -> Result<bool, DateError> {
    let id = OwnedEventId::try_from(target.as_str()).map_err(|_| DateError::NoMessage)?;
    let event = room.event(&id, None).await.map_err(|e| match &e {
        matrix_sdk::Error::Http(http) => match http.client_api_error_kind() {
            Some(ErrorKind::NotFound | ErrorKind::Forbidden) => DateError::NoMessage,
            _ => DateError::Unavailable,
        },
        _ => DateError::Unavailable,
    })?;
    let event = value(&event);
    if !event["unsigned"]["redacted_because"].is_null() {
        return Err(DateError::NoMessage);
    }
    Ok(event["content"]["m.relates_to"]["rel_type"] == "m.thread")
}

/// The view around `target`; `thread`: the SDK shows its thread, whose end is not the live end of the room.
async fn open(room: &Room, scope: RoomScope, target: EventId, thread: bool) -> Result<Open, DateError> {
    let first = focused(room, &target).await?;
    // A first page forwards: the day is read downwards, and it tells whether the live end is already here.
    let at_end = first.paginate_forwards(PAGE).await.map_err(|_| DateError::Unavailable)?;
    let timeline = focused(room, &target).await?;
    Ok(Open { scope, timeline, target, thread, at_start: false, at_end })
}

/// The rows. With `wait_key` (the opening only) an unreadable target gets the time of its key to come from the backup
/// (the SDK asks for it by itself, then redecrypts what the focused cache holds).
async fn readable(room: &Room, open: &Open, wait_key: bool) -> crate::room_sync::Loaded {
    let mut now = crate::room_sync::loaded(room, &open.timeline).await;
    let unread = |now: &crate::room_sync::Loaded| now.rows.iter().any(|e| e.utd && e.event_id == open.target);
    if wait_key && unread(&now) && room.client().encryption().backups().are_enabled().await {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let Ok(timeline) = focused(room, &open.target).await else { break };
            now = crate::room_sync::loaded(room, &timeline).await;
            if !unread(&now) {
                break;
            }
        }
    }
    now
}

async fn view(timelines: &Timelines, room: &Room, open: &Open, wait_key: bool) -> DateView {
    let mut now = readable(room, open, wait_key).await;
    crate::threads::annotate_unread(timelines, room, &mut now.rows, true).await;
    DateView {
        target: open.target.clone(),
        events: now.rows,
        reactions: now.reactions,
        at_start: open.at_start || now.at_start,
        at_end: open.at_end,
        thread: open.thread,
    }
}

/// The pictures of `content` the store may hold, smallest first. Video files are never asked: only their thumbnail.
fn cache_keys(content: &Value) -> Vec<MediaRequestParameters> {
    let info = &content["info"];
    let own = json!({"url": info["thumbnail_url"], "file": info["thumbnail_file"]});
    let video = content["msgtype"] == "m.video";
    let thumbnail = || MediaFormat::Thumbnail(MediaThumbnailSettings::new(THUMB_SIZE.0.into(), THUMB_SIZE.1.into()));
    let mut keys = Vec::new();
    for (value, original) in [(&own, false), (content, true)] {
        let source = if value["file"].is_object() {
            serde_json::from_value(value["file"].clone()).ok().map(|f| MediaSource::Encrypted(Box::new(f)))
        } else {
            value["url"].as_str().map(|u| MediaSource::Plain(u.into()))
        };
        let Some(source) = source else { continue };
        keys.push(MediaRequestParameters { source: source.clone(), format: thumbnail() });
        // Pictures seen with bigger previews are stored under their own size.
        let (w, h) = crate::media::preview_limit();
        if (w, h) != THUMB_SIZE {
            keys.push(MediaRequestParameters { source: source.clone(), format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(w.into(), h.into())) });
        }
        if !(original && video) {
            keys.push(MediaRequestParameters { source, format: MediaFormat::File });
        }
    }
    keys
}

/// Reads the store only: no request leaves the device.
async fn cached_picture(client: &Client, content: &Value) -> Option<Vec<u8>> {
    for key in cache_keys(content) {
        let read = async { client.media_store().lock().await.ok()?.get_media_content(&key).await.ok()? };
        if let Some(bytes) = crate::media_cache::read(read).await
            && bytes.len() <= THUMB_MAX
            && crate::media_sdk::sniff(&bytes).is_some()
        {
            return Some(bytes);
        }
    }
    None
}

/// The first cached picture of each day, from the messages saved on the device.
async fn day_thumbs(client: &Client, room: &Room, bounds: &[u64]) -> Vec<DayThumb> {
    let Ok((saved, _, _)) = crate::room_sync::stored_events(client, room.room_id()).await else { return Vec::new() };
    let mut items: Vec<_> = saved
        .iter()
        .map(value)
        .filter_map(|v| {
            let item = crate::shared_media::classify(SharedTab::Media, &v).filter(|i| i.thread_root.is_none())?;
            let day = bounds.partition_point(|start| *start <= item.ts).checked_sub(1)?;
            (day + 1 < bounds.len()).then_some((day, item, v))
        })
        .collect();
    items.sort_by_key(|(day, item, _)| (*day, item.ts));
    let mut out: Vec<DayThumb> = Vec::new();
    for (day, item, v) in items {
        if out.last().is_some_and(|t| t.day == day) {
            continue;
        }
        if let Some(bytes) = cached_picture(client, &v["content"]).await {
            out.push(DayThumb { day, event_id: EventId::new(item.event_id), bytes });
        }
    }
    out
}

fn room_of(client: &Client, account: AccountId, scope: &RoomScope) -> Option<Room> {
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok()?;
    client.get_room(&id).filter(|r| scope.account_id == account && r.state() == RoomState::Joined)
}

/// What a view is opened on.
enum At {
    Day(u64),
    Event(EventId),
}

async fn show(client: Client, timelines: Timelines, slot: Slot, account: AccountId, scope: RoomScope, at: At, request: u64) -> OperationResult {
    // Held for the whole open: two quick picks finish in the order they were made.
    let mut held = slot.lock().await;
    *held = None;
    let result = match room_of(&client, account, &scope) {
        Some(room) => {
            let opening = async {
                let (target, thread) = match at {
                    At::Day(since_ms) => (EventId::new(first_message(&room, since_ms).await?.as_str()), false),
                    At::Event(target) => {
                        let thread = check(&room, &target).await?;
                        (target, thread)
                    }
                };
                open(&room, scope.clone(), target, thread).await
            };
            match tokio::time::timeout(DEADLINE, opening).await {
                Ok(Ok(opened)) => {
                    let view = view(&timelines, &room, &opened, true).await;
                    // A reaction, an edit: nothing to scroll to.
                    if view.events.iter().any(|e| e.event_id == view.target) {
                        *held = Some(opened);
                        Ok(view)
                    } else {
                        Err(DateError::NoMessage)
                    }
                }
                Ok(Err(e)) => Err(e),
                Err(_) => Err(DateError::Unavailable),
            }
        }
        None => Err(DateError::Unavailable),
    };
    OperationResult::DateView { scope, request, result }
}

/// The calendar and «go to message» commands of the operation worker.
pub(crate) async fn run(client: Client, timelines: Timelines, slot: Slot, account: AccountId, command: OperationCommand) -> OperationResult {
    match command {
        OperationCommand::DateRange { scope } => {
            let result = match room_of(&client, account, &scope) {
                // The room's first event is both the support probe and the first day that can be picked.
                Some(room) => tokio::time::timeout(DEADLINE, event_at(&room, 0)).await.unwrap_or(Err(DateError::Unavailable)),
                None => Err(DateError::Unavailable),
            };
            OperationResult::DateRange { scope, result: result.map(|(_, ts)| ts) }
        }
        OperationCommand::DayThumbs { scope, bounds } => {
            let thumbs = match room_of(&client, account, &scope) {
                Some(room) => day_thumbs(&client, &room, &bounds).await,
                None => Vec::new(),
            };
            OperationResult::DayThumbs { scope, bounds, thumbs }
        }
        OperationCommand::OpenDate { scope, since_ms, request } => show(client, timelines, slot, account, scope, At::Day(since_ms), request).await,
        OperationCommand::OpenEvent { scope, event, request } => show(client, timelines, slot, account, scope, At::Event(event), request).await,
        OperationCommand::DatePage { scope, newer, request } => {
            let mut held = slot.lock().await;
            let result = match (room_of(&client, account, &scope), held.as_mut().filter(|o| o.scope == scope)) {
                (Some(room), Some(open)) => {
                    let paged = tokio::time::timeout(DEADLINE, async {
                        let reached = if newer { open.timeline.paginate_forwards(PAGE).await } else { open.timeline.paginate_backwards(PAGE).await };
                        let reached = reached.map_err(|_| DateError::Unavailable)?;
                        // The new one subscribes before the old one goes: the cache keeps its pages.
                        open.timeline = focused(&room, &open.target).await?;
                        Ok::<_, DateError>(reached)
                    })
                    .await;
                    match paged {
                        Ok(Ok(reached)) => {
                            open.at_end |= newer && reached;
                            open.at_start |= !newer && reached;
                            Ok(view(&timelines, &room, open, false).await)
                        }
                        _ => Err(DateError::Unavailable),
                    }
                }
                _ => Err(DateError::Unavailable),
            };
            OperationResult::DateView { scope, request, result }
        }
        _ => unreachable!("only the calendar commands come here"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_server_and_an_empty_future_are_told_apart() {
        assert_eq!(error_of(Some(404), Some(&ErrorKind::Unrecognized)), DateError::Unsupported);
        assert_eq!(error_of(Some(404), None), DateError::Unsupported);
        assert_eq!(error_of(Some(405), None), DateError::Unsupported);
        assert_eq!(error_of(Some(404), Some(&ErrorKind::NotFound)), DateError::NoMessage);
        assert_eq!(error_of(Some(500), None), DateError::Unavailable);
        assert_eq!(error_of(None, None), DateError::Unavailable);
    }

    #[test]
    fn only_rows_of_the_main_chat_are_a_first_message() {
        let msg = |kind: &str, content: Value| json!({"type": kind, "content": content});
        assert!(is_message(&msg("m.room.message", json!({"msgtype":"m.text"}))));
        assert!(is_message(&msg("m.room.encrypted", json!({}))));
        assert!(!is_message(&msg("m.room.member", json!({}))));
        assert!(!is_message(&msg("m.reaction", json!({}))));
        for rel in ["m.replace", "m.thread"] {
            assert!(!is_message(&msg("m.room.message", json!({"m.relates_to":{"rel_type":rel}}))), "{rel}");
        }
        assert!(!is_message(&json!({"type":"m.room.message","content":{},"unsigned":{"redacted_because":{}}})));
    }

    #[test]
    fn a_video_is_never_read_whole_for_a_thumbnail() {
        let formats = |content: Value| cache_keys(&content).iter().map(|k| matches!(k.format, MediaFormat::File)).collect::<Vec<_>>();
        assert_eq!(formats(json!({"msgtype":"m.image","url":"mxc://a/b"})), [false, true]);
        assert_eq!(formats(json!({"msgtype":"m.video","url":"mxc://a/b"})), [false]);
        assert_eq!(formats(json!({"msgtype":"m.video","url":"mxc://a/b","info":{"thumbnail_url":"mxc://a/t"}})), [false, true, false]);
    }
}
