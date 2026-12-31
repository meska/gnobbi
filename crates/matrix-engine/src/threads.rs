//! Threads through `matrix-sdk-ui`: the thread view is a `TimelineFocus::Thread` timeline kept next
//! to the room's own, the list is `ThreadListService`. DTOs carry no SDK type.
use crate::history::HistoryError;
use crate::room_sync::{PAGE, Timelines, fill, loaded};
use matrix_domain::EventId;
use matrix_sdk_ui::timeline::thread_list_service::{ThreadListItemEvent, ThreadListService};

pub use crate::history::ThreadPage;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadSummary {
    pub root: EventId,
    pub root_sender: String,
    pub root_name: Option<String>,
    pub root_body: Option<String>,
    pub latest_sender: Option<String>,
    pub latest_name: Option<String>,
    pub latest_body: Option<String>,
    /// When the newest reply (the root, without one) was sent: the list's order.
    pub latest_ts_ms: u64,
    pub num_replies: u32,
    /// Something the room's badge counts is unread in this thread.
    pub unread: bool,
    /// An unread reply names us.
    pub mention: bool,
}

/// Follows (`set` = Some(true)) or unfollows a thread, then reports whether it is followed now; `None` when the
/// server has no thread subscriptions (or anything fails): the UI then shows no entry and nothing is logged.
pub(crate) async fn follow(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    scope: &matrix_domain::RoomScope,
    root: &EventId,
    set: Option<bool>,
) -> Option<bool> {
    if scope.account_id != account || !client.enabled_thread_subscriptions().await.ok()? {
        return None;
    }
    let room = client.get_room(&matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok()?)?;
    let root = matrix_sdk::ruma::EventId::parse(root.as_str()).ok()?;
    match set {
        Some(true) => room.subscribe_thread(root.clone(), None).await.ok()?,
        Some(false) => room.unsubscribe_thread(root.clone()).await.ok()?,
        None => {}
    }
    Some(room.load_or_fetch_thread_subscription(&root).await.ok()?.is_some())
}

/// The count when the whole thread is held locally (its root is among the rows and no reply the SDK
/// counted is missing): `None` when it is not, `Some(None)` for a whole thread without replies.
fn whole_count(now: &crate::room_sync::Loaded, root: &str, counted: u32) -> Option<Option<u32>> {
    let seen = now.rows.iter().filter(|r| r.event_id.as_str() != root).count() as u32;
    (now.rows.iter().any(|r| r.event_id.as_str() == root) && seen >= counted).then(|| Some(seen).filter(|n| *n > 0))
}

/// The reply count already known, without any request.
async fn known_count(timelines: &Timelines, room: &matrix_sdk::Room, root: &matrix_sdk::ruma::EventId, now: &crate::room_sync::Loaded) -> Option<Option<u32>> {
    let sig = crate::thread_counts::signature(room, root).await;
    let key = (room.room_id().to_owned(), root.to_owned());
    match timelines.2.cached(&key, &sig, std::time::Instant::now()) {
        Some(n) => Some(Some(n)),
        None => whole_count(now, root.as_str(), sig.0),
    }
}

/// The reply count of a root a view shows: what is known, else the server's.
pub(crate) async fn count(timelines: &Timelines, room: &matrix_sdk::Room, root: &EventId) -> Option<u32> {
    let root = matrix_sdk::ruma::EventId::parse(root.as_str()).ok()?;
    let thread = timelines.thread(room, &root).await.ok()?;
    match known_count(timelines, room, &root, &loaded(room, &thread).await).await {
        Some(n) => n,
        None => timelines.2.fetch(room, &root).await,
    }
}

/// `want` is the number of replies to try to hold; 0 answers from the cache only.
pub(crate) async fn open(
    timelines: &Timelines,
    room: &matrix_sdk::Room,
    root: &EventId,
    want: usize,
) -> Result<ThreadPage, HistoryError> {
    let root_id = matrix_sdk::ruma::EventId::parse(root.as_str()).map_err(|_| HistoryError::WrongScope)?;
    let main_timeline = timelines.get(room).await?;
    let mut main = loaded(room, &main_timeline).await;
    let thread = timelines.thread(room, &root_id).await?;
    let mut now = loaded(room, &thread).await;
    let replies_before = now.rows.len();
    let mut offline = false;
    // A root the room shows without a thread summary has no replies: the SDK would wait 3 s for a first
    // pagination token that never comes, so a thread cache with no events is not paged then.
    let no_replies = main.rows.iter().find(|r| r.event_id == *root).is_some_and(|r| r.thread.is_none());
    // `want == 0`: the cache only, no network (the panel's first paint).
    let guard = match room.client().event_cache() {
        Some(events) if want > 0 => events.thread(room.room_id(), &root_id).await.ok(),
        _ => None,
    };
    let cache = guard.as_ref().map(|(cache, _)| cache);
    if want > 0 && now.rows.is_empty() {
        if !no_replies {
            let (filled, status) = fill(room, &thread, want.max(PAGE), cache).await;
            now = filled;
            if now.rows.is_empty() && let Err(e) = status {
                return Err(e);
            }
        }
    } else if want > 0 {
        // The SDK loads only the newest saved chunk first: the older saved ones come with a pagination
        // step. A step that has to leave the disk is dropped after 1 s, so a frozen server only delays it.
        let step = tokio::time::timeout(std::time::Duration::from_secs(1), fill(room, &thread, want.max(PAGE), cache)).await;
        now = loaded(room, &thread).await;
        // Each live sync batch left a gap before its chunk: only the newest chunk is reachable without the
        // network. Offline, read the older saved chunks across those gaps (the holes stay gaps in the cache).
        if step.is_err() || matches!(step, Ok((_, Err(_)))) {
            offline = true;
            if let Some(cache) = cache {
                cache.set_read_through_gaps(true);
                let _ = tokio::time::timeout(std::time::Duration::from_secs(1), thread.paginate_backwards(PAGE as u16)).await;
                cache.set_read_through_gaps(false);
                // The timeline applies the chunks in its own task; a disk read lands within milliseconds.
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                now = loaded(room, &thread).await;
            }
        }
    }
    // Offline, the root can sit in an older saved chunk of the room's own timeline (the thread's chunks do not
    // hold it). Online the page does not move the room's view.
    // shortcut: at most 10 disk steps, each cut at 1 s (a step that must leave the disk ends the search).
    for _ in 0..if offline { 10 } else { 0 } {
        let found = |rows: &[crate::history::HistoryEvent]| rows.iter().any(|r| r.event_id == *root);
        if found(&main.rows) || found(&now.rows) || main.at_start {
            break;
        }
        let step = tokio::time::timeout(std::time::Duration::from_secs(1), main_timeline.paginate_backwards(PAGE as u16)).await;
        if !matches!(step, Ok(Ok(_))) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        main = loaded(room, &main_timeline).await;
    }
    // The SDK sends the new reply count of the thread to the room's timeline after a page: read the root again.
    if now.rows.len() != replies_before && !offline {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        main = loaded(room, &main_timeline).await;
    }
    // More unread than held: page back to the first of them (read after the pages above, which recount).
    let unread = crate::thread_badge::unread_replies(room, &root_id).await;
    let whole = |now: &crate::room_sync::Loaded| now.rows.iter().any(|r| r.event_id == *root);
    if want > 0 && !offline && !whole(&now) && (now.rows.len() as u64) < unread {
        // shortcut: at most 400 replies back; a longer unread tail starts at the oldest one held.
        now = fill(room, &thread, unread.min(400) as usize, cache).await.0;
    }
    // No `annotate_unread` here: it paginates every thread in view (network) and the read below zeroes this one.
    let mut root_row = main.rows.into_iter().find(|r| r.event_id == *root);
    let count = known_count(timelines, room, &root_id, &now).await.flatten();
    // The room's own timeline keeps the root's summary current; the thread's copy goes stale.
    if let Some(i) = now.rows.iter().position(|r| r.event_id == *root) {
        let own = now.rows.remove(i);
        root_row = root_row.or(Some(own));
    }
    if let Some(info) = root_row.as_mut().and_then(|r| r.thread.as_mut()) {
        info.num_replies = count;
    }
    let first_unread = crate::thread_watch::first_unread(&now.rows, unread);
    // `now.local`: the thread Timeline's own unsent replies, shown «in invio» until the server's copy replaces them.
    Ok(ThreadPage { root: root_row, replies: now.rows, reactions: now.reactions, at_start: now.at_start, local: now.local, first_unread })
}

/// The thread panel's request: same as `open`, from the account client and a scope. Page only:
/// the receipt is a separate `ThreadRead`, so a frozen server cannot hold the page.
pub(crate) async fn open_scoped(
    client: &matrix_sdk::Client,
    timelines: &Timelines,
    account: matrix_domain::AccountId,
    scope: &matrix_domain::RoomScope,
    root: &EventId,
    want: usize,
) -> Result<Box<ThreadPage>, crate::operations::OperationError> {
    use crate::operations::OperationError as E;
    if scope.account_id != account {
        return Err(E::WrongScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).map_err(|_| E::WrongScope)?;
    let room = client
        .get_room(&id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(E::Unavailable)?;
    let page = open(timelines, &room, root, want).await.map_err(|e| match e {
        HistoryError::Transport => E::Transport,
        HistoryError::Unavailable => E::Unavailable,
        _ => E::WrongScope,
    })?;
    Ok(Box::new(page))
}

/// Receipt on one explicit event of the thread's own `Timeline` (the focus supplies
/// `ReceiptThread::Thread(root)`), with the tag's revocation checked at every poll: a revoked tag
/// never reaches the SDK's send or its retries. The admission point is the first poll.
pub(crate) async fn mark_read_target(
    client: &matrix_sdk::Client,
    timelines: &Timelines,
    account: matrix_domain::AccountId,
    tag: &crate::RequestTag,
    root: &EventId,
    target: &EventId,
    public: bool,
) -> Result<bool, crate::operations::OperationError> {
    use crate::operations::OperationError as E;
    use matrix_sdk::ruma::api::client::receipt::create_receipt::v3::ReceiptType;
    let scope = tag.scope();
    if scope.account_id != account {
        return Err(E::WrongScope);
    }
    if tag.is_cancelled() {
        return Err(E::Unavailable);
    }
    let room_id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).map_err(|_| E::WrongScope)?;
    let root_id = matrix_sdk::ruma::EventId::parse(root.as_str()).map_err(|_| E::InvalidInput)?;
    let target_id = matrix_sdk::ruma::EventId::parse(target.as_str()).map_err(|_| E::InvalidInput)?;
    let room = client
        .get_room(&room_id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(E::Unavailable)?;
    let timeline = timelines.thread(&room, &root_id).await.map_err(|_| E::Unavailable)?;
    // Revocation is checked after each async preparation, not only once before the send.
    if tag.is_cancelled() {
        return Err(E::Unavailable);
    }
    // A receipt on another event would read another thread: the target must be in this timeline.
    if !loaded(&room, &timeline).await.rows.iter().any(|r| r.event_id == *target) {
        return Err(E::InvalidInput);
    }
    if tag.is_cancelled() {
        return Err(E::Unavailable);
    }
    let kind = if public { ReceiptType::Read } else { ReceiptType::ReadPrivate };
    let mut send = std::pin::pin!(timeline.send_single_receipt(kind, target_id));
    std::future::poll_fn(|cx| {
        if tag.is_cancelled() {
            return std::task::Poll::Ready(Err(E::Unavailable));
        }
        send.as_mut()
            .poll(cx)
            .map(|result| result.map_err(|_| E::Transport))
    })
    .await
}

/// A text into the thread's own `Timeline`: the SDK adds `m.thread` (and the fallback) itself, and
/// `send_reply` points at the event answered. Returns once the reply is queued (its local echo is in the thread's `Timeline`);
/// the future it returns ends when the server has the event, so the caller's loop is not held while the server is slow.
#[allow(clippy::too_many_arguments)] // two call sites pass the already-validated scope pieces; a params struct would only move them
pub(crate) async fn send_scoped(
    client: &matrix_sdk::Client,
    timelines: &Timelines,
    account: matrix_domain::AccountId,
    scope: &matrix_domain::RoomScope,
    root: &EventId,
    reply_to: Option<&EventId>,
    body: &str,
    attachment: Option<&crate::sending::Attachment>,
) -> Result<SentInThread, crate::operations::OperationError> {
    use crate::operations::OperationError as E;
    use matrix_sdk::ruma::{EventId as Ruma, RoomId};
    if scope.account_id != account {
        return Err(E::WrongScope);
    }
    if (body.trim().is_empty() && attachment.is_none()) || body.len() > 32768 {
        return Err(E::InvalidInput);
    }
    let room_id = RoomId::parse(scope.room_id.as_str()).map_err(|_| E::WrongScope)?;
    let root_id = Ruma::parse(root.as_str()).map_err(|_| E::InvalidInput)?;
    let reply = reply_to.map(|r| Ruma::parse(r.as_str()).map_err(|_| E::InvalidInput)).transpose()?;
    let room = client
        .get_room(&room_id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(E::Unavailable)?;
    let timeline = timelines.thread(&room, &root_id).await.map_err(|_| E::Unavailable)?;
    if let Some(file) = attachment {
        // Same path as the room's attachments: the thread-focused `Timeline` adds `m.thread` (and the fallback) to media too.
        // shortcut: an attachment is a plain thread message, `reply_to` is not carried; pass `in_reply_to` in the config if replies with files are wanted.
        let request = crate::sending::SendRequest { sticker: None, scope: scope.clone(), transaction_id: crate::sending::fresh_transaction_id(), body: body.to_owned(), attachment: None, poll: None, mentions: Vec::new() };
        let sent = crate::sending::send_attachment(client, &room, &timeline, &request, file, None, timelines.1.clone()).await.map_err(|e| match e {
            crate::sending::SendError::WrongScope => E::WrongScope,
            crate::sending::SendError::InvalidInput | crate::sending::SendError::TooLarge => E::InvalidInput,
            crate::sending::SendError::Unavailable | crate::sending::SendError::Encryption => E::Unavailable,
            crate::sending::SendError::Transport | crate::sending::SendError::Cancelled => E::Transport,
        });
        return Ok(Box::pin(std::future::ready(sent)));
    }
    let content = crate::sending::markdown_content(body, &[]);
    let mut updates = client.send_queue().subscribe();
    match &reply {
        Some(target) => timeline.send_reply(content.into(), target.clone()).await.map(drop),
        None => timeline.send(content.into()).await.map(drop),
    }
    // The target must be in the thread's timeline: a hole (Tuwunel) makes the SDK refuse.
    .map_err(|_| if reply.is_some() { E::Unavailable } else { E::Transport })?;
    Ok(Box::pin(async move {
        crate::operations::sent_event(&mut updates, &room, |e| {
            let r = &e["content"]["m.relates_to"];
            r["rel_type"] == "m.thread"
                && r["event_id"].as_str() == Some(root_id.as_str())
                && reply.as_ref().is_none_or(|t| r["m.in_reply_to"]["event_id"].as_str() == Some(t.as_str()))
        })
        .await
    }))
}

/// The server's answer to a thread send, still to come.
pub(crate) type SentInThread = std::pin::Pin<Box<dyn std::future::Future<Output = Result<EventId, crate::operations::OperationError>> + Send>>;

/// Fills `ThreadInfo.unread` of the rows that are thread roots. The SDK (sliding sync, 0.20.0) has no
/// per-thread counter, so it is read from the thread's own `Timeline`: replies by others after our
/// read marker there (implicit receipts included). Servers do send per-thread counts, but only in
/// classic sync, which the app does not use.
// The reply count is only what is already known (server's cache or whole thread): a view asks for the rest.
// shortcut: reads at most 3 older pages of each thread (until the marker or the root shows); a longer thread's
// unread counts what was read, and a page that is slow to apply is not waited for. One `Timeline` per root.
// `to_root` false (the first emission from the cache) never goes to the network.
pub(crate) async fn annotate_unread(timelines: &Timelines, room: &matrix_sdk::Room, rows: &mut [crate::history::HistoryEvent], to_root: bool) {
    use matrix_sdk::ruma::events::receipt::{ReceiptThread, ReceiptType};
    let Some(me) = room.client().user_id().map(ToOwned::to_owned) else {
        return;
    };
    // All roots at once: each waits for its own pages, one after the other they held the whole view.
    let me = &me;
    futures_util::future::join_all(rows.iter_mut().filter(|r| r.thread.is_some()).map(|row| async move {
        let Ok(root) = matrix_sdk::ruma::EventId::parse(row.event_id.as_str()) else {
            return;
        };
        let Ok(thread) = timelines.thread(room, &root).await else {
            return;
        };
        let Some(info) = row.thread.as_mut() else { return };
        // Our markers that cover this thread: its own, and the unthreaded ones (they cover every thread).
        let mut markers = Vec::new();
        for kind in [ReceiptType::Read, ReceiptType::ReadPrivate] {
            for scope in [ReceiptThread::Thread(root.clone()), ReceiptThread::Unthreaded] {
                if let Ok(Some((id, _))) = room.load_user_receipt(kind.clone(), &scope, me).await {
                    markers.push(id);
                }
            }
        }
        let mut now = loaded(room, &thread).await;
        let position = |now: &crate::room_sync::Loaded| now.rows.iter().rposition(|r| markers.iter().any(|m| m.as_str() == r.event_id.as_str()));
        // `at_start` is not reliable for threads: the root among the rows says the whole thread was read.
        let whole = |now: &crate::room_sync::Loaded| now.rows.iter().any(|r| r.event_id == row.event_id);
        for _ in 0..if to_root { 3 } else { 0 } {
            if position(&now).is_some() || whole(&now) {
                break;
            }
            // One older page and a short wait for its rows (no polling to a deadline: a refresh must not stall).
            let before = now.rows.len();
            if thread.paginate_backwards(PAGE as u16).await.is_err() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            now = loaded(room, &thread).await;
            if now.rows.len() == before {
                break;
            }
        }
        info.num_replies = known_count(timelines, room, &root, &now).await.flatten();
        // Replies by others after the marker; a reply of ours reads everything before it.
        let from = position(&now).map_or(0, |i| i + 1);
        (info.unread, info.mentions) = (0, 0);
        for r in now.rows.iter().skip(from).filter(|r| r.event_id != row.event_id) {
            (info.unread, info.mentions) = if r.outgoing { (0, 0) } else { (info.unread + 1, info.mentions + u32::from(r.highlighted)) };
        }
    }))
    .await;
}

/// Receipt for the thread's newest event, with the thread's root as `thread_id`: the SDK picks
/// `ReceiptThread::Thread` from the thread `Timeline`'s focus, the room's other threads stay unread.
pub(crate) async fn mark_read_scoped(
    client: &matrix_sdk::Client,
    timelines: &Timelines,
    account: matrix_domain::AccountId,
    scope: &matrix_domain::RoomScope,
    root: &EventId,
    public: bool,
) -> Result<bool, crate::operations::OperationError> {
    use crate::operations::OperationError as E;
    use matrix_sdk::ruma::api::client::receipt::create_receipt::v3::ReceiptType;
    if scope.account_id != account {
        return Err(E::WrongScope);
    }
    let room_id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).map_err(|_| E::WrongScope)?;
    let root_id = matrix_sdk::ruma::EventId::parse(root.as_str()).map_err(|_| E::InvalidInput)?;
    let room = client
        .get_room(&room_id)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or(E::Unavailable)?;
    let timeline = timelines.thread(&room, &root_id).await.map_err(|_| E::Unavailable)?;
    let kind = if public { ReceiptType::Read } else { ReceiptType::ReadPrivate };
    timeline.mark_as_read(kind).await.map_err(|_| E::Transport)
}

/// Receipt `main` for the newest event outside every thread. The room's timeline would send an
/// unthreaded one (it still shows thread replies), which reads all threads as well.
pub(crate) async fn mark_main(room: &matrix_sdk::Room, timeline: &matrix_sdk_ui::timeline::Timeline, public: bool) -> Result<bool, matrix_sdk::Error> {
    use matrix_sdk::ruma::{api::client::receipt::create_receipt::v3::ReceiptType, events::receipt};
    use receipt::ReceiptThread;
    let (kind, stored) = if public { (ReceiptType::Read, receipt::ReceiptType::Read) } else { (ReceiptType::ReadPrivate, receipt::ReceiptType::ReadPrivate) };
    let items = timeline.items().await;
    let newest = items.iter().rev().filter_map(|i| i.as_event()).find(|e| {
        e.event_id().is_some() && e.content().as_msglike().is_none_or(|m| m.thread_root.is_none())
    });
    let (Some(id), Some(me)) = (newest.and_then(|e| e.event_id()), room.client().user_id().map(ToOwned::to_owned)) else {
        return Ok(false);
    };
    let current = room.load_user_receipt(stored, &ReceiptThread::Main, &me).await.ok().flatten();
    if current.is_some_and(|(have, _)| have == id) {
        return Ok(false);
    }
    room.send_single_receipt(kind, ReceiptThread::Main, id.to_owned()).await.map(|()| true)
}

/// The line of a thread's root or latest reply: a forwarded message shows its true text, not the fallback with the `matrix:` link.
async fn body(room: &matrix_sdk::Room, event: &ThreadListItemEvent) -> Option<String> {
    let typed = event.content.as_ref()?.as_message()?;
    Some(match crate::room_sync::forwarded_text(room, &event.event_id, None, typed, None).await {
        Some(shown) => shown.body().to_owned(),
        None => typed.body().to_owned(),
    })
}

/// The server's list, newest activity first as it sends it; unread flags are the caller's. Pages until the
/// `wanted` threads are in it.
pub(crate) async fn list(room: &matrix_sdk::Room, wanted: &[matrix_sdk::ruma::OwnedEventId]) -> Result<Vec<ThreadSummary>, HistoryError> {
    use matrix_sdk_ui::timeline::{TimelineDetails, thread_list_service::ThreadListPaginationState};
    let service = ThreadListService::new(room.clone());
    // shortcut: at most 5 pages; an unread thread further down is counted but not listed.
    for _ in 0..5 {
        service.paginate().await.map_err(|_| HistoryError::Transport)?;
        let done = matches!(service.pagination_state(), ThreadListPaginationState::Idle { end_reached: true });
        if done || wanted.iter().all(|w| service.items().iter().any(|i| i.root_event.event_id == *w)) {
            break;
        }
    }
    let name = |e: &ThreadListItemEvent| match &e.sender_profile {
        TimelineDetails::Ready(profile) => profile.display_name.clone(),
        _ => None,
    };
    let mut out = Vec::new();
    for i in service.items().iter() {
        let latest = i.latest_event.as_ref();
        let latest_body = match latest {
            Some(e) => body(room, e).await,
            None => None,
        };
        out.push(ThreadSummary {
            root: EventId::new(i.root_event.event_id.as_str()),
            root_sender: i.root_event.sender.to_string(),
            root_name: name(&i.root_event),
            root_body: body(room, &i.root_event).await,
            latest_sender: latest.map(|e| e.sender.to_string()),
            latest_name: latest.and_then(name),
            latest_body,
            latest_ts_ms: latest.unwrap_or(&i.root_event).timestamp.0.into(),
            num_replies: i.num_replies,
            unread: false,
            mention: false,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod follow_tests {
    use super::*;
    use matrix_sdk::ruma::{
        api::client::{account::register::v3::Request as Register, uiaa::{AuthData, Dummy}},
        api::client::room::create_room::v3::Request as CreateRoom,
        events::room::message::RoomMessageEventContent,
        assign,
    };

    /// `THREAD_FOLLOW_ON` / `THREAD_FOLLOW_OFF`: disposable Synapse URLs with and without `msc4306_enabled`.
    async fn run(url: &str) -> Vec<Option<bool>> {
        let client = matrix_sdk::Client::builder()
            .homeserver_url(url)
            .with_threading_support(matrix_sdk::ThreadingSupport::Enabled { with_subscriptions: true })
            .build()
            .await
            .unwrap();
        let name = format!("u{}", std::process::id());
        client.matrix_auth().register(assign!(Register::new(), { username: Some(name), password: Some("pw-1234567890".into()), auth: Some(AuthData::Dummy(Dummy::new())) })).await.unwrap();
        let room = client.create_room(CreateRoom::new()).await.unwrap();
        let root = room.send(RoomMessageEventContent::text_plain("root")).await.unwrap().response.event_id;
        room.send_raw("m.room.message", serde_json::json!({"msgtype":"m.text","body":"reply","m.relates_to":{"rel_type":"m.thread","event_id":root,"is_falling_back":true,"m.in_reply_to":{"event_id":root}}})).await.unwrap();
        client.sync_once(Default::default()).await.unwrap();
        let (account, scope, root) = (matrix_domain::AccountId::new(1), matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new(room.room_id().as_str()) }, EventId::new(root.as_str()));
        let mut seen = vec![];
        for set in [None, Some(true), None, Some(false)] {
            seen.push(follow(&client, account, &scope, &root, set).await);
        }
        // After «Unfollow» a plain reply of someone else must not follow again; a mention does.
        let other = matrix_sdk::Client::builder().homeserver_url(url).build().await.unwrap();
        let other_name = format!("o{}", std::process::id());
        other.matrix_auth().register(assign!(Register::new(), { username: Some(other_name), password: Some("pw-1234567890".into()), auth: Some(AuthData::Dummy(Dummy::new())) })).await.unwrap();
        let me = client.user_id().unwrap().to_owned();
        room.invite_user_by_id(other.user_id().unwrap()).await.unwrap();
        other.join_room_by_id(room.room_id()).await.unwrap();
        let reply = |mention: bool| serde_json::json!({"msgtype":"m.text","body":if mention { "ping" } else { "plain" },"m.mentions":if mention { serde_json::json!({"user_ids":[me]}) } else { serde_json::json!({}) },"m.relates_to":{"rel_type":"m.thread","event_id":root.as_str(),"is_falling_back":true,"m.in_reply_to":{"event_id":root.as_str()}}});
        for mention in [false, true] {
            other.sync_once(matrix_sdk::config::SyncSettings::new().timeout(std::time::Duration::ZERO)).await.unwrap();
            other.get_room(room.room_id()).unwrap().send_raw("m.room.message", reply(mention)).await.unwrap();
            // The SDK subscribes from its own task: give it a few syncs.
            for _ in 0..5 {
                client.sync_once(matrix_sdk::config::SyncSettings::new().timeout(std::time::Duration::ZERO)).await.unwrap();
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
            seen.push(follow(&client, account, &scope, &root, None).await);
        }
        seen
    }

    #[tokio::test]
    #[ignore = "needs THREAD_FOLLOW_ON and THREAD_FOLLOW_OFF"]
    async fn follow_state_with_and_without_server_support() {
        assert_eq!(run(&std::env::var("THREAD_FOLLOW_ON").unwrap()).await, [Some(false), Some(true), Some(true), Some(false), Some(false), Some(true)]);
        assert_eq!(run(&std::env::var("THREAD_FOLLOW_OFF").unwrap()).await, [None; 6]);
    }
}
