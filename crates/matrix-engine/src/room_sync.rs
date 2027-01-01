//! Backend-only Matrix /sync room projection. Owns one authenticated session.
use crate::{RoomListDiff, RoomSummary, auth::AccountSession};
use matrix_domain::{RoomId, RoomScope};
use matrix_sdk::RoomState;
use matrix_sdk::ruma::events::room::message::MessageType;
use std::{collections::BTreeMap, time::Duration};

pub use crate::{RoomListEvent, RoomSyncStatus, WorkerControl};

#[cfg(test)]
#[path = "room_sync_tests.rs"]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutdownError {
    Runtime,
    WorkerPanicked,
    WriteUnconfirmed,
    DrainDeadline,
}

/// The whole member list from `/members`, with the server's upload limit.
async fn full_members(client: matrix_sdk::Client, account: matrix_domain::AccountId, scope: RoomScope) -> crate::operations::OperationResult {
    let (members, upload_limit) = tokio::join!(
        crate::operations::members(&client, account, &scope),
        tokio::time::timeout(std::time::Duration::from_secs(10), client.load_or_fetch_max_upload_size()),
    );
    let upload_limit = upload_limit.ok().and_then(Result::ok).map(u64::from);
    crate::operations::OperationResult::Members { scope, members, upload_limit, partial: None }
}

/// Own outside the UI entity: request cancellation there, join after GPUI exits.
/// Drop requests stop; only shutdown proves the worker/runtime have terminated.
/// Work of an upper layer that needs the signed-in client (voice calls): it runs on the worker's
/// runtime and is aborted when the account stops.
pub type ClientJob = Box<
    dyn FnOnce(matrix_sdk::Client) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send,
>;

pub struct RoomListWorker {
    jobs: tokio::sync::mpsc::UnboundedSender<ClientJob>,
    media_route: Option<(
        crate::Sender<crate::media::MediaCommand>,
        crate::Receiver<crate::media::MediaEvent>,
    )>,
    verification_route: Option<(
        crate::Sender<crate::verification::VerificationCommand>,
        crate::Receiver<crate::verification::VerificationEvent>,
    )>,
    operation_route: Option<(
        crate::Sender<crate::operations::OperationCommand>,
        crate::Receiver<crate::operations::OperationResult>,
    )>,
    send_route: Option<(
        crate::Sender<crate::sending::SendRequest>,
        crate::Receiver<crate::sending::SendEvent>,
    )>,
    avatars: crate::avatar::AvatarSlot,
    send_control: crate::sending::ControlSlot,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    logout: std::sync::Arc<std::sync::atomic::AtomicBool>,
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    revoked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<Result<(), ShutdownError>>>,
    history_route: Option<(
        crate::Sender<crate::history::HistoryRequest>,
        crate::Receiver<crate::history::HistoryResult>,
    )>,
}
struct EmptyOnDrop(crate::avatar::AvatarSlot);
impl Drop for EmptyOnDrop {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = None;
        }
    }
}
struct EmptyControlOnDrop(crate::sending::ControlSlot);
impl Drop for EmptyControlOnDrop {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = None;
        }
    }
}
struct DoneOnDrop(std::sync::Arc<std::sync::atomic::AtomicBool>);
impl Drop for DoneOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
        crate::wake::now(); // readers of `is_done` only look after a wake
    }
}

impl Drop for RoomListWorker {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
    }
}
impl RoomListWorker {
    pub fn spawn<F, Fut>(login: F) -> std::io::Result<(Self, crate::Receiver<RoomListEvent>)>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<AccountSession, crate::auth::AuthError>> + 'static,
    {
        let (mut sender, receiver) = crate::bounded(std::num::NonZeroUsize::new(64).unwrap());
        let (jobs, mut job_queue) = tokio::sync::mpsc::unbounded_channel::<ClientJob>();
        let (history_commands, mut requests) = crate::bounded::<crate::history::HistoryRequest>(
            std::num::NonZeroUsize::new(8).unwrap(),
        );
        let (mut history_sender, history_events) =
            crate::bounded(std::num::NonZeroUsize::new(8).unwrap());
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (send_commands, mut sends) =
            crate::bounded_writes::<crate::sending::SendRequest>(std::num::NonZeroUsize::new(16).unwrap(), |_| true); // room for a ten-file album
        let (mut send_results, send_events) =
            crate::bounded(std::num::NonZeroUsize::new(8).unwrap());
        let (operation_commands, mut operations) =
            crate::bounded_writes::<crate::operations::OperationCommand>(
                std::num::NonZeroUsize::new(8).unwrap(),
                |c| matches!(c, crate::operations::OperationCommand::Apply(_) | crate::operations::OperationCommand::ThreadSend { .. } | crate::operations::OperationCommand::SendLocation { .. } | crate::operations::OperationCommand::RememberPlace { .. } | crate::operations::OperationCommand::LiveStart { .. } | crate::operations::OperationCommand::LiveStop { .. }),
            );
        let (mut operation_results, operation_events) =
            crate::bounded(std::num::NonZeroUsize::new(8).unwrap());
        let (verification_commands, verification_requests) =
            crate::bounded(std::num::NonZeroUsize::new(8).unwrap());
        let (verification_results, verification_events) =
            crate::bounded(std::num::NonZeroUsize::new(8).unwrap());
        let cancelled = stop.clone();
        let logout = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let revoked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (worker_logout, worker_done, worker_revoked) = (logout.clone(), done.clone(), revoked.clone());
        let avatars = crate::avatar::AvatarSlot::default();
        let worker_avatars = avatars.clone();
        let send_control = crate::sending::ControlSlot::default();
        let worker_control = send_control.clone();
        let (media_commands, mut media_requests) =
            crate::bounded_writes::<crate::media::MediaCommand>(std::num::NonZeroUsize::new(2).unwrap(), |c| matches!(c, crate::media::MediaCommand::Send { .. }));
        let (mut media_results, media_events) =
            crate::bounded(std::num::NonZeroUsize::new(2).unwrap());
        let thread = std::thread::Builder::new()
            .name("matrix-room-sync".into())
            // The waiter chain of the SDK room list that overflowed 2 MiB at quit no longer grows (stable_waker).
            // shortcut: stack kept as a safety net; drop it after a long macOS session has quit cleanly without it.
            // Memory is reserved, not committed.
            .stack_size(256 << 20)
            .spawn(move || {
                // Declared first, so it drops after the runtime and the session.
                let _done = DoneOnDrop(worker_done);
                // Dropped before `_done`, after the runtime: the window must not keep the client.
                let _avatars = EmptyOnDrop(worker_avatars.clone());
                let _control = EmptyControlOnDrop(worker_control.clone());
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return Err(ShutdownError::Runtime);
                };
                runtime.block_on(async move {
                    if sender
                        .send(RoomListEvent::Status(RoomSyncStatus::Connecting))
                        .await
                        .is_err()
                    {
                        return unstarted_shutdown(
                            &mut sends,
                            &mut operations,
                            &mut media_requests,
                        )
                        .await;
                    }
                    // A panic while signing in (e.g. a TLS verifier that is not set up) must end as a
                    // failed sign-in, not leave the UI waiting forever on a dead worker.
                    let mut login = std::pin::pin!(login());
                    let guarded = std::future::poll_fn(|cx| {
                        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            login.as_mut().poll(cx)
                        }));
                        match polled {
                            Ok(std::task::Poll::Pending) => std::task::Poll::Pending,
                            Ok(std::task::Poll::Ready(out)) => std::task::Poll::Ready(out),
                            Err(_) => std::task::Poll::Ready(Err(crate::auth::AuthError::Transport)),
                        }
                    });
                    let session = match until_stopped(&cancelled, guarded).await {
                        None => {
                            return unstarted_shutdown(
                                &mut sends,
                                &mut operations,
                                &mut media_requests,
                            )
                            .await;
                        }
                        Some(Ok(session)) => session,
                        Some(Err(_)) => {
                            let _ = sender
                                .send(RoomListEvent::Status(RoomSyncStatus::AuthenticationFailed))
                                .await;
                            return unstarted_shutdown(
                                &mut sends,
                                &mut operations,
                                &mut media_requests,
                            )
                            .await;
                        }
                    };
                    let mut sync = RoomSync::new(session);
                    let client = sync.session.client.as_ref().unwrap().clone();
                    // The SDK default is online: until the shell says otherwise (its privacy option), no sync may publish it.
                    let _ = client.set_presence(matrix_sdk::ruma::presence::PresenceState::Offline, None, false).await;
                    let account = sync.session.account_id();
                    let media_client = client.clone();
                    let jobs_client = client.clone();
                    let jobs_task = tokio::spawn(async move {
                        // Dropping the set, with this task, aborts what it runs.
                        let mut running = tokio::task::JoinSet::new();
                        while let Some(job) = job_queue.recv().await {
                            running.spawn(job(jobs_client.clone()));
                        }
                        while running.join_next().await.is_some() {}
                    });
                    let push_task = tokio::spawn(crate::push::keep_registered(
                        client.clone(),
                        crate::auth::DEVICE_NAME,
                        sync.session.store.as_ref().and_then(|s| s.path.parent()).map(std::path::Path::to_path_buf),
                        account,
                    ));
                    if let Some(fetcher) = crate::avatar_cache::AvatarFetcher::new(
                        &sync.session,
                        tokio::runtime::Handle::current(),
                    ) && let Ok(mut slot) = worker_avatars.lock()
                    {
                        *slot = Some(Box::new(fetcher));
                    }
                    let video_dir = sync.session.store.as_ref().and_then(|s| {
                        let dir = s.video_dir();
                        // iOS/Android: a run killed or closed with a decrypted file left over; desktop may still have a player on them.
                        #[cfg(any(target_os = "ios", target_os = "android"))]
                        crate::video_file::purge_leftovers(&dir);
                        // Linux: the store lock is held, so nothing else uses the directory; a player of the dead run may keep its open file.
                        #[cfg(target_os = "linux")]
                        crate::video_file::purge_leftovers_once(&dir);
                        match crate::fsx::create_private_dir(&dir) {
                            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => None,
                            _ => Some(dir),
                        }
                    });
                    #[cfg(any(target_os = "ios", target_os = "macos"))]
                    let poster_context = sync.session.store.as_ref().and_then(|store| store.poster_context());
                    let media_stop = cancelled.clone();
                    let mut media_task = tokio::spawn(async move {
                        let mut clean = true;
                        let mut cache = crate::media::MediaCache::new(8 * 1024 * 1024);
                        // Saves run in their own tasks (a big file must not hold the thumbnails) and report here.
                        let (saved_tx, mut saved_rx) = tokio::sync::mpsc::unbounded_channel();
                        while let Some(command) = next_media_command(
                            &media_stop,
                            &mut media_requests,
                            &mut saved_rx,
                            &mut media_results,
                        )
                        .await
                        {
                            use crate::media::{MediaCommand, MediaEvent};
                            let result = match command {
                                MediaCommand::Send {
                                    scope,
                                    transaction,
                                    bytes,
                                } => {
                                    let result = crate::media_sdk::send_png(
                                        &media_client,
                                        account,
                                        &scope,
                                        &transaction,
                                        bytes,
                                    )
                                    .await;
                                    MediaEvent::Sent {
                                        scope,
                                        transaction,
                                        result,
                                    }
                                }
                                MediaCommand::Download {
                                    tag,
                                    event,
                                    original,
                                    original_allowed,
                                } => {
                                    matrix_domain::vtrace!("engine loop got Download id={} original={} cancelled={}", event.as_str(), original, tag.is_cancelled());
                                    if tag.is_cancelled()
                                        || media_stop.load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        continue;
                                    }
                                    let mut seen = None;
                                    let read = async {
                                        if let Some(downloaded) = cached_image(&mut cache, &tag, &event, original).await? {
                                            Ok(downloaded)
                                        } else {
                                            let downloaded = crate::media_sdk::download_png(
                                                &media_client,
                                                account,
                                                &tag,
                                                &event,
                                                original,
                                                original_allowed,
                                                &mut seen,
                                            )
                                            .await?;
                                            cache_download(&mut cache, &tag, &event, original, &downloaded);
                                            Ok(downloaded)
                                        }
                                    };
                                    // The large view shows how far its original is.
                                    let read = crate::media_sdk::reporting(read, |received, total| {
                                        if original { let _ = saved_tx.send(MediaEvent::Progress { tag: tag.clone(), event: event.clone(), received, total }); }
                                    });
                                    let Some(result) = until_stopped(&media_stop, read).await
                                    else {
                                        continue;
                                    };
                                    matrix_domain::vtrace!("engine loop done Download id={} original={} ok={}", event.as_str(), original, result.is_ok());
                                    if original && let Some(format) = original_format(seen, &result, &tag, &event) {
                                        let _ = media_results.send(MediaEvent::Format { event: event.clone(), format }).await;
                                    }
                                    MediaEvent::Downloaded { tag, event, result }
                                }
                                MediaCommand::OpenVideo { tag, event } => {
                                    if tag.is_cancelled()
                                        || media_stop.load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        continue;
                                    }
                                    let results = &mut media_results;
                                    let (scope, id) = (tag.clone(), event.clone());
                                    let read = async {
                                        let profile = video_dir
                                            .as_deref()
                                            .ok_or(crate::media::MediaError::Failed)?;
                                        crate::video_file::download_video(
                                            &media_client,
                                            account,
                                            &tag,
                                            &event,
                                            profile,
                                            crate::video_file::MAX_VIDEO_BYTES,
                                            |received, total| {
                                                let _ = saved_tx.send(MediaEvent::Progress { tag: tag.clone(), event: event.clone(), received, total });
                                            },
                                        )
                                        .await
                                    };
                                    // The result first, then the store; a stopping worker drops both.
                                    let keep = crate::media_cache::deliver_then_keep(&media_stop, read, async |result| {
                                        let _ = results.send(MediaEvent::VideoDownloaded { tag: scope, event: id, result }).await;
                                    });
                                    keep.await;
                                    continue;
                                }
                                MediaCommand::VideoBytes { tag, event } => {
                                    #[cfg(any(target_os = "ios", target_os = "macos"))]
                                    {
                                        if !tag.is_cancelled() {
                                            spawn_video_bytes(&media_client, account, &media_stop, &saved_tx, tag, event);
                                        }
                                        continue;
                                    }
                                    #[cfg(not(any(target_os = "ios", target_os = "macos")))]
                                    {
                                        if tag.is_cancelled() || media_stop.load(std::sync::atomic::Ordering::Acquire) { continue; }
                                        let read = crate::video_file::video_bytes(&media_client, account, &tag, &event, crate::video_file::MAX_VIDEO_BYTES, |received, total| {
                                            let _ = saved_tx.send(MediaEvent::Progress { tag: tag.clone(), event: event.clone(), received, total });
                                        });
                                        let results = &mut media_results;
                                        let keep = crate::media_cache::deliver_then_keep(&media_stop, read, async |result| {
                                            let _ = results.send(MediaEvent::VideoBytes { tag: tag.clone(), event: event.clone(), result }).await;
                                        });
                                        keep.await;
                                        continue;
                                    }
                                }
                                MediaCommand::OpenAudio { tag, event } => {
                                    if tag.is_cancelled()
                                        || media_stop.load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        continue;
                                    }
                                    let read = async {
                                        // Decoded in memory: the same cap images already use.
                                        crate::video_file::download_audio(
                                            &media_client,
                                            account,
                                            &tag,
                                            &event,
                                            crate::media::MAX_MEDIA_BYTES,
                                        )
                                        .await
                                    };
                                    let Some(result) = until_stopped(&media_stop, read).await
                                    else {
                                        continue;
                                    };
                                    MediaEvent::AudioOpened { tag, event, result }
                                }
                                MediaCommand::Save { tag, event, path } => {
                                    if !tag.is_cancelled() {
                                        spawn_save(&media_client, account, &media_stop, &saved_tx, tag, event, path);
                                    }
                                    continue;
                                }
                                #[cfg(feature = "stt-whisper")]
                                MediaCommand::SpeechAudio { tag, event } => {
                                    if !tag.is_cancelled() {
                                        let (client, stop, done) = (media_client.clone(), media_stop.clone(), saved_tx.clone());
                                        tokio::spawn(async move {
                                            let fetch = crate::transcribe::fetch_event_audio(&client, account, &tag, &event);
                                            if let Some(result) = until_stopped(&stop, fetch).await {
                                                let _ = done.send(MediaEvent::SpeechAudio { tag, event, result });
                                            }
                                        });
                                    }
                                    continue;
                                }
                                MediaCommand::Prefetch { tag, event, max_bytes } => {
                                    if !tag.is_cancelled() {
                                        spawn_prefetch(&media_client, account, &media_stop, &saved_tx, tag, event, max_bytes);
                                    }
                                    continue;
                                }
                                MediaCommand::VideoThumbnail { tag, event } => {
                                    if tag.is_cancelled()
                                        || media_stop.load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        continue;
                                    }
                                    let read = async {
                                        // No server thumbnail: the first frame of the file once the app holds it; until then no picture to draw.
                                        let server = crate::media_sdk::download_video_thumbnail(
                                            &media_client,
                                            account,
                                            &tag,
                                            &event,
                                        )
                                        .await?;
                                        let file = server.is_none().then(|| crate::media::auto_get(tag.scope(), &event)).flatten();
                                        #[cfg(any(target_os = "ios", target_os = "macos"))]
                                        let frame = {
                                            let context = poster_context.as_ref().and_then(|(dir, lock, gate)| Some((dir.clone(), lock.try_clone().ok()?, gate.clone())));
                                            move |bytes: &[u8]| {
                                                let (dir, _lock, gate) = context?;
                                                let _active = gate.decoding.blocking_lock();
                                                if !gate.enabled.load(std::sync::atomic::Ordering::Acquire) { return None; }
                                                crate::video_frame::first_frame(bytes, &dir)
                                            }
                                        };
                                        #[cfg(not(any(target_os = "ios", target_os = "macos")))]
                                        let frame = crate::video_frame::first_frame;
                                        crate::media_sdk::video_poster(server, file, frame, &tag).await
                                    };
                                    let Some(result) = until_stopped(&media_stop, read).await
                                    else {
                                        continue;
                                    };
                                    MediaEvent::Downloaded { tag, event, result }
                                }
                            };
                            let failed = matches!(
                                &result,
                                crate::media::MediaEvent::Sent { result: Err(_), .. }
                            );
                            if !matches!(
                                until_stopped(&media_stop, media_results.send(result)).await,
                                Some(Ok(()))
                            ) && failed
                            {
                                clean = false;
                            }
                        }
                        crate::media::auto_clear(account);
                        clean
                    });
                    let cache_task = tokio::spawn(crate::media_cache::serve(
                        client.clone(),
                        sync.session.store.as_ref().map(|s| s.path.clone()),
                    ));
                    let verification_task = tokio::spawn(crate::verification::run_service(
                        client.clone(),
                        account,
                        verification_requests,
                        verification_results,
                        sync.session.store.as_ref().map(|s| s.path.clone()),
                    ));
                    let operation_client = client.clone();
                    let presence = crate::presence::Publisher::default();
                    let presence_close = presence.clone();
                    // One set with the room list: it reads the reader circles from the views' timelines.
                    let timelines = sync.timelines.clone();
                    let operation_timelines = timelines.clone();
                    let operation_state = sync.operation_state.clone();
                    let room_list = sync.room_list.subscribe();
                    let operation_stop = cancelled.clone();
                    let mut operations_task = tokio::spawn(async move {
                        let mut clean = true;
                        use crate::operations::{OperationCommand, OperationResult};
                        let mut search = crate::user_search::UserSearch::for_client(operation_client.clone());
                        let mut search_rx = search.as_ref().map(|s| s.subscribe());
                        // Message search of the open room: one instance, replaced when the room changes.
                        let mut messages: Option<(RoomScope, crate::message_search::MessageSearch)> = None;
                        let mut messages_rx: Option<tokio::sync::watch::Receiver<crate::operations::MessageSearchState>> = None;
                        // Shared media of the open room: one instance, replaced when the room or the tab changes.
                        let mut shared: Option<(RoomScope, crate::operations::SharedTab, crate::shared_media::SharedMedia)> = None;
                        let mut shared_rx: Option<tokio::sync::watch::Receiver<crate::operations::SharedState>> = None;
                        // The chat opened on a day of the calendar, kept for its further pages.
                        let date_view = crate::date_jump::Slot::default();
                        // Rooms whose shared-media lists the session holds: the sync's news for them is passed on (items, redactions, gaps).
                        let mut shared_watched = std::collections::HashSet::<matrix_sdk::ruma::OwnedRoomId>::new();
                        let mut room_updates = operation_client.subscribe_to_all_room_updates();
                        // Message search of all rooms (room list): one instance for the account's life.
                        let mut everywhere = crate::message_search::MessageSearch::everywhere(operation_client.clone());
                        let mut everywhere_rx = everywhere.subscribe();
                        // The index grows with every event of the cache (sync, backfill): one refresh of the answer once the events pause (at most REFRESH_MAX after the first).
                        let mut cache_updates = operation_client.event_cache().map(|c| c.subscribe_to_room_generic_updates());
                        let (mut refresh_at, mut refresh_since): (Option<tokio::time::Instant>, Option<tokio::time::Instant>) = (None, None);
                        let rooms_client = operation_client.clone();
                        let mut rooms = crate::search::Search::<(Option<String>, Option<crate::operations::DirectoryKind>), crate::operations::DirectoryRoom>::new(
                            (None, None),
                            move |term, (server, kind), since| {
                                let client = rooms_client.clone();
                                async move {
                                    crate::operations::public_rooms(&client, &term, server.as_deref(), since, crate::search::PAGE, kind).await
                                }
                            },
                        );
                        let mut rooms_rx = rooms.subscribe();
                        // One receipt in flight per account, polled beside the commands: a page never waits for it.
                        type InFlightReceipt = Option<(
                            crate::RequestTag,
                            std::pin::Pin<Box<dyn std::future::Future<Output = OperationResult> + Send>>,
                        )>;
                        let mut receipt: InFlightReceipt = None;
                        // Joins in flight (key = command target) and their `Slow` notices; dropped with the loop on stop.
                        let mut joins = tokio::task::JoinSet::<OperationResult>::new();
                        let mut joining = std::collections::HashSet::<String>::new();
                        let mut sticker_edits = crate::stickers::EditQueue::default();
                        let mut typing_notices = crate::stickers::EditQueue::default();
                        let mut read_marks = crate::stickers::EditQueue::default();
                        // Live location: the shares of the open room, and the user's own running shares by room.
                        let mut live_seen: Option<(RoomScope, crate::live_location::Shares)> = None;
                        let mut live_own = std::collections::HashMap::<String, crate::live_location::LiveShare>::new();
                        // Join requests of the room whose info panel is open: one watch, replaced or closed by `WatchKnocks`.
                        let mut knocks: Option<(RoomScope, crate::knock_requests::Watch)> = None;
                        let mut _pinned: Option<crate::pinned::Following> = None;
                        let mut _threads: Option<crate::pinned::Following> = None;
                        let (join_progress_tx, mut join_progress) = tokio::sync::mpsc::unbounded_channel::<OperationResult>();
                        // Once per start: where the last sent point was.
                        if let Some((fix, zoom)) = crate::location::last_place(&operation_client).await {
                            let _ = until_stopped(&operation_stop, operation_results.send(OperationResult::LastPlace(fix, zoom))).await;
                        }
                        loop {
                            let command = tokio::select! {
                                command = shutdown_receive(&operation_stop, &mut operations) => {
                                    match command {
                                        Some(command) => command,
                                        None => break,
                                    }
                                }
                                Some(()) = async {
                                    match &mut search_rx {
                                        Some(rx) => rx.changed().await.ok(),
                                        None => std::future::pending().await,
                                    }
                                } => {
                                    let state = search_rx.as_mut().unwrap().borrow_and_update().clone();
                                    let all_available = search.as_ref().is_some_and(|s| s.all_available());
                                    let sent = until_stopped(
                                        &operation_stop,
                                        operation_results.send(OperationResult::UserSearch { state, all_available }),
                                    )
                                    .await;
                                    clean &= matches!(sent, Some(Ok(())) | None);
                                    continue;
                                }
                                Some(()) = async {
                                    match &mut messages_rx {
                                        Some(rx) => rx.changed().await.ok(),
                                        None => std::future::pending().await,
                                    }
                                } => {
                                    let state = messages_rx.as_mut().unwrap().borrow_and_update().clone();
                                    if let Some((scope, _)) = &messages {
                                        let sent = until_stopped(
                                            &operation_stop,
                                            operation_results.send(OperationResult::MessageSearch { scope: scope.clone(), state }),
                                        )
                                        .await;
                                        clean &= matches!(sent, Some(Ok(())) | None);
                                    }
                                    continue;
                                }
                                Some(()) = async {
                                    match &mut shared_rx {
                                        Some(rx) => rx.changed().await.ok(),
                                        None => std::future::pending().await,
                                    }
                                } => {
                                    let state = shared_rx.as_mut().unwrap().borrow_and_update().clone();
                                    if let Some((scope, tab, _)) = &shared {
                                        let sent = until_stopped(
                                            &operation_stop,
                                            operation_results.send(OperationResult::SharedMedia { scope: scope.clone(), tab: *tab, state }),
                                        )
                                        .await;
                                        clean &= matches!(sent, Some(Ok(())) | None);
                                    }
                                    continue;
                                }
                                update = room_updates.recv() => {
                                    let updates = match update {
                                        Ok(u) => Some(u),
                                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => None,
                                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                            room_updates = operation_client.subscribe_to_all_room_updates();
                                            None
                                        }
                                    };
                                    #[cfg(feature = "stt-whisper")]
                                    {
                                        let mut invalidations = Vec::new();
                                        if let Some(updates) = updates.as_ref() {
                                            for id in updates.left.keys() {
                                                invalidations.push((Some(RoomScope { account_id: account, room_id: RoomId::new(id.as_str()) }), Vec::new()));
                                            }
                                            for (id, update) in &updates.joined {
                                                let events: Vec<serde_json::Value> = update.timeline.events.iter().filter_map(|e| serde_json::from_str(e.raw().json().get()).ok()).collect();
                                                let live = crate::shared_media::live_of(update.timeline.limited, &events);
                                                if live.stale || !live.redacted.is_empty() {
                                                    let scope = RoomScope { account_id: account, room_id: RoomId::new(id.as_str()) };
                                                    invalidations.push((Some(scope), if live.stale { Vec::new() } else { live.redacted }));
                                                }
                                            }
                                        } else {
                                            invalidations.push((None, Vec::new()));
                                        }
                                        for (scope, events) in invalidations {
                                            let sent = until_stopped(&operation_stop, operation_results.send(OperationResult::TranscriptInvalidated { scope, events })).await;
                                            clean &= matches!(sent, Some(Ok(())) | None);
                                        }
                                    }
                                    for (id, live) in crate::shared_media::live_updates(&operation_client, updates.as_ref(), &shared_watched).await {
                                        if let Some((_, _, m)) = shared.as_mut().filter(|(s, ..)| s.room_id.as_str() == id.as_str()) {
                                            m.apply_live(&live);
                                        }
                                        let scope = RoomScope { account_id: account, room_id: RoomId::new(id.as_str()) };
                                        let sent = until_stopped(&operation_stop, operation_results.send(OperationResult::SharedMediaLive { scope, live })).await;
                                        clean &= matches!(sent, Some(Ok(())) | None);
                                    }
                                    continue;
                                }
                                Some(shares) = async {
                                    match &mut live_seen {
                                        Some((_, s)) => s.next(now_ms()).await,
                                        None => std::future::pending().await,
                                    }
                                } => {
                                    if let Some((scope, _)) = &live_seen {
                                        let result = crate::live_location::shares_result(&operation_client, scope.clone(), shares).await;
                                        let sent = until_stopped(&operation_stop, operation_results.send(result)).await;
                                        clean &= matches!(sent, Some(Ok(())) | None);
                                    }
                                    continue;
                                }
                                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) = async { match cache_updates.as_mut() { Some(r) => r.recv().await, None => std::future::pending().await } } => {
                                    let now = tokio::time::Instant::now();
                                    let since = *refresh_since.get_or_insert(now);
                                    refresh_at = Some((now + crate::message_search::REFRESH).min(since + crate::message_search::REFRESH_MAX));
                                    continue;
                                }
                                () = async {
                                    match refresh_at {
                                        Some(at) => tokio::time::sleep_until(at).await,
                                        None => std::future::pending().await,
                                    }
                                } => {
                                    (refresh_at, refresh_since) = (None, None);
                                    if everywhere.refresh() {
                                        refresh_at = Some(tokio::time::Instant::now() + crate::message_search::REFRESH);
                                    }
                                    continue;
                                }
                                Ok(()) = everywhere_rx.changed() => {
                                    let state = everywhere_rx.borrow_and_update().clone();
                                    let sent = until_stopped(&operation_stop, operation_results.send(OperationResult::AllMessageSearch { state })).await;
                                    clean &= matches!(sent, Some(Ok(())) | None);
                                    continue;
                                }
                                Ok(()) = rooms_rx.changed() => {
                                    let state = rooms_rx.borrow_and_update().clone();
                                    let sent = until_stopped(&operation_stop, operation_results.send(OperationResult::RoomSearch { state })).await;
                                    clean &= matches!(sent, Some(Ok(())) | None);
                                    continue;
                                }
                                Some(requests) = async {
                                    match &mut knocks {
                                        Some((_, watch)) => watch.rx.recv().await,
                                        None => std::future::pending().await,
                                    }
                                } => {
                                    if let Some((scope, _)) = &knocks {
                                        let sent = until_stopped(&operation_stop, operation_results.send(OperationResult::KnockRequests { scope: scope.clone(), requests })).await;
                                        clean &= matches!(sent, Some(Ok(())) | None);
                                    }
                                    continue;
                                }
                                Some(progress) = join_progress.recv() => {
                                    let _ = until_stopped(&operation_stop, operation_results.send(progress)).await;
                                    continue;
                                }
                                Some(Ok(done)) = joins.join_next() => {
                                    if let OperationResult::Join { target, .. } = &done {
                                        joining.remove(target);
                                    }
                                    // Started only now, so the local answer can never arrive after the full one.
                                    if let OperationResult::Members { scope, partial: Some(_), .. } = &done {
                                        joins.spawn(full_members(operation_client.clone(), account, scope.clone()));
                                    }
                                    let _ = until_stopped(&operation_stop, operation_results.send(done)).await;
                                    continue;
                                }
                                Some(done) = async {
                                    match &mut receipt {
                                        Some((_, future)) => Some(future.as_mut().await),
                                        None => std::future::pending().await,
                                    }
                                } => {
                                    // The slot is freed before the result goes out: a revoked receipt is not retried.
                                    receipt = None;
                                    let _ = until_stopped(&operation_stop, operation_results.send(done)).await;
                                    continue;
                                }
                            };
                            // A revoked slot is dropped at the next command: no retry, no orphan.
                            if receipt.as_ref().is_some_and(|(tag, _)| tag.is_cancelled()) {
                                receipt = None;
                            }
                            let result = match command {
                                OperationCommand::SearchMessages { scope, term } => {
                                    if messages.as_ref().is_none_or(|(s, _)| *s != scope) {
                                        // A scope of another account or an unparsable room closes the search.
                                        messages = (scope.account_id == account)
                                            .then(|| matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok())
                                            .flatten()
                                            .map(|id| (scope.clone(), crate::message_search::MessageSearch::for_room(operation_client.clone(), id)));
                                        messages_rx = messages.as_ref().map(|(_, m)| m.subscribe());
                                    }
                                    if let Some((_, m)) = &mut messages {
                                        m.set_query(&term);
                                    }
                                    continue;
                                }
                                OperationCommand::SharedMedia { scope, tab, resume } => {
                                    // A scope of another account or an unparsable room closes it, as does no tab.
                                    shared = tab
                                        .filter(|_| scope.account_id == account)
                                        .zip(matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok())
                                        .map(|(tab, id)| {
                                            shared_watched.insert(id.clone());
                                            let m = match resume {
                                                Some(held) => crate::shared_media::SharedMedia::resume(operation_client.clone(), id, tab, held),
                                                None => crate::shared_media::SharedMedia::open(operation_client.clone(), id, tab),
                                            };
                                            (scope.clone(), tab, m)
                                        });
                                    shared_rx = shared.as_ref().map(|(_, _, m)| m.subscribe());
                                    continue;
                                }
                                OperationCommand::WatchKnocks { scope } => {
                                    // The old watch is dropped first: both SDK tasks stop before the next one starts.
                                    knocks = None;
                                    if let Some(scope) = scope
                                        && scope.account_id == account
                                        && let Some(room) = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok().and_then(|id| operation_client.get_room(&id))
                                        && let Some(watch) = crate::knock_requests::open(&room).await
                                    {
                                        knocks = Some((scope, watch));
                                    }
                                    continue;
                                }
                                OperationCommand::MarkKnocksSeen { scope, user_ids } => {
                                    if scope.account_id == account
                                        && let Some(room) = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok().and_then(|id| operation_client.get_room(&id))
                                    {
                                        crate::knock_requests::mark_seen(&room, &user_ids).await;
                                    }
                                    continue;
                                }
                                command @ (OperationCommand::DateRange { .. }
                                | OperationCommand::DayThumbs { .. }
                                | OperationCommand::OpenDate { .. }
                                | OperationCommand::OpenEvent { .. }
                                | OperationCommand::DatePage { .. }) => {
                                    joins.spawn(crate::date_jump::run(operation_client.clone(), operation_timelines.clone(), date_view.clone(), account, command));
                                    continue;
                                }
                                OperationCommand::MoreSharedMedia => {
                                    if let Some((_, _, m)) = &mut shared {
                                        m.more();
                                    }
                                    continue;
                                }
                                OperationCommand::NewerSharedMedia => {
                                    if let Some((_, _, m)) = &mut shared {
                                        m.newer();
                                    }
                                    continue;
                                }
                                OperationCommand::JumpSharedMedia { scope, tab, before_ms } => {
                                    shared = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok().filter(|_| scope.account_id == account).map(|id| {
                                        shared_watched.insert(id.clone());
                                        (scope, tab, crate::shared_media::SharedMedia::jump(operation_client.clone(), id, tab, before_ms))
                                    });
                                    shared_rx = shared.as_ref().map(|(_, _, m)| m.subscribe());
                                    continue;
                                }
                                OperationCommand::SearchAllMessages { term } => {
                                    everywhere.set_query(&term);
                                    continue;
                                }
                                OperationCommand::MoreAllMessages => {
                                    everywhere.more();
                                    continue;
                                }
                                OperationCommand::MoreMessages => {
                                    if let Some((_, m)) = &mut messages {
                                        m.more();
                                    }
                                    continue;
                                }
                                OperationCommand::SearchUsers { term, all } => {
                                    if let Some(search) = &mut search {
                                        search.set_filter(if all {
                                            crate::user_search::Filter::All
                                        } else {
                                            crate::user_search::Filter::SameInstance
                                        });
                                        search.set_term(&term);
                                    }
                                    continue;
                                }
                                OperationCommand::Inspect { tag, target } => {
                                    if tag.is_cancelled()
                                        || operation_stop.load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        continue;
                                    }
                                    // Aside: the menu block waits for it, so a slow command ahead (read marker on a big room) must not hold it.
                                    let (client, timelines, stop) = (operation_client.clone(), operation_timelines.clone(), operation_stop.clone());
                                    joins.spawn(async move {
                                        // Cancelled or stopped: the answer is dropped by the view tag check / the closed route.
                                        let details = until_stopped(&stop, crate::operations::details(&client, &timelines, account, tag.scope(), &target)).await.unwrap_or(Err(crate::operations::OperationError::Unavailable));
                                        OperationResult::Inspected { tag, target, details }
                                    });
                                    continue;
                                }
                                // Members, profile and rights run aside: a slow `/members` must not hold the loop, nor the answers of the others.
                                OperationCommand::Members { scope } => {
                                    let client = operation_client.clone();
                                    joins.spawn(async move {
                                        // What the store holds goes out at once; `/members` follows (see `join_next`).
                                        match crate::operations::local_members(&client, account, &scope).await {
                                            Some((local, total)) => OperationResult::Members { scope, members: Ok(local), upload_limit: None, partial: Some(total) },
                                            None => full_members(client, account, scope).await,
                                        }
                                    });
                                    continue;
                                }
                                OperationCommand::Profile { user_id } => {
                                    // Three answers, each on screen as soon as it is there.
                                    let (client, id) = (operation_client.clone(), user_id.clone());
                                    joins.spawn(async move {
                                        let read = crate::operations::user_ignored(&client, &id).await;
                                        OperationResult::Ignored { user_id: id, ignore: read == Ok(true), result: read.map(drop) }
                                    });
                                    let (client, id) = (operation_client.clone(), user_id.clone());
                                    joins.spawn(async move {
                                        let verified = crate::operations::user_verified(&client, &id).await;
                                        OperationResult::Identity { user_id: id, verified }
                                    });
                                    let client = operation_client.clone();
                                    joins.spawn(async move {
                                        let result = crate::operations::user_profile(&client, &user_id).await;
                                        OperationResult::Profile { user_id, result }
                                    });
                                    continue;
                                }
                                OperationCommand::Ignore { user_id, ignore } => {
                                    let result = crate::operations::set_ignored(&operation_client, &user_id, ignore).await;
                                    OperationResult::Ignored { user_id, ignore, result }
                                }
                                OperationCommand::IgnoredUsers => {
                                    let result = crate::operations::ignored_users(&operation_client).await;
                                    // shortcut: one profile request per user at once; bound them if lists grow to hundreds.
                                    for user_id in result.iter().flatten().cloned() {
                                        let client = operation_client.clone();
                                        joins.spawn(async move {
                                            let result = crate::operations::user_profile(&client, &user_id).await;
                                            OperationResult::Profile { user_id, result }
                                        });
                                    }
                                    OperationResult::IgnoredUsers { result }
                                }
                                OperationCommand::Report { scope, event, reason, ignore_sender } => {
                                    let result = crate::operations::report_message(&operation_client, account, &scope, &event, &reason, ignore_sender.as_deref()).await;
                                    OperationResult::Reported { result }
                                }
                                OperationCommand::ReportRoom { scope, reason } => {
                                    let result = crate::operations::report_room(&operation_client, account, &scope, &reason).await;
                                    OperationResult::Reported { result }
                                }
                                OperationCommand::RecommendedRoomVersion => {
                                    let result = crate::operations::recommended_room_version(&operation_client).await;
                                    OperationResult::RoomVersionAdvice { result }
                                }
                                OperationCommand::UpgradeRoom { scope } => {
                                    let result = crate::operations::upgrade_room(&operation_client, account, &scope).await;
                                    OperationResult::RoomUpgraded { result }
                                }
                                OperationCommand::ThreadCounts { scope, roots } => {
                                    let room = (scope.account_id == account)
                                        .then(|| matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok())
                                        .flatten()
                                        .and_then(|id| operation_client.get_room(&id))
                                        .filter(|r| r.state() == RoomState::Joined);
                                    let Some(room) = room else { continue };
                                    for root in roots {
                                        let (timelines, room, scope) = (operation_timelines.clone(), room.clone(), scope.clone());
                                        joins.spawn(async move {
                                            let count = crate::threads::count(&timelines, &room, &root).await;
                                            OperationResult::ThreadCount { scope, root, count }
                                        });
                                    }
                                    continue;
                                }
                                OperationCommand::PollVotes { scope, event_id } => {
                                    let votes = crate::poll_votes::poll_votes_in(&operation_client, &operation_timelines, account, &scope, &event_id).await;
                                    OperationResult::PollVotes { scope, event_id, votes }
                                }
                                OperationCommand::EventExists { scope, event_id } => {
                                    let found = crate::operations::event_exists(&operation_client, account, &scope, &event_id).await;
                                    let exists = found.is_some();
                                    let (thread_root, instead) = found.unwrap_or_default();
                                    OperationResult::EventChecked { scope, event_id, exists, thread_root, instead }
                                }
                                OperationCommand::MemberRights { scope, user_id } => {
                                    let (client, timelines) = (operation_client.clone(), operation_timelines.clone());
                                    joins.spawn(async move {
                                        let result = crate::operations::load_member_rights(&client, &timelines, account, &scope, &user_id).await;
                                        OperationResult::MemberRights { scope, user_id, result }
                                    });
                                    continue;
                                }
                                OperationCommand::Moderate { scope, user_id, action } => {
                                    let result = crate::operations::moderate(
                                        &operation_client,
                                        account,
                                        &scope,
                                        &user_id,
                                        &action,
                                    )
                                    .await;
                                    OperationResult::Moderated { scope, user_id, action, result }
                                }
                                OperationCommand::BannedMembers { scope } => {
                                    let result = crate::operations::banned_members(&operation_client, account, &scope).await;
                                    OperationResult::BannedMembers { scope, result }
                                }
                                OperationCommand::MemberPermissions { scope } => {
                                    let result = crate::operations::member_permissions(&operation_client, account, &scope).await;
                                    OperationResult::MemberPermissions { scope, result }
                                }
                                OperationCommand::MarkRoom {
                                    scope,
                                    read,
                                    public,
                                    main_only,
                                } => {
                                    // Aside and in order: on a big room or a slow server the marker takes many seconds, and awaited
                                    // here it left every command behind it (the popup's Inspect) unread.
                                    let (client, timelines) = (operation_client.clone(), operation_timelines.clone());
                                    joins.spawn(read_marks.push(async move {
                                        let result = crate::operations::mark_room(&client, &timelines, account, &scope, read, public, main_only).await;
                                        OperationResult::RoomMarked { scope, read, by_user: !main_only, result }
                                    }));
                                    continue;
                                }
                                OperationCommand::ReadMarkers { scope } => {
                                    let markers = crate::read_progress::markers(&operation_client, &operation_timelines, account, &scope).await;
                                    OperationResult::ReadMarkers { scope, markers }
                                }
                                OperationCommand::Typing { scope, typing } => {
                                    // Aside and in order: a slow server holds the notice, not the commands behind it (a reply sent right after).
                                    let client = operation_client.clone();
                                    joins.spawn(typing_notices.push(async move {
                                        let result = crate::typing::notice(&client, account, &scope, typing).await;
                                        OperationResult::Typed { scope, result }
                                    }));
                                    continue;
                                }
                                OperationCommand::ReadPresence { user } => {
                                    let read = crate::presence::read(&operation_client, &user).await;
                                    let ok = read.is_some();
                                    let (presence, status) = read.unwrap_or_default();
                                    OperationResult::PresenceRead { user, presence, status, ok }
                                }
                                OperationCommand::PublishPresence { state } => {
                                    // Queued as the app leaves: on a dead network it must not hold the store open
                                    // (the shutdown publishes «offline» again, bounded).
                                    until_stopped(&operation_stop, presence.publish(&operation_client, state)).await;
                                    OperationResult::PresencePublished
                                }
                                OperationCommand::SetStatus { status } => {
                                    let (status, ok) = presence.set_status(&operation_client, &status).await;
                                    OperationResult::StatusSet { status, ok }
                                }
                                OperationCommand::PresenceSupport => {
                                    OperationResult::PresenceSupport { supported: crate::presence::supported(&operation_client).await }
                                }
                                OperationCommand::MarkReadTo { scope, target, public } => {
                                    // Same receipts as `MarkRoom`, same queue.
                                    let (client, timelines) = (operation_client.clone(), operation_timelines.clone());
                                    joins.spawn(read_marks.push(async move {
                                        let result = crate::read_progress::advance(&client, &timelines, account, &scope, &target, public).await;
                                        OperationResult::ReadAdvanced { scope, result }
                                    }));
                                    continue;
                                }
                                OperationCommand::StartDm { user_id } => {
                                    let result = crate::operations::start_dm(
                                        &operation_client,
                                        account,
                                        &user_id,
                                    )
                                    .await;
                                    OperationResult::RoomStarted { result }
                                }
                                OperationCommand::EditRoom { scope, name, topic, avatar } => {
                                    let result = crate::operations::edit_room(
                                        &operation_client,
                                        account,
                                        &scope,
                                        name.as_deref(),
                                        topic.as_deref(),
                                        avatar.as_deref(),
                                    )
                                    .await;
                                    OperationResult::RoomEdited { result }
                                }
                                OperationCommand::Aliases { scope, action } => {
                                    let (result, aliases) =
                                        crate::alias_ops::alias_action(&operation_client, account, &scope, &action).await;
                                    OperationResult::Aliases { scope, action, result, aliases }
                                }
                                OperationCommand::Access { scope, set } => {
                                    let result = crate::access::access(&operation_client, account, &scope, set.as_deref()).await;
                                    OperationResult::Access { scope, result }
                                }
                                OperationCommand::Visibility { scope, set } => {
                                    let result = crate::access::visibility(&operation_client, account, &scope, set).await;
                                    OperationResult::Visibility { scope, result }
                                }
                                OperationCommand::CreateRoom { name, topic, public } => {
                                    let result = crate::operations::create_room(
                                        &operation_client,
                                        account,
                                        &name,
                                        topic.as_deref(),
                                        public,
                                    )
                                    .await;
                                    OperationResult::RoomStarted { result }
                                }
                                OperationCommand::SpaceChoices { scope } => {
                                    let result = crate::operations::space_choices(&operation_client, account, &scope).await;
                                    OperationResult::SpaceChoices { scope, result }
                                }
                                OperationCommand::SpaceChildren { scope } => {
                                    let result = crate::operations::space_children(&operation_client, account, &scope).await;
                                    OperationResult::SpaceChildren { scope, result }
                                }
                                OperationCommand::AddToSpace { scope, space } => {
                                    let result = crate::operations::add_to_space(&operation_client, account, &scope, &space).await;
                                    OperationResult::SpaceChanged { scope, space, added: true, result }
                                }
                                OperationCommand::RemoveFromSpace { scope, space } => {
                                    let result = crate::operations::remove_from_space(&operation_client, account, &scope, &space).await;
                                    OperationResult::SpaceChanged { scope, space, added: false, result }
                                }
                                OperationCommand::PlaceInSpace { scope, from, to, before } => {
                                    let result = crate::operations::place_in_space(&operation_client, account, &scope, from.as_ref(), to.as_ref(), before.as_ref()).await;
                                    OperationResult::SpacePlaced { scope, result }
                                }
                                OperationCommand::CreateSpace { name, topic, public, avatar } => {
                                    let result = crate::operations::create_space(
                                        &operation_client,
                                        account,
                                        &name,
                                        topic.as_deref(),
                                        public,
                                        avatar.as_ref(),
                                    )
                                    .await;
                                    OperationResult::SpaceCreated { result }
                                }
                                OperationCommand::JoinRoom { target, via, from_directory } => {
                                    // Not awaited here: a slow join must not stall search and the other commands.
                                    // A second request for a target already in flight is a no-op.
                                    if !joining.insert(target.clone()) {
                                        continue;
                                    }
                                    let client = operation_client.clone();
                                    let progress = join_progress_tx.clone();
                                    joins.spawn(async move {
                                        let slow = target.clone();
                                        let phase = crate::join::join_tracked(&client, account, &target, &via, from_directory, |phase| {
                                            let _ = progress.send(OperationResult::Join { target: slow.clone(), phase });
                                        })
                                        .await;
                                        OperationResult::Join { target, phase }
                                    });
                                    continue;
                                }
                                OperationCommand::Knock { target, via, reason } => {
                                    let result = crate::knock::knock(&operation_client, account, &target, &via, reason.as_deref()).await;
                                    if let Ok(scope) = &result
                                        && let (Ok(id), Some(me)) = (matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()), operation_client.user_id())
                                        && let Some(room) = operation_client.get_room(&id)
                                    {
                                        // Detached: it ends with the request, or with the runtime.
                                        let (me, progress) = (me.to_owned(), join_progress_tx.clone());
                                        tokio::spawn(async move {
                                            if let Some(note) = crate::knock::watch(room, me, account).await {
                                                let _ = progress.send(note);
                                            }
                                        });
                                    }
                                    OperationResult::Knocked { target, result }
                                }
                                OperationCommand::PreviewRoom { target, via } => {
                                    let result = crate::knock::takes_knock(&operation_client, &target, &via).await;
                                    OperationResult::RoomPreview { target, result }
                                }
                                OperationCommand::SearchRooms { term, server, kind } => {
                                    // Spaces and rooms list their first page for an empty term.
                                    let min = if kind.is_some() && term.trim().is_empty() { 0 } else { crate::search::MIN_CHARS };
                                    rooms.set_query_from(&term, (server, kind), min);
                                    continue;
                                }
                                OperationCommand::MoreRooms => {
                                    rooms.more();
                                    continue;
                                }
                                OperationCommand::ProbeServer { server } => {
                                    let result = tokio::time::timeout(
                                        crate::search::TIMEOUT,
                                        async {
                                            let result = crate::operations::public_rooms(&operation_client, "", Some(&server), None, 1, None).await.map(|_| ());
                                            if result == Err(crate::search::SearchError::Unreachable) {
                                                let discovery = crate::discovery::Discovery::with_http(operation_client.http_client().raw().clone());
                                                return match discovery.probe_federation(&server).await {
                                                    Ok(()) => Err(crate::search::SearchError::OurServerBlocked),
                                                    Err(e @ (crate::search::SearchError::NotMatrix | crate::search::SearchError::Tls)) => Err(e),
                                                    Err(_) => result,
                                                };
                                            }
                                            result
                                        },
                                    )
                                    .await
                                    .unwrap_or(Err(crate::search::SearchError::Timeout))
                                    .map(|_| ());
                                    OperationResult::ServerProbed { server, result }
                                }
                                OperationCommand::LeaveRoom { scope } => {
                                    let result = crate::operations::leave_room(
                                        &operation_client,
                                        account,
                                        &scope,
                                    )
                                    .await;
                                    OperationResult::RoomLeft { scope, result }
                                }
                                OperationCommand::LeaveSpace { scope, forget } => {
                                    let (is_last_owner, result) =
                                        crate::operations::leave_space(&operation_client, account, &scope, forget).await;
                                    OperationResult::SpaceLeft { scope, is_last_owner, result }
                                }
                                OperationCommand::Forward { scope, target, rooms } => {
                                    // Not awaited here: a re-upload downloads and uploads a whole file; search and the other commands go on.
                                    let (client, timelines) = (operation_client.clone(), operation_timelines.clone());
                                    joins.spawn(async move {
                                        let results = crate::forward::forward_event(&client, &timelines, account, &scope, &target, &rooms).await;
                                        OperationResult::Forwarded { scope, target, results }
                                    });
                                    continue;
                                }
                                OperationCommand::EventJson { scope, target, request } => {
                                    // Not awaited here: the encrypted original is a GET, up to 10 s offline.
                                    let (client, timelines) = (operation_client.clone(), operation_timelines.clone());
                                    joins.spawn(async move {
                                        let json = crate::forward::event_json(&client, &timelines, account, &scope, &target).await;
                                        OperationResult::EventJson { target, request, json }
                                    });
                                    continue;
                                }
                                OperationCommand::RoomStateJson { scope, request } => {
                                    let json = crate::room_state::room_state_json(&operation_client, account, &scope).await;
                                    OperationResult::EventJson { target: matrix_domain::EventId::new(""), request, json }
                                }
                                OperationCommand::RoomCache { scope } => {
                                    let cache = crate::room_cache::room_cache(&operation_client, account, &scope).await;
                                    OperationResult::RoomCache { scope, cache }
                                }
                                OperationCommand::SendLink { link, rooms } => {
                                    let client = operation_client.clone();
                                    joins.spawn(async move {
                                        let results = crate::forward::send_text(&client, &link, &rooms).await;
                                        OperationResult::LinkSent { link, results }
                                    });
                                    continue;
                                }
                                OperationCommand::DeleteSpace { scope } => {
                                    let result = crate::operations::delete_space(&operation_client, account, &scope).await;
                                    OperationResult::SpaceDeleted { scope, result }
                                }
                                OperationCommand::AnswerInvite { scope, accept } => {
                                    let result = crate::operations::answer_invite(
                                        &operation_client,
                                        account,
                                        &scope,
                                        accept,
                                    )
                                    .await;
                                    OperationResult::InviteAnswered { scope, accept, result }
                                }
                                OperationCommand::Thread { tag, root, want } => {
                                    if tag.is_cancelled()
                                        || operation_stop.load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        continue;
                                    }
                                    let result = crate::threads::open_scoped(
                                        &operation_client,
                                        &operation_timelines,
                                        account,
                                        tag.scope(),
                                        &root,
                                        want,
                                    )
                                    .await;
                                    OperationResult::Thread { tag, root, result }
                                }
                                OperationCommand::ThreadRead { tag, root, target, public } => {
                                    if tag.is_cancelled()
                                        || operation_stop.load(std::sync::atomic::Ordering::Acquire)
                                    {
                                        continue;
                                    }
                                    // A duplicate intent coalesces; a new one drops the old future first.
                                    if receipt.as_ref().is_some_and(|(active, _)| active.is_same(&tag)) {
                                        continue;
                                    }
                                    let client = operation_client.clone();
                                    let timelines = operation_timelines.clone();
                                    let guard = tag.clone();
                                    receipt = Some((
                                        tag,
                                        Box::pin(async move {
                                            let result = crate::threads::mark_read_target(
                                                &client, &timelines, account, &guard, &root, &target, public,
                                            )
                                            .await;
                                            OperationResult::ThreadRead { tag: guard, root, target, result }
                                        }),
                                    ));
                                    continue;
                                }
                                OperationCommand::StickerPacks { scope } => {
                                    let result = crate::stickers::packs(&operation_client, account, &scope).await;
                                    OperationResult::StickerPacks { scope, result }
                                }
                                OperationCommand::RoomPacks { scope } => {
                                    let result = crate::stickers::room_packs(&operation_client, account, &scope).await;
                                    OperationResult::RoomPacks { scope, result }
                                }
                                OperationCommand::LiveObserve { scope } => {
                                    live_seen = None;
                                    let Some(scope) = scope.filter(|s| s.account_id == account) else { continue };
                                    let Some(room) = crate::live_location::room_of(&operation_client, &scope) else { continue };
                                    let shares = crate::live_location::Shares::new(&room).await;
                                    let first = shares.snapshot(now_ms());
                                    live_seen = Some((scope.clone(), shares));
                                    crate::live_location::shares_result(&operation_client, scope, first).await
                                }
                                OperationCommand::LiveStart { scope, duration, position } => {
                                    let result = crate::live_location::start_in(&operation_client, account, &scope, duration, position, &mut live_own).await;
                                    OperationResult::LiveStarted { scope, result }
                                }
                                OperationCommand::LiveStop { scope } => {
                                    let result = match live_own.get(scope.room_id.as_str()) {
                                        // On failure the share stays (no longer sending) so the next «Stop» retries the room's end.
                                        Some(share) => share.stop().await,
                                        // Not ours in this run (started before a restart): the share is still live on the server.
                                        None => crate::live_location::stop_unowned(&operation_client, &scope).await,
                                    };
                                    if result.is_ok() {
                                        live_own.remove(scope.room_id.as_str());
                                    }
                                    OperationResult::LiveStopped { scope, result }
                                }
                                OperationCommand::LiveApp { active } => {
                                    for share in live_own.values() {
                                        share.set_app(active, false);
                                    }
                                    continue;
                                }
                                OperationCommand::SendLocation { scope, fix, moved } => {
                                    let result = crate::location::send(&operation_client, &operation_timelines, account, &scope, &fix, moved).await;
                                    OperationResult::LocationSent { scope, result }
                                }
                                OperationCommand::RememberPlace { fix, zoom } => {
                                    crate::location::remember(&operation_client, &fix, zoom).await;
                                    continue;
                                }
                                OperationCommand::PackPreview { room } => {
                                    let result = crate::stickers::preview(&operation_client, &room).await;
                                    OperationResult::PackPreview { room, result }
                                }
                                OperationCommand::WatchPinned { scope } => {
                                    // The SDK subscription (required state with `m.room.pinned_events`) follows the open room only.
                                    if scope.is_none() {
                                        crate::pinned::unsubscribe(&room_list).await;
                                    }
                                    _pinned = scope.map(|scope| crate::pinned::follow(operation_client.clone(), account, scope, join_progress_tx.clone(), room_list.clone()));
                                    continue;
                                }
                                OperationCommand::WatchThreads { scope } => {
                                    _threads = scope.map(|scope| crate::thread_watch::follow(operation_client.clone(), account, scope, join_progress_tx.clone()));
                                    continue;
                                }
                                OperationCommand::SetPinned { scope, event, on } => {
                                    let client = operation_client.clone();
                                    joins.spawn(async move {
                                        let result = crate::pinned::set(&client, account, &scope, event.as_str(), on).await;
                                        OperationResult::PinSet { scope, on, result }
                                    });
                                    continue;
                                }
                                OperationCommand::StickerEdit { edit } => {
                                    // Not awaited here: «add to my stickers» downloads, re-encodes and uploads (seconds), the other commands must not wait; the edits wait for each other.
                                    let client = operation_client.clone();
                                    joins.spawn(sticker_edits.push(async move { OperationResult::StickerEdited { result: crate::stickers::edit(&client, edit).await } }));
                                    continue;
                                }
                                OperationCommand::ThreadSend { scope, root, reply_to, body, attachment } => {
                                    // Queued here, in order (the echo is in the thread's Timeline at once); the server's answer is
                                    // awaited aside, so a slow server does not hold the page read behind it.
                                    let queued = crate::threads::send_scoped(&operation_client, &operation_timelines, account, &scope, &root, reply_to.as_ref(), &body, attachment.as_ref()).await;
                                    joins.spawn(async move {
                                        let result = match queued { Ok(sent) => sent.await, Err(e) => Err(e) };
                                        OperationResult::ThreadSent { scope, root, result }
                                    });
                                    continue;
                                }
                                OperationCommand::ThreadFollow { scope, root, set } => {
                                    let following = crate::threads::follow(&operation_client, account, &scope, &root, set).await;
                                    OperationResult::ThreadFollow { scope, root, following }
                                }
                                OperationCommand::SetNotificationMode { scope, mode } => {
                                    let result = crate::notify::set_notification_mode(&operation_client, account, &scope, mode).await;
                                    OperationResult::NotificationModeSet { scope, result }
                                }
                                OperationCommand::EditTags(edit) => OperationResult::TagsEdited {
                                    result: crate::room_tags::edit(&operation_client, &edit).await,
                                },
                                OperationCommand::Apply(request) => {
                                    let result = crate::operations::perform(
                                        &operation_client,
                                        &operation_timelines,
                                        account,
                                        &operation_state,
                                        &request,
                                    )
                                    .await;
                                    OperationResult::Applied { request, result }
                                }
                            };
                            let failed =
                                matches!(&result, OperationResult::Applied { result: Err(_), .. });
                            if !matches!(
                                until_stopped(&operation_stop, operation_results.send(result))
                                    .await,
                                Some(Ok(()))
                            ) && failed
                            {
                                clean = false;
                            }
                        }
                        clean
                    });
                    let queue_client = client.clone();
                    let outbox = crate::outbox::Outbox::new(
                        client.clone(),
                        account,
                        tokio::runtime::Handle::current(),
                    );
                    if let Ok(mut slot) = worker_control.lock() {
                        *slot = Some(std::sync::Arc::new(outbox.clone()));
                    }
                    let send_timelines = timelines.clone();
                    let send_stop = cancelled.clone();
                    let mut sending_task = tokio::spawn(async move {
                        crate::outbox::run(
                            &outbox,
                            &send_timelines,
                            &mut sends,
                            &mut send_results,
                            &send_stop,
                        )
                        .await
                    });
                    // Set once the user opens a room: the background warm-up then yields.
                    let opened = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                    let warm_client = client.clone();
                    let warm_opened = opened.clone();
                    let warm_stop = cancelled.clone();
                    // Runtime owns this read-only task; shutdown drops/cancels it.
                    let history_task = tokio::spawn(async move {
                        while let Some(request) = requests.recv().await {
                            if request.tag.is_cancelled() {
                                continue;
                            }
                            if request.open {
                                opened.store(true, std::sync::atomic::Ordering::Release);
                            }
                            if !serve_history(
                                &client,
                                &timelines,
                                account,
                                request,
                                &mut history_sender,
                            )
                            .await
                            {
                                break;
                            }
                        }
                    });
                    let work = async {
                        if let Ok(saved) = sync.saved_batch().await {
                            for change in saved {
                                if sender.send(RoomListEvent::Diff(change)).await.is_err() {
                                    return;
                                }
                            }
                        }
                        // Runtime drop ends the warm-up with the account; one pass after the first sync.
                        let index_dir = sync.session.store.as_ref().map(|s| s.search_dir());
                        let start_warm = || {
                            let (client, opened, stop) =
                                (warm_client.clone(), warm_opened.clone(), warm_stop.clone());
                            let index_dir = index_dir.clone();
                            tokio::spawn(async move {
                                crate::warm::warm(&client, &stop, &opened).await;
                                crate::own_sent::backfill(&client, &stop).await;
                                // Then the message index: what the cache holds, and older history, a little at a time.
                                crate::search_index::backfill(&client, index_dir.as_deref().filter(|_| !cfg!(windows)), &stop).await;
                            });
                        };
                        crate::sliding::run(&mut sync, &mut sender, start_warm).await;
                    };
                    let _ = until_stopped(&cancelled, work).await;
                    cancelled.store(true, std::sync::atomic::Ordering::Release);
                    // Close, sign-out, tray «Quit», iOS release: explicit offline, best effort, before the session can be revoked.
                    let _ = tokio::time::timeout(Duration::from_secs(1), presence_close.publish(&queue_client, matrix_sdk::ruma::presence::PresenceState::Offline)).await;
                    cache_task.abort();
                    let _ = cache_task.await;
                    verification_task.abort();
                    let _ = verification_task.await;
                    history_task.abort();
                    let _ = history_task.await;
                    // Keep session/account lock alive while accepted writes finish.
                    let mut send_joined = false;
                    let mut operations_joined = false;
                    let mut media_joined = false;
                    let drained = tokio::time::timeout(Duration::from_secs(6), async {
                        let sends = (&mut sending_task).await;
                        send_joined = true;
                        let operations = (&mut operations_task).await;
                        operations_joined = true;
                        let media = (&mut media_task).await;
                        media_joined = true;
                        match (sends, operations, media) {
                            (Ok(true), Ok(true), Ok(true)) => Ok(()),
                            (Ok(_), Ok(_), Ok(_)) => Err(ShutdownError::WriteUnconfirmed),
                            _ => Err(ShutdownError::WorkerPanicked),
                        }
                    })
                    .await
                    .unwrap_or(Err(ShutdownError::DrainDeadline));
                    if !send_joined {
                        sending_task.abort();
                        let _ = sending_task.await;
                    }
                    if !operations_joined {
                        operations_task.abort();
                        let _ = operations_task.await;
                    }
                    if !media_joined {
                        media_task.abort();
                        let _ = media_task.await;
                    }
                    // The queue of an account that leaves must not keep sending in the background;
                    // what is still queued stays in the store and restarts with the account.
                    queue_client.send_queue().set_enabled(false).await;
                    push_task.abort();
                    jobs_task.abort();
                    let _ = jobs_task.await;
                    if worker_logout.load(std::sync::atomic::Ordering::Acquire) {
                        crate::push::remove(&queue_client).await;
                        let out =
                            tokio::time::timeout(Duration::from_secs(15), sync.session.logout())
                                .await;
                        worker_revoked.store(matches!(out, Ok(Ok(()))), std::sync::atomic::Ordering::Release);
                    }
                    // The outbox holds a client too: drop it here, inside the runtime (see below).
                    if let Ok(mut slot) = worker_control.lock() {
                        drop(slot.take());
                    }
                    drop(sync);
                    // deadpool-sqlite closes its pooled connections via spawn_blocking:
                    // the avatar fetcher holds the last client clone, and dropping it
                    // after the runtime panics with "no reactor running" and aborts.
                    if let Ok(mut slot) = worker_avatars.lock() {
                        drop(slot.take());
                    }
                    drained
                })
            })?;
        Ok((
            Self {
                jobs,
                media_route: Some((media_commands, media_events)),
                verification_route: Some((verification_commands, verification_events)),
                operation_route: Some((operation_commands, operation_events)),
                send_route: Some((send_commands, send_events)),
                send_control,
                avatars,
                stop,
                logout,
                done,
                revoked,
                thread: Some(thread),
                history_route: Some((history_commands, history_events)),
            },
            receiver,
        ))
    }

    /// Filled once the session is up, empty again when the worker ends.
    /// Run `job` with the client once signed in (at once if it already is).
    pub fn run_with_client(&self, job: ClientJob) {
        let _ = self.jobs.send(job);
    }

    pub fn avatar_slot(&self) -> crate::avatar::AvatarSlot {
        self.avatars.clone()
    }

    pub fn control(&self) -> WorkerControl {
        WorkerControl::new(self.stop.clone(), self.logout.clone(), self.done.clone(), self.revoked.clone())
    }

    /// Single-owner, bounded two-command media route.
    pub fn take_media_route(
        &mut self,
    ) -> Option<(
        crate::Sender<crate::media::MediaCommand>,
        crate::Receiver<crate::media::MediaEvent>,
    )> {
        self.media_route.take()
    }

    pub fn take_verification_route(
        &mut self,
    ) -> Option<(
        crate::Sender<crate::verification::VerificationCommand>,
        crate::Receiver<crate::verification::VerificationEvent>,
    )> {
        self.verification_route.take()
    }

    pub fn take_operation_route(
        &mut self,
    ) -> Option<(
        crate::Sender<crate::operations::OperationCommand>,
        crate::Receiver<crate::operations::OperationResult>,
    )> {
        self.operation_route.take()
    }

    /// Take the single UI owner route; bounded8 requests/events, no SDK types.
    pub fn take_send_route(
        &mut self,
    ) -> Option<(
        crate::Sender<crate::sending::SendRequest>,
        crate::Receiver<crate::sending::SendEvent>,
    )> {
        self.send_route.take()
    }

    /// Retry, cancel and edit of queued texts; filled once the session is up, empty again when
    /// the worker ends.
    pub fn send_control(&self) -> crate::sending::ControlSlot {
        self.send_control.clone()
    }

    /// Take the single UI owner history route.
    pub fn take_history_route(
        &mut self,
    ) -> Option<(
        crate::Sender<crate::history::HistoryRequest>,
        crate::Receiver<crate::history::HistoryResult>,
    )> {
        self.history_route.take()
    }

    /// Call after the UI loop, never within a render/input callback.
    pub fn shutdown(mut self) -> Result<(), ShutdownError> {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        self.thread
            .take()
            .unwrap()
            .join()
            .map_err(|_| ShutdownError::WorkerPanicked)?
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncError {
    LoggedOut,
    Transport,
}

pub struct RoomSync {
    session: AccountSession,
    previous: BTreeMap<String, RoomSummary>,
    timeline_heads: BTreeMap<String, matrix_domain::EventId>,
    /// Rooms whose SDK latest event is being tracked (a store written before sliding sync has none).
    latest_watched: std::collections::BTreeSet<String>,
    /// Per room: the SDK recency stamp and the local time it was first seen (date fallback, see `activity_fallback`).
    activity_seen: BTreeMap<String, (Option<u64>, u64)>,
    /// SDK space graph, created at the first projection.
    spaces: Option<matrix_sdk_ui::spaces::SpaceService>,
    timelines: Timelines,
    pub(crate) thread_index: crate::thread_badge::Index,
    operation_state: std::sync::Arc<tokio::sync::Mutex<crate::operations::OperationJournal>>,
    /// The SDK room list service of the running sync (set by `sliding::run`), for the open room's subscription.
    pub(crate) room_list: tokio::sync::watch::Sender<Option<std::sync::Arc<matrix_sdk_ui::RoomListService>>>,
}

impl RoomSync {
    pub async fn message_details(
        &self,
        scope: &RoomScope,
        target: &matrix_domain::EventId,
    ) -> Result<crate::operations::MessageDetails, crate::operations::OperationError> {
        let client = self
            .session
            .client
            .as_ref()
            .ok_or(crate::operations::OperationError::Unavailable)?;
        crate::operations::details(
            client,
            &self.timelines,
            self.session.account_id(),
            scope,
            target,
        )
        .await
    }

    pub async fn operate(
        &self,
        request: &crate::operations::OperationRequest,
    ) -> Result<matrix_domain::EventId, crate::operations::OperationError> {
        let client = self
            .session
            .client
            .as_ref()
            .ok_or(crate::operations::OperationError::Unavailable)?;
        crate::operations::perform(
            client,
            &self.timelines,
            self.session.account_id(),
            &self.operation_state,
            request,
        )
        .await
    }

    pub async fn send_text(
        &self,
        request: &crate::sending::SendRequest,
    ) -> Result<matrix_domain::EventId, crate::sending::SendError> {
        let client = self
            .session
            .client
            .as_ref()
            .ok_or(crate::sending::SendError::Unavailable)?;
        let account = self.session.account_id();
        let room = crate::sending::room_for(client, account, request)?;
        if let Some(file) = &request.attachment {
            let timeline = self.timelines.get(&room).await.map_err(|_| crate::sending::SendError::Unavailable)?;
            return crate::sending::send_attachment(client, &room, &timeline, request, file, None, self.timelines.1.clone()).await;
        }
        let timeline = self.timelines.for_request(&room, request).await?;
        crate::sending::send_text_waiting(client, &room, &timeline, request).await
    }

    pub fn new(session: AccountSession) -> Self {
        let timelines = Timelines::new(session.store.as_ref());
        Self {
            session,
            previous: BTreeMap::new(),
            timeline_heads: BTreeMap::new(),
            latest_watched: Default::default(),
            activity_seen: Default::default(),
            spaces: None,
            timelines,
            thread_index: Default::default(),
            operation_state: std::sync::Arc::new(tokio::sync::Mutex::new(Default::default())),
            room_list: tokio::sync::watch::channel(None).0,
        }
    }

    /// Projection over an already logged-in client (the sliding-sync adapter and its tests).
    pub fn from_client(account_id: matrix_domain::AccountId, client: matrix_sdk::Client) -> Self {
        Self::new(AccountSession {
            account_id,
            client: Some(client),
            store: None,
        })
    }

    pub(crate) fn account_id(&self) -> matrix_domain::AccountId {
        self.session.account_id()
    }

    /// Forgets what was read before an ignore change. The SDK empties its event cache on its own task (and the server
    /// filters what is fetched again): waiting for the same clear here means no view reads the old rows afterwards.
    pub(crate) async fn forget_ignored(&self) {
        if let Some(cache) = self.session.client.as_ref().and_then(|c| c.event_cache())
            && let Err(e) = cache.clear_all_rooms().await
        {
            tracing::warn!("clear event cache after ignore change: {e}");
        }
        self.timelines.clear().await;
    }

    pub(crate) fn client(&self) -> Option<&matrix_sdk::Client> {
        self.session.client.as_ref()
    }

    /// Fixture: owned handles so a test can act as the app does while `sliding::run` borrows `self`.
    #[cfg(test)]
    pub(crate) fn live_handles_for_test(&self) -> (matrix_sdk::Client, Timelines) {
        (self.session.client.clone().expect("store-backed session"), self.timelines.clone())
    }

    #[cfg(test)]
    pub(crate) async fn mark_room_for_test(
        &self,
        scope: &RoomScope,
        read: bool,
    ) -> Result<(), crate::operations::OperationError> {
        let client = self.session.client.as_ref().expect("store-backed session");
        crate::operations::mark_room(client, &self.timelines, self.session.account_id(), scope, read, true, false).await
    }

    /// A thread: root from the room's own timeline (the thread's `hit_start` is not reliable,
    /// see THREADS.md) and the replies from a `TimelineFocus::Thread` timeline.
    pub async fn open_thread(
        &self,
        scope: &RoomScope,
        root: &matrix_domain::EventId,
        want: usize,
    ) -> Result<crate::threads::ThreadPage, crate::history::HistoryError> {
        let room = self.thread_room(scope)?;
        crate::threads::open(&self.timelines, &room, root, want).await
    }

    /// Read receipt of one thread (its root as `thread_id`).
    pub async fn mark_thread_read(
        &self,
        scope: &RoomScope,
        root: &matrix_domain::EventId,
        public: bool,
    ) -> Result<bool, crate::operations::OperationError> {
        let client = self.session.client.as_ref().ok_or(crate::operations::OperationError::Unavailable)?;
        crate::threads::mark_read_scoped(client, &self.timelines, self.session.account_id(), scope, root, public).await
    }

    /// Read receipt `main` for the room's own timeline (the same call the open view makes).
    pub async fn mark_main_read(&self, scope: &RoomScope, public: bool) -> Result<bool, crate::operations::OperationError> {
        use crate::operations::OperationError as E;
        let client = self.session.client.as_ref().ok_or(E::Unavailable)?;
        let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).map_err(|_| E::WrongScope)?;
        let room = client.get_room(&id).ok_or(E::Unavailable)?;
        let timeline = self.timelines.get(&room).await.map_err(|_| E::Unavailable)?;
        crate::threads::mark_main(&room, &timeline, public).await.map_err(|_| E::Transport)
    }

    /// A text into a thread (plain, or a reply to one of its events); waits for the server.
    pub async fn send_in_thread(
        &self,
        scope: &RoomScope,
        root: &matrix_domain::EventId,
        reply_to: Option<&matrix_domain::EventId>,
        body: &str,
        attachment: Option<&crate::sending::Attachment>,
    ) -> Result<matrix_domain::EventId, crate::operations::OperationError> {
        let client = self.session.client.as_ref().ok_or(crate::operations::OperationError::Unavailable)?;
        crate::threads::send_scoped(client, &self.timelines, self.session.account_id(), scope, root, reply_to, body, attachment).await?.await
    }

    /// The room's threads, newest activity first, marked unread as the badge counts them.
    pub async fn thread_list(
        &self,
        scope: &RoomScope,
    ) -> Result<Vec<crate::threads::ThreadSummary>, crate::history::HistoryError> {
        let room = self.thread_room(scope)?;
        let listed = crate::threads::list(&room, &[]).await?;
        Ok(crate::thread_watch::project(&listed, &crate::thread_badge::states(&room).await, false).threads)
    }

    fn thread_room(&self, scope: &RoomScope) -> Result<matrix_sdk::Room, crate::history::HistoryError> {
        use crate::history::HistoryError;
        let client = self.session.client.as_ref().ok_or(HistoryError::Unavailable)?;
        if scope.account_id != self.session.account_id() {
            return Err(HistoryError::WrongScope);
        }
        let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).map_err(|_| HistoryError::WrongScope)?;
        client.get_room(&id).filter(|r| r.state() == RoomState::Joined).ok_or(HistoryError::Unavailable)
    }

    /// Read one server page on the backend, never on the UI thread.
    pub async fn history_page(
        &self,
        tag: crate::RequestTag,
        before: Option<String>,
    ) -> Result<crate::history::HistoryPage, crate::history::HistoryError> {
        let client = self
            .session
            .client
            .as_ref()
            .ok_or(crate::history::HistoryError::Unavailable)?;
        fetch_history(
            client,
            &self.timelines,
            self.session.account_id(),
            tag,
            before,
        )
        .await
    }

    /// Open a room: the sync cursor brings the messages missed since the last run, and if
    /// that left a hole after the saved ones the SDK paginates just that hole.
    pub async fn open_history(
        &self,
        tag: crate::RequestTag,
        visibility: crate::receipts::ReadVisibility,
    ) -> Result<
        (
            crate::history::HistoryPage,
            Vec<crate::history::ReactionCount>,
        ),
        crate::history::HistoryError,
    > {
        let client = self
            .session
            .client
            .as_ref()
            .ok_or(crate::history::HistoryError::Unavailable)?;
        let scope = tag.scope().clone();
        let opened = open_page(client, &self.timelines, tag).await?;
        if visibility.sees_last_message() && !opened.0.events.is_empty() {
            self.mark_read(client, &scope.room_id, visibility.public_receipts)
                .await;
        }
        Ok(opened)
    }

    /// Read receipt (public or private) and fully_read for the newest event through the SDK
    /// Timeline, which skips markers that would not move forward; best effort, retried on the next open.
    async fn mark_read(&self, client: &matrix_sdk::Client, room_id: &RoomId, public: bool) {
        use matrix_sdk::ruma::api::client::receipt::create_receipt::v3::ReceiptType;
        let Ok(id) = matrix_sdk::ruma::RoomId::parse(room_id.as_str()) else {
            return;
        };
        let Some(room) = client.get_room(&id) else {
            return;
        };
        let Ok(timeline) = self.timelines.get(&room).await else {
            return;
        };
        let _ = crate::threads::mark_main(&room, &timeline, public).await;
        let _ = timeline.mark_as_read(ReceiptType::FullyRead).await;
    }

    /// Fixture: runs the live `sliding::run` until `Ready` and a quiet moment; returns what the
    /// room list changed compared to the previous call (the run itself empties and refills it
    /// while it starts, so the net difference is what a caller can rely on).
    #[cfg(test)]
    pub(crate) async fn sliding_round(&mut self) -> Result<Vec<RoomListDiff>, SyncError> {
        self.sliding_round_after(async {}).await
    }

    /// Like `sliding_round`, but `action` runs once the run is `Ready`: what it changes on the
    /// server reaches the room list as a live delivery, as in the app (sliding sync only counts
    /// unread from deliveries it sees, so messages sent before the run show as one).
    #[cfg(test)]
    pub(crate) async fn sliding_round_after(
        &mut self,
        action: impl std::future::Future<Output = ()>,
    ) -> Result<Vec<RoomListDiff>, SyncError> {
        use crate::{RoomListEvent, RoomSyncStatus};
        let before = self.previous.clone();
        let (mut tx, mut rx) = crate::bounded(std::num::NonZeroUsize::new(1024).unwrap());
        let collect = async {
            let (mut ready, mut action) = (false, Some(action));
            loop {
                let wait = Duration::from_secs(if ready { 3 } else { 30 });
                match tokio::time::timeout(wait, rx.recv()).await {
                    Ok(Some(RoomListEvent::Status(RoomSyncStatus::Ready))) => {
                        ready = true;
                        if let Some(action) = action.take() {
                            action.await;
                        }
                    }
                    Ok(Some(RoomListEvent::Status(RoomSyncStatus::AuthenticationFailed))) => {
                        return Err(SyncError::LoggedOut);
                    }
                    Ok(Some(_)) => {}
                    _ if ready => return Ok(()),
                    _ => return Err(SyncError::Transport),
                }
            }
        };
        tokio::select! {
            () = crate::sliding::run(self, &mut tx, || {}) => Err(SyncError::Transport),
            done = collect => done,
        }?;
        let mut diffs: Vec<_> = self
            .previous
            .iter()
            .filter(|(id, room)| before.get(*id) != Some(*room))
            .map(|(_, room)| RoomListDiff::Upsert(Box::new(room.clone())))
            .collect();
        diffs.extend(
            before
                .iter()
                .filter(|(id, _)| !self.previous.contains_key(*id))
                .map(|(_, room)| RoomListDiff::Remove(room.scope.clone())),
        );
        Ok(diffs)
    }

    /// Fixture: what a view does when it opens a room, so the list carries its reader circles.
    #[cfg(test)]
    pub(crate) async fn open_view(&self, room: &str) {
        let room = self.client().unwrap().get_room(&matrix_sdk::ruma::RoomId::parse(room).unwrap()).unwrap();
        self.timelines.get(&room).await.unwrap();
    }

    /// Fixture: one sliding round for a bare client, the only way tests catch a client up.
    #[cfg(test)]
    pub(crate) async fn sliding_catch_up(client: &matrix_sdk::Client) -> Result<(), SyncError> {
        Self::from_client(matrix_domain::AccountId::new(0), client.clone()).sliding_round().await.map(drop)
    }

    /// Folds one sync delivery (classic /sync or sliding sync) into peer receipts;
    /// returns the newest event id per room that had timeline events.
    pub(crate) fn observe_joined(
        &mut self,
        rooms: &matrix_sdk::sync::RoomUpdates,
    ) -> Vec<(String, matrix_domain::EventId)> {
        let mut heads = Vec::new();
        for (room, update) in &rooms.joined {
            if let Some(event) = update
                .timeline
                .events
                .iter()
                .rev()
                .find_map(|event| event.event_id())
            {
                heads.push((
                    room.to_string(),
                    matrix_domain::EventId::new(event.as_str()),
                ));
            }
        }
        heads
    }

    /// Rooms already in the SDK store. No network, and nothing that loads a room's history (a Timeline per small
    /// room kept the list away for seconds): reader circles and a missing latest event come with the first live round.
    pub async fn saved_batch(&mut self) -> Result<Vec<RoomListDiff>, SyncError> {
        let rooms = self.session.client.as_ref().ok_or(SyncError::LoggedOut)?.rooms();
        self.project(rooms, true).await
    }

    /// Every stored room, in store order: classic fixtures and recovery from missed deliveries.
    /// The app projects through `summarize_rooms` with the `RoomListService` list.
    pub(crate) async fn summarize(&mut self) -> Result<Vec<RoomListDiff>, SyncError> {
        let rooms = self
            .session
            .client
            .as_ref()
            .ok_or(SyncError::LoggedOut)?
            .rooms();
        self.summarize_rooms(rooms).await
    }

    /// Summaries of the joined and invited rooms among `rooms`; the diff against the last call.
    pub(crate) async fn summarize_rooms(
        &mut self,
        rooms: Vec<matrix_sdk::Room>,
    ) -> Result<Vec<RoomListDiff>, SyncError> {
        self.project(rooms, false).await
    }

    /// `stored`: only what the store holds already (the list at start).
    async fn project(
        &mut self,
        rooms: Vec<matrix_sdk::Room>,
        stored: bool,
    ) -> Result<Vec<RoomListDiff>, SyncError> {
        let client = self.session.client.clone().ok_or(SyncError::LoggedOut)?;
        // The rooms that hold a sticker pack are not conversations.
        let hidden = crate::stickers::hidden_rooms(&client).await;
        let rooms: Vec<_> = rooms.into_iter().filter(|room| !hidden.contains(room.room_id())).collect();
        let mut children_of = self.space_children(&client, &rooms).await;
        let mut current = BTreeMap::new();
        for room in rooms
            .into_iter()
            .filter(|room| matches!(room.state(), RoomState::Joined | RoomState::Invited | RoomState::Knocked))
        {
            // An invitation from an ignored user is not listed (the server only stops sending new ones).
            let inviter = room_inviter(&room).await;
            if let Some(id) = inviter.as_ref().and_then(|i| matrix_sdk::ruma::UserId::parse(&i.user_id).ok())
                && client.is_user_ignored(&id).await
            {
                continue;
            }
            let successor_via = match room.is_tombstoned() {
                true => room
                    .get_state_event_static::<matrix_sdk::ruma::events::room::tombstone::RoomTombstoneEventContent>()
                    .await
                    .ok()
                    .flatten()
                    .and_then(|e| e.deserialize().ok())
                    .map(|e| e.sender().server_name().to_string())
                    .into_iter()
                    .collect(),
                false => Vec::new(),
            };
            // A joined room the SDK has only seen as a room_id (not yet synced) is a bare placeholder (not yet known as a
            // space, no children): it is published with the next batch instead of flashing an empty space. Not keyed on
            // `create_content()`: it stays `None` for a create the SDK cannot read (e.g. `m.federate: "no"`).
            if room.state() == RoomState::Joined && !room.is_state_partially_or_fully_synced() {
                continue;
            }
            let id = room.room_id().as_str().to_owned();
            // Once per room: the SDK computes a missing latest event from the event cache.
            if !stored && room.state() == RoomState::Joined && self.latest_watched.insert(id.clone()) {
                if let Some(latest) = client.latest_events().await {
                    let _ = latest.listen_to_room(room.room_id()).await;
                }
            }
            let peer_receipts = open_receipts(&self.timelines, &room).await;
            let latest = matrix_sdk_ui::timeline::RoomExt::latest_event(&room).await;
            let (thread_unread, thread_mentions) = self.thread_index.unread(&room, stored).await;
            let unread = room.num_unread_notifications() + thread_unread;
            let stamp = room.recency_stamp().map(u64::from);
            let (mut preview, last_event_ts, mut preview_is_label) = row_preview(&latest, unread > 0 || room.is_marked_unread(), &mut self.activity_seen, &id, stamp, now_ms());
            let forwarded = forwarded_latest(&room.latest_event());
            if let Some((text, label)) = forwarded.as_ref().filter(|(t, _)| !t.is_empty()) {
                (preview, preview_is_label) = (Some(text.clone()), *label);
            }
            let children = children_of.remove(&id).unwrap_or_default();
            let (tags, favourite_order) = match room.tags().await {
                Ok(Some(tags)) => (crate::room_tags::group_names(&tags), crate::room_tags::favourite_order(&tags)),
                _ => (Vec::new(), None),
            };
            // Unknown levels (not synced yet) or no own user id: no rights.
            let (edit_rights, moderation, child_rights, read_only, knock_admin, upgradable_from) = match (room.power_levels().await, client.user_id()) {
                (Ok(levels), Some(me)) if room.state() == RoomState::Joined => (
                    {
                        let mut rights = crate::EditRights::from_levels(&levels, me);
                        // A rule the picker cannot show (`restricted`) must not be overwritten: nothing to edit there.
                        rights.access &= room.join_rule().is_some_and(|rule| crate::access::offered(room.version().as_ref()).iter().any(|o| o == rule.as_str()));
                        rights
                    },
                    crate::ModerationRights::from_levels(&levels, me),
                    room.is_space() && levels.user_can_send_state(me, matrix_sdk::ruma::events::StateEventType::SpaceChild),
                    !levels.user_can_send_message(me, matrix_sdk::ruma::events::MessageLikeEventType::RoomMessage),
                    crate::knock_requests::may_review(
                        true,
                        matches!(room.join_rule(), Some(matrix_sdk::ruma::events::room::join_rules::JoinRule::Knock | matrix_sdk::ruma::events::room::join_rules::JoinRule::KnockRestricted(_))),
                        levels.user_can_invite(me),
                        levels.user_can_kick(me),
                    ),
                    (crate::can_upgrade(&levels, me) && !room.is_tombstoned() && !room.is_space())
                        .then(|| room.clone_info().room_version().map(|v| v.to_string()))
                        .flatten(),
                ),
                _ => (crate::EditRights::default(), crate::ModerationRights::default(), false, false, false, None),
            };
            current.insert(
                id.clone(),
                RoomSummary {
                    scope: RoomScope {
                        account_id: self.session.account_id(),
                        room_id: RoomId::new(id.clone()),
                    },
                    name: room_label(room.display_name().await.ok(), &id, room.state() == RoomState::Knocked),
                    unread,
                    info: crate::RoomInfo {
                        edit_rights,
                        moderation,
                        upgradable_from,
                        child_rights,
                        knock_admin,
                        read_only,
                        public_read_receipts: peer_receipts,
                        preview,
                        preview_is_label,
                        forwarded: forwarded.is_some(),
                        last_event_ts,
                        own_sent_ts: if stored { crate::own_sent::saved(&room).await } else { crate::own_sent::latest(&room).await },
                        invited: room.state() == RoomState::Invited,
                        inviter,
                        knocked: room.state() == RoomState::Knocked,
                        topic: room.topic(),
                        topic_view: room_topic_view(&room).await,
                        avatar: room_avatar(&room).await,
                        marked_unread: room.is_marked_unread(),
                        joined_members: room.joined_members_count(),
                        mentions: room.num_unread_mentions() + thread_mentions,
                        thread_unread,
                        thread_mentions,
                        is_space: room.is_space(),
                        children,
                        encrypted: (!room.encryption_state().is_unknown())
                            .then(|| room.encryption_state().is_encrypted()),
                        tags,
                        favourite_order,
                        notification_mode: crate::notify::mode_from_sdk(room.cached_user_defined_notification_mode()),
                        aliases: room
                            .canonical_alias()
                            .into_iter()
                            .chain(room.alt_aliases())
                            .map(|a| a.to_string())
                            .collect(),
                        dm_user_id: room.direct_targets().iter().map(|u| u.to_string()).min(),
                        tombstoned: room.is_tombstoned(),
                        successor: room.successor_room().map(|s| s.room_id.to_string()),
                        predecessor: room.predecessor_room().map(|p| p.room_id.to_string()),
                        room_version: room.version().map(|v| v.to_string()),
                        successor_via,
                    },
                },
            );
        }
        let mut changes: Vec<_> = current
            .iter()
            .filter(|(id, room)| self.previous.get(*id) != Some(*room))
            .map(|(_, room)| RoomListDiff::Upsert(Box::new(room.clone())))
            .collect();
        changes.extend(
            self.previous
                .iter()
                .filter(|(id, _)| !current.contains_key(*id))
                .map(|(_, room)| RoomListDiff::Remove(room.scope.clone())),
        );
        self.activity_seen.retain(|id, _| current.contains_key(id));
        self.previous = current;
        Ok(changes)
    }

    /// One room's counters again, after its event cache moved: thread counters change without a room update.
    pub(crate) async fn refresh_unread(&mut self, id: &matrix_sdk::ruma::RoomId) -> Option<RoomListDiff> {
        let room = self.session.client.as_ref()?.get_room(id)?;
        self.previous.get(id.as_str())?;
        let (thread_unread, thread_mentions) = self.thread_index.unread(&room, false).await;
        let summary = self.previous.get_mut(id.as_str())?;
        let unread = room.num_unread_notifications() + thread_unread;
        let mentions = room.num_unread_mentions() + thread_mentions;
        if (summary.unread, summary.info.mentions, summary.info.thread_unread, summary.info.thread_mentions) == (unread, mentions, thread_unread, thread_mentions) {
            return None;
        }
        (summary.unread, summary.info.mentions, summary.info.thread_unread, summary.info.thread_mentions) = (unread, mentions, thread_unread, thread_mentions);
        Some(RoomListDiff::Upsert(Box::new(summary.clone())))
    }

    /// Reader circles of the open rooms only, as changes to the summaries already published.
    pub(crate) async fn refresh_receipts(&mut self) -> Vec<RoomListDiff> {
        let Some(client) = self.session.client.clone() else {
            return Vec::new();
        };
        let mut changes = Vec::new();
        // shortcut: every open room is read again at each change; track the changed one if many open rooms make this show.
        for id in self.timelines.open_rooms().await {
            let Some(room) = client.get_room(&id) else { continue };
            let receipts = open_receipts(&self.timelines, &room).await;
            if let Some(summary) = self.previous.get_mut(id.as_str())
                && summary.info.public_read_receipts != receipts
            {
                summary.info.public_read_receipts = receipts;
                changes.push(RoomListDiff::Upsert(Box::new(summary.clone())));
            }
        }
        changes
    }

    /// Fires when the timeline of an open room changes (receipts included).
    pub(crate) fn timelines_changed(&self) -> std::sync::Arc<tokio::sync::Notify> {
        self.timelines.3.changed.clone()
    }

    /// Direct children of each joined space, from the SDK space graph (parents are joined spaces
    /// only, cycles removed); the graph is rebuilt by `top_level_joined_spaces`.
    async fn space_children(
        &mut self,
        client: &matrix_sdk::Client,
        rooms: &[matrix_sdk::Room],
    ) -> BTreeMap<String, Vec<RoomId>> {
        let service = match &self.spaces {
            Some(service) => service,
            None => self.spaces.insert(matrix_sdk_ui::spaces::SpaceService::new(client.clone()).await),
        };
        service.top_level_joined_spaces().await;
        let mut children: BTreeMap<String, Vec<RoomId>> = BTreeMap::new();
        for room in rooms {
            for parent in service.joined_parent_ids_of_child(room.room_id()).await {
                children.entry(parent.to_string()).or_default().push(RoomId::new(room.room_id().as_str()));
            }
        }
        // The order of the space (`order`, age, room id); a child the state does not list yet goes last, by id.
        for (parent, list) in &mut children {
            let ranked = match rooms.iter().find(|r| r.room_id().as_str() == parent) {
                Some(space) => crate::operations::ordered_children(space).await,
                None => Vec::new(),
            };
            let rank = |id: &RoomId| ranked.iter().position(|(c, _)| c.as_str() == id.as_str()).unwrap_or(usize::MAX);
            list.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.as_str().cmp(b.as_str())));
        }
        children
    }

    /// Scope of a room projected by the last `summarize_rooms` (joined or invited).
    pub(crate) fn scope_of(&self, room: &str) -> Option<RoomScope> {
        self.previous.get(room).map(|summary| summary.scope.clone())
    }

    pub(crate) fn timeline_activity(
        &mut self,
        heads: Vec<(String, matrix_domain::EventId)>,
    ) -> Vec<RoomScope> {
        self.timeline_heads
            .retain(|room, _| self.previous.contains_key(room));
        heads
            .into_iter()
            .filter_map(|(room, head)| {
                let summary = self.previous.get(&room)?;
                if self.timeline_heads.get(&room) == Some(&head) {
                    return None;
                }
                self.timeline_heads.insert(room, head);
                Some(summary.scope.clone())
            })
            .collect()
    }
}

/// Preview text from the SDK latest event (`LatestEventValue`, kept by the SDK across edits,
/// redactions and unsent local messages); a short English label (translated when drawn, see
/// `row_text::engine_placeholder`) for anything without text. None only for no event and invites.
fn latest_event_text(latest: &matrix_sdk_ui::timeline::LatestEventValue) -> Option<(String, bool)> {
    use matrix_sdk_ui::timeline::{LatestEventValue, MsgLikeKind, TimelineItemContent as C};
    let (LatestEventValue::Remote { content, .. } | LatestEventValue::Local { content, .. }) = latest
    else {
        return None;
    };
    let label = |s: &str| Some((s.to_owned(), true));
    match content {
        C::MsgLike(m) => match &m.kind {
            MsgLikeKind::Poll(p) => Some((p.results().question, false)).filter(|(q, _)| !q.is_empty()).or_else(|| label("Poll")),
            MsgLikeKind::Message(message) => Some(msgtype_preview(message.msgtype())),
            // The sticker's own description after the label, when it has one (`row_text::preview_label` translates the prefix).
            MsgLikeKind::Sticker(s) => match s.content().body.trim() {
                "" => label("Sticker"),
                body => Some((format!("Sticker · {body}"), true)),
            },
            MsgLikeKind::Redacted => label("Message deleted"),
            MsgLikeKind::UnableToDecrypt(_) => label("Encrypted message"),
            MsgLikeKind::LiveLocation(_) => label("Location"),
            MsgLikeKind::Other(_) => label("New message"),
        },
        C::CallInvite => label("Call"),
        // As the call's bubble in the chat says it; a local echo is ours.
        C::RtcNotification { .. } => label(if matches!(latest, LatestEventValue::Remote { is_own: false, .. }) { "Incoming call" } else { "Outgoing call" }),
        C::MembershipChange(_) | C::ProfileChange(_) | C::OtherState(_) | C::FailedToParseState { .. } => label("Room update"),
        C::FailedToParseMessageLike { .. } => label("New message"),
    }
}

/// The one-line text of a message type in the room list; true when it is an engine label, not the user's text.
fn msgtype_preview(msgtype: &MessageType) -> (String, bool) {
    match msgtype {
        MessageType::Image(_) => ("Image".to_owned(), true),
        MessageType::Audio(a) if a.voice.is_some() => ("Voice message".to_owned(), true),
        other if other.body().trim().is_empty() => ("Message without text".to_owned(), true),
        other => (other.body().to_owned(), false),
    }
}

/// The room's latest event when it is a forwarded message: its true text for the list (the SDK's typed value shows
/// the fallback with the `matrix:` link), and that it is forwarded. `None` for any other latest event.
pub(crate) fn forwarded_latest(latest: &matrix_sdk_base::latest_event::LatestEventValue) -> Option<(String, bool)> {
    use matrix_sdk_base::latest_event::LatestEventValue::{LocalCannotBeSent, LocalHasBeenSent, LocalIsSending, Remote};
    let content = match latest {
        Remote(event) => event.raw().get_field::<serde_json::Value>("content").ok().flatten()?,
        // A local echo (queued, sending, failed, sent and not echoed yet) holds the content as it was queued, mark included.
        LocalIsSending(local) | LocalCannotBeSent(local) | LocalHasBeenSent { value: local, .. } => {
            let (raw, kind) = local.content.clone().into_raw();
            if kind != "m.room.message" {
                return None;
            }
            serde_json::from_str(raw.json().get()).ok()?
        }
        _ => return None,
    };
    crate::forward::is_forwarded(&content).then(|| crate::forward::shown(&content).map(|s| shown_preview(&s)).unwrap_or_default())
}

/// `msgtype_preview` (text, is an engine label) for the JSON of a shown message (a local echo's media has no source yet, so no typed content to read).
fn shown_preview(shown: &serde_json::Value) -> (String, bool) {
    let text = |key: &str| shown.get(key).and_then(serde_json::Value::as_str).unwrap_or_default();
    match text("msgtype") {
        "m.image" => ("Image".to_owned(), true),
        "m.audio" if shown.get("org.matrix.msc3245.voice").is_some() => ("Voice message".to_owned(), true),
        _ if text("body").trim().is_empty() => ("Message without text".to_owned(), true),
        _ => (text("body").to_owned(), false),
    }
}

/// Timestamp (ms since epoch) of the latest event, text or not; None for no event or an invite
/// (stripped state carries no event time).
pub(crate) fn latest_event_ts(latest: &matrix_sdk_ui::timeline::LatestEventValue) -> Option<u64> {
    use matrix_sdk_ui::timeline::LatestEventValue::{Local, Remote};
    match latest {
        Remote { timestamp, .. } | Local { timestamp, .. } => Some(timestamp.0.into()),
        _ => None,
    }
}

/// Preview, date and «the preview is an engine label» of a room row: from the SDK latest event; when it has none
/// (e.g. not decryptable) and the room is unread, the «New message» label and the date of `activity_fallback`.
/// The SDK never offers an undecryptable, deleted or foreign state event as latest (matrix-sdk `latest_event/builder.rs`),
/// so for those it falls back to the user's own join: that value is necessarily stale and is treated as none (with unread the
/// «New message» label and the fallback date, without it nothing: the join's date is not the date of anything the user sees).
// The unit cases below prove the mapping only; the app's behaviour with those events is in tests/sliding_adapter.rs.
pub(crate) fn row_preview(
    latest: &matrix_sdk_ui::timeline::LatestEventValue,
    unread: bool,
    seen: &mut BTreeMap<String, (Option<u64>, u64)>,
    room: &str,
    stamp: Option<u64>,
    now: u64,
) -> (Option<String>, Option<u64>, bool) {
    use matrix_sdk_ui::timeline::{LatestEventValue as L, TimelineItemContent as C};
    let stale_join = matches!(latest, L::Remote { content: C::MembershipChange(_) | C::ProfileChange(_), .. } | L::Local { content: C::MembershipChange(_) | C::ProfileChange(_), .. });
    if stale_join && !unread {
        // The join's date is when the room was created or joined, not when something happened: show nothing.
        (None, None, false)
    } else if (matches!(latest, L::None) || stale_join) && unread {
        (Some("New message".to_owned()), Some(activity_fallback(seen, room, stamp, now)), true)
    } else {
        let text = latest_event_text(latest);
        (text.as_ref().map(|t| t.0.clone()), latest_event_ts(latest), text.is_some_and(|t| t.1))
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Date for a room whose latest event the SDK cannot give: the SDK exposes only the room's recency
/// stamp (an opaque counter, not a time), so the date is the local time that stamp was first seen.
// shortcut: not persisted, so after a restart it is the launch time; upgrade if the SDK ever exposes the bump time.
pub(crate) fn activity_fallback(seen: &mut BTreeMap<String, (Option<u64>, u64)>, room: &str, stamp: Option<u64>, now: u64) -> u64 {
    let entry = seen.entry(room.to_owned()).or_insert((stamp, now));
    if entry.0 != stamp {
        *entry = (stamp, now);
    }
    entry.1
}

/// Name shown in the room list: the SDK-computed display name; «Stanza vuota» for an unnamed room with
/// nobody else in it (SDK `Empty`), the raw id only as a last resort. A request (`knocked`) has no
/// state yet: its id stays, so the name the user saw in the directory can stand in.
fn room_label(name: Option<matrix_sdk::RoomDisplayName>, id: &str, knocked: bool) -> String {
    use matrix_sdk::RoomDisplayName as N;
    match name {
        Some(N::Named(n) | N::Aliased(n) | N::Calculated(n) | N::EmptyWas(n)) if !n.is_empty() => n,
        Some(N::Empty) if !knocked => "Stanza vuota".to_owned(),
        _ => id.to_owned(),
    }
}

/// The topic rendered for the details panel: `m.topic` text/html if the state event has it, else the plain text as markdown.
async fn room_topic_view(room: &matrix_sdk::Room) -> Option<crate::rich_text::Topic> {
    let plain = room.topic().filter(|t| !t.trim().is_empty())?;
    // Read from the local state store; invites carry stripped state and the plain text only.
    let event = room
        .get_state_event_static::<matrix_sdk::ruma::events::room::topic::RoomTopicEventContent>()
        .await
        .ok()
        .flatten()
        .and_then(|e| serde_json::to_value(e).ok());
    let html = event
        .as_ref()
        .and_then(|e| e.pointer("/content/m.topic/m.text"))
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().find(|r| r.get("mimetype").and_then(|m| m.as_str()) == Some("text/html")))
        .and_then(|r| r.get("body"))
        .and_then(|b| b.as_str());
    Some(crate::rich_text::topic(&plain, html))
}

/// Avatar to show: the room's own, else for a 1:1 DM the other person's (as Element X does).
/// Local store only (`get_member_no_sync`): no request is made for it.
async fn room_inviter(room: &matrix_sdk::Room) -> Option<crate::Inviter> {
    if room.state() != RoomState::Invited {
        return None;
    }
    let invite = room.invite_details().await.ok()?;
    let member = invite.inviter.as_ref();
    Some(crate::Inviter {
        user_id: invite.inviter_id.to_string(),
        name: member.and_then(|m| m.display_name()).map(str::to_owned),
        avatar: member.and_then(|m| m.avatar_url()).map(|u| u.to_string()),
    })
}

async fn room_avatar(room: &matrix_sdk::Room) -> Option<String> {
    // The sliding-sync avatar may be server-derived, so read the actual state event.
    if let Ok(Some(event)) = room
        .get_state_event_static::<matrix_sdk::ruma::events::room::avatar::RoomAvatarEventContent>()
        .await
    {
        let own = serde_json::to_value(event).ok();
        if let Some(url) = own
            .as_ref()
            .and_then(|e| e.pointer("/content/url"))
            .and_then(|v| v.as_str())
            .filter(|url| !url.is_empty())
        {
            return Some(url.to_owned());
        }
    }
    let heroes = room.heroes().await;
    let [hero] = heroes.as_slice() else {
        return None;
    };
    if !room.is_direct().await.unwrap_or(false) {
        return None;
    }
    if let Some(a) = nonempty(hero.avatar_url.as_deref()) {
        return Some(a);
    }
    let member = room.get_member_no_sync(&hero.user_id).await.ok().flatten()?;
    nonempty(member.avatar_url())
}

/// An empty mxc string means "no avatar".
fn nonempty(uri: Option<&matrix_sdk::ruma::MxcUri>) -> Option<String> {
    uri.filter(|u| !u.as_str().is_empty()).map(|u| u.to_string())
}

async fn unstarted_shutdown(
    sends: &mut crate::Receiver<crate::sending::SendRequest>,
    operations: &mut crate::Receiver<crate::operations::OperationCommand>,
    media: &mut crate::Receiver<crate::media::MediaCommand>,
) -> Result<(), ShutdownError> {
    sends.close();
    operations.close();
    media.close();
    let mut unconfirmed = false;
    while sends.recv().await.is_some() {
        unconfirmed = true;
    }
    while let Some(command) = operations.recv().await {
        unconfirmed |= matches!(command, crate::operations::OperationCommand::Apply(_));
    }
    while let Some(command) = media.recv().await {
        unconfirmed |= matches!(command, crate::media::MediaCommand::Send { .. });
    }
    if unconfirmed {
        Err(ShutdownError::WriteUnconfirmed)
    } else {
        Ok(())
    }
}

/// One save in its own task; its answer goes to `done` (see [`next_media_command`]).
fn spawn_save(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    stop: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    done: &tokio::sync::mpsc::UnboundedSender<crate::media::MediaEvent>,
    tag: crate::RequestTag,
    event: matrix_domain::EventId,
    path: std::path::PathBuf,
) {
    let (client, stop, done) = (client.clone(), stop.clone(), done.clone());
    tokio::spawn(async move {
        let save = crate::video_file::save_attachment_with_progress(
            &client,
            account,
            &tag,
            &event,
            &path,
            crate::media::MAX_SAVE_BYTES,
            |received, total| {
                let _ = done.send(crate::media::MediaEvent::Progress { tag: tag.clone(), event: event.clone(), received, total });
            },
        );
        let keep = crate::media_cache::deliver_then_keep(&stop, save, async |result| {
            let _ = done.send(crate::media::MediaEvent::Saved { tag: tag.clone(), event: event.clone(), result });
        });
        keep.await;
    });
}

/// A video read in its own task so progress reaches the UI while it downloads.
#[cfg(any(target_os = "ios", target_os = "macos"))]
fn spawn_video_bytes(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    stop: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    done: &tokio::sync::mpsc::UnboundedSender<crate::media::MediaEvent>,
    tag: crate::RequestTag,
    event: matrix_domain::EventId,
) {
    let (client, stop, done) = (client.clone(), stop.clone(), done.clone());
    tokio::spawn(async move {
        let fetch = crate::video_file::video_bytes(&client, account, &tag, &event, crate::video_file::MAX_VIDEO_BYTES, |received, total| {
            let _ = done.send(crate::media::MediaEvent::Progress { tag: tag.clone(), event: event.clone(), received, total });
        });
        let keep = crate::media_cache::deliver_then_keep(&stop, fetch, async |result| {
            let _ = done.send(crate::media::MediaEvent::VideoBytes { tag: tag.clone(), event: event.clone(), result });
        });
        keep.await;
    });
}

/// The format of a large-view original: from the bytes just fetched, else from the picture or the bytes already in memory.
fn original_format(seen: Option<crate::media::MediaFormat>, result: &Result<crate::media::DownloadedPng, crate::media::MediaError>, tag: &crate::RequestTag, event: &matrix_domain::EventId) -> Option<crate::media::MediaFormat> {
    let of = |bytes: &[u8]| crate::media_format::describe(std::io::Cursor::new(bytes));
    seen.or_else(|| match result {
        Ok(downloaded) => Some(of(&downloaded.bytes)),
        Err(_) => crate::media::auto_get(tag.scope(), event).map(|bytes| of(&bytes)),
    })
}

fn cache_download(cache: &mut crate::media::MediaCache, tag: &crate::RequestTag, event: &matrix_domain::EventId, original: bool, downloaded: &crate::media::DownloadedPng) {
    if !original && downloaded.variant == crate::media::MediaVariant::Original {
        crate::media::auto_put(tag.scope(), event, downloaded.bytes.clone());
    }
    cache.insert(crate::media::MediaKey { variant: downloaded.variant, scope: tag.scope().clone(), event_id: event.clone() }, downloaded.bytes.clone());
}

async fn cached_image(
    cache: &mut crate::media::MediaCache,
    tag: &crate::RequestTag,
    event: &matrix_domain::EventId,
    original: bool,
) -> Result<Option<crate::media::DownloadedPng>, crate::media::MediaError> {
    use crate::media::{MediaKey, MediaVariant::{Original, Thumbnail}, MediaError};
    let key = |variant| MediaKey { variant, scope: tag.scope().clone(), event_id: event.clone() };
    if !original {
        let bytes = crate::media::auto_get(tag.scope(), event)
            .or_else(|| cache.get(&key(Original)).map(|b| b.to_vec()));
        if let Some(bytes) = bytes && let Some(mime) = crate::media_sdk::mime_or_svg(&bytes).filter(|m| *m != crate::media_sdk::SVG_MIME) {
            match crate::media_sdk::decode_preview(bytes.clone(), mime, tag).await {
                Ok(preview) if preview.anim.is_some() => return Ok(Some(crate::media::DownloadedPng { variant: Original, bytes, preview })),
                Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
                _ => {}
            }
        }
    }
    // A bigger preview prefers the original already here: the stored thumbnail may be a small one.
    let bigger = crate::media::preview_limit() != (320, 240);
    let variants: &[_] = if original { &[Original] } else if bigger { &[Original, Thumbnail] } else { &[Thumbnail, Original] };
    let hit = variants.iter().copied()
        .find_map(|v| cache.get(&key(v)).map(|b| (v, b.to_vec())))
        .or_else(|| crate::media::auto_get(tag.scope(), event).map(|b| (Original, b)));
    let Some((variant, bytes)) = hit else { return Ok(None) };
    let mime = crate::media_sdk::mime_or_svg(&bytes).ok_or(MediaError::InvalidImage)?;
    let preview = if original {
        crate::media_sdk::decode_original(bytes.clone(), mime, tag).await?
    } else {
        crate::media_sdk::decode_within(bytes.clone(), mime, tag, crate::media::preview_limit()).await?
    };
    Ok(Some(crate::media::DownloadedPng { variant, bytes, preview }))
}

#[cfg(test)]
mod cached_image_animation_tests {
    use super::*;
    use crate::media::{MediaCache, MediaKey, MediaVariant};
    use matrix_domain::{AccountId, EventId, RoomId, RoomScope};

    #[test]
    fn inline_original_larger_than_worker_cache_is_reusable() {
        let scope = RoomScope { account_id: AccountId::new(987625), room_id: RoomId::new("!large:fixture.invalid") };
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(scope.clone()).unwrap();
        let event = EventId::new("$large:fixture.invalid");
        let mut cache = MediaCache::new(8 * 1024 * 1024);
        let bytes = vec![7; 8 * 1024 * 1024 + 1];
        let preview = crate::media::Preview { width: 1, height: 1, rgba: vec![0; 4], anim: None, decoded_on: std::thread::current().id() };
        let download = crate::media::DownloadedPng { variant: MediaVariant::Original, bytes: bytes.clone(), preview };
        cache_download(&mut cache, &tag, &event, false, &download);
        assert!(crate::media::auto_get(&scope, &event).as_deref() == Some(bytes.as_slice()));
        crate::media::auto_clear(scope.account_id);
    }

    #[tokio::test]
    async fn encrypted_animation_uses_thumbnail_until_original_is_prefetched() {
        use std::{io::Read, sync::{Arc, Mutex}};
        use matrix_sdk::ruma::{api::MatrixVersion, events::room::EncryptedFile, owned_mxc_uri};
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
        use crate::media::MediaVariant::{Original, Thumbnail};

        let webp = include_bytes!("../tests/fixtures/two-frame.webp").as_slice();
        let apng = include_bytes!("../tests/fixtures/two-frame-apng.png").as_slice();
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for red in [0, 255] {
                encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(640, 360, image::Rgba([red, 0, 0, 255])))).unwrap();
            }
        }
        let still = |format| {
            let mut out = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(3, 2).write_to(&mut out, format).unwrap();
            out.into_inner()
        };
        let (still_webp, still_jpeg) = (still(image::ImageFormat::WebP), still(image::ImageFormat::Jpeg));
        let avif = include_bytes!("../tests/fixtures/alpha.avif").as_slice();
        let cases = [(webp, "image/webp"), (apng, "image/png"), (apng, "image/png"), (apng, "image/png"), (apng, "image/png"), (apng, "image/png"),
            (&gif, "image/gif"), (&gif, "image/gif"), (apng, "image/apng"),
            // From here on: the viewer's read with nothing in memory yet (a step onto the picture), some with a MIME that lies.
            (&still_webp, "image/webp"), (&still_webp, "image/jpeg"), (webp, "image/jpeg"), (&still_jpeg, "image/webp"), (&gif, "image/webp"), (apng, "image/webp"), (avif, "image/webp")];
        let mut unread = Vec::new();
        for (index, (original, mime)) in cases.into_iter().enumerate() {
            let encrypt = |bytes: &[u8], uri| {
                let mut input = std::io::Cursor::new(bytes);
                let mut encryptor = matrix_sdk_crypto::AttachmentEncryptor::new(&mut input);
                let mut ciphertext = Vec::new();
                encryptor.read_to_end(&mut ciphertext).unwrap();
                let info = encryptor.finish();
                (ciphertext, serde_json::to_value(EncryptedFile::new(uri, info.encryption_info, info.hashes)).unwrap())
            };
            let mut png = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgba8(2, 2).write_to(&mut png, image::ImageFormat::Png).unwrap();
            let thumb_bytes = if index == 2 || index == 3 || index == 5 { b"invalid thumbnail".to_vec() } else { png.into_inner() };
            let (thumb_cipher, thumb_file) = encrypt(&thumb_bytes, owned_mxc_uri!("mxc://fixture.invalid/thumb"));
            let (original_cipher, original_file) = encrypt(original, owned_mxc_uri!("mxc://fixture.invalid/original"));
            let event = serde_json::json!({"type":"m.room.message", "event_id":"$image", "room_id":"!image:fixture.invalid", "sender":"@alice:fixture.invalid", "origin_server_ts":1,
                "content":{"msgtype":"m.image", "body":"synthetic", "file":original_file, "info":{"mimetype":mime, "size":if index == 2 { 26 << 20 } else { original.len() }, "thumbnail_file":thumb_file}}});
            let sync = serde_json::json!({"pos":"1", "lists":{"all_rooms":{"count":1}}, "extensions":{}, "rooms":{"!image:fixture.invalid":{"initial":true, "joined_count":1, "required_state":[{"type":"m.room.member", "state_key":"@alice:fixture.invalid", "sender":"@alice:fixture.invalid", "event_id":"$member", "origin_server_ts":1, "content":{"membership":"join"}}], "timeline":[]}}});
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let requests = Arc::new(Mutex::new(Vec::<String>::new()));
            let recorded = requests.clone();
            let server = tokio::spawn(async move {
                'accept: loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut headers = Vec::new();
                    while !headers.ends_with(b"\r\n\r\n") { match stream.read_u8().await { Ok(b) => headers.push(b), Err(_) => continue 'accept } }
                    let headers = String::from_utf8(headers).unwrap();
                    if let Some(len) = headers.split("\r\n").find_map(|l| l.split_once(':').and_then(|(k, v)| k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok()).flatten())) {
                        let _ = stream.read_exact(&mut vec![0u8; len]).await;
                    }
                    let path = headers.split_whitespace().nth(1).unwrap().to_owned();
                    recorded.lock().unwrap().push(path.clone());
                    let bytes = if path.contains("/sync?") { serde_json::to_vec(&sync).unwrap() }
                        else if path.contains("/event/") { serde_json::to_vec(&event).unwrap() }
                        else if path.contains("/download/") && path.contains("/thumb") { thumb_cipher.clone() }
                        else if path.contains("/download/") && path.contains("/original") { original_cipher.clone() }
                        else { b"{}".to_vec() };
                    let header = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
                    if stream.write_all(header.as_bytes()).await.is_ok() { let _ = stream.write_all(&bytes).await; }
                }
            });
            let client = matrix_sdk::Client::builder().homeserver_url(format!("http://{address}"))
                .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
                .server_versions([MatrixVersion::V1_0]).build().await.unwrap();
            let session: matrix_sdk::authentication::matrix::MatrixSession = serde_json::from_value(serde_json::json!({"user_id":"@alice:fixture.invalid", "device_id":"TEST", "access_token":"synthetic"})).unwrap();
            client.restore_session(session).await.unwrap();
            RoomSync::sliding_catch_up(&client).await.unwrap();
            let scope = RoomScope { account_id: AccountId::new(987630 + index as u64), room_id: RoomId::new("!image:fixture.invalid") };
            let mut views = crate::ViewRequests::new();
            let tag = views.start(scope.clone()).unwrap();
            let id = EventId::new("$image");
            let mut cache = MediaCache::new(1024 * 1024);
            if index >= 9 {
                let large = crate::media_sdk::download_png(&client, scope.account_id, &tag, &id, true, true, &mut None).await;
                // Animated WebP, GIF and APNG keep moving whatever the event calls them.
                match large {
                    Ok(got) => assert_eq!(got.preview.anim.map(|a| a.rgba.len()), matches!(index, 11 | 13 | 14).then_some(2), "case {index}"),
                    Err(e) => unread.push((index, mime, e)),
                }
                server.abort();
                continue;
            }
            let result = crate::media_sdk::download_png(&client, scope.account_id, &tag, &id, false, index != 4 && index != 5 && index != 7, &mut None).await;
            // Animated types with a readable original go straight to it: a thumbnail is a still.
            if matches!(index, 0 | 6 | 8) {
                let got = result.unwrap();
                assert_eq!(got.variant, Original, "case {index}");
                let anim = got.preview.anim.expect("animates");
                assert_eq!((anim.rgba.len(), anim.width.max(anim.height) <= 512), (2, true), "case {index}");
                // The viewer's read of the same event: frames too.
                let large = crate::media_sdk::download_png(&client, scope.account_id, &tag, &id, true, true, &mut None).await.unwrap();
                assert_eq!(large.preview.anim.expect("animates in the viewer").rgba.len(), 2, "case {index}");
                server.abort();
                continue;
            }
            // Over the download limit (or not allowed): a still, never the original.
            if index == 7 {
                assert_eq!(requests.lock().unwrap().iter().filter(|p| p.contains("/download/") && p.contains("/original")).count(), 0);
                assert_eq!(result.expect("a still").variant, Thumbnail);
                server.abort();
                continue;
            }
            assert_eq!(requests.lock().unwrap().iter().filter(|p| p.contains("/download/") && p.contains("/thumb")).count(), 1);
            if index == 4 || index == 5 {
                assert_eq!(requests.lock().unwrap().iter().filter(|p| p.contains("/download/") && p.contains("/original")).count(), 0);
                if index == 4 { assert_eq!(result.unwrap().variant, Thumbnail); } else { assert!(result.is_err()); }
                server.abort();
                continue;
            }
            if index == 2 {
                assert_eq!(requests.lock().unwrap().iter().filter(|p| p.contains("/download/") && p.contains("/original")).count(), 0, "oversized automatic fallback must not fetch original");
                assert!(result.is_err());
                server.abort();
                continue;
            }
            let thumb = result.unwrap();
            if index == 3 {
                assert_eq!(thumb.variant, Original);
                assert_eq!(thumb.preview.anim.unwrap().rgba.len(), 2);
                assert_eq!(requests.lock().unwrap().iter().filter(|p| p.contains("/download/") && p.contains("/original")).count(), 1, "an authorized fallback still fetches the original");
                server.abort();
                continue;
            }
            assert_eq!(thumb.variant, Thumbnail);
            assert!(thumb.preview.anim.is_none());
            assert!(cache.insert(MediaKey { variant: Thumbnail, scope: scope.clone(), event_id: id.clone() }, thumb.bytes));
            assert_eq!(requests.lock().unwrap().iter().filter(|p| p.contains("/download/") && p.contains("/original")).count(), 0, "without authorization no original is fetched");
            assert!(matches!(crate::video_file::prefetch_attachment(&client, scope.account_id, &tag, &id, original.len() - 1, |_, _| {}).await, Err(crate::media::MediaError::TooLarge)));
            assert_eq!(requests.lock().unwrap().iter().filter(|p| p.contains("/download/") && p.contains("/original")).count(), 0, "declared size over cap must not start a download");
            crate::video_file::prefetch_attachment(&client, scope.account_id, &tag, &id, crate::media::MAX_MEDIA_BYTES, |_, _| {}).await.unwrap();
            let got = cached_image(&mut cache, &tag, &id, false).await.unwrap().unwrap();
            assert_eq!(got.variant, Original);
            assert_eq!(got.preview.anim.unwrap().rgba.len(), 2);
            let reentered = cached_image(&mut cache, &tag, &id, false).await.unwrap().unwrap();
            assert_eq!(reentered.variant, Original);
            assert_eq!(reentered.preview.anim.unwrap().rgba.len(), 2);
            assert_eq!(requests.lock().unwrap().iter().filter(|p| p.contains("/download/") && p.contains("/original")).count(), 1);
            server.abort();
            crate::media::auto_clear(scope.account_id);
        }
        assert!(unread.is_empty(), "not opened: {unread:?}");
    }

    /// The large view reads the original: it keeps the still at its own size (what «Copy» uses) and gets the bubble's frames.
    #[tokio::test]
    async fn the_large_view_original_of_a_moving_picture_has_its_frames() {
        let scope = RoomScope { account_id: AccountId::new(987626), room_id: RoomId::new("!viewer:fixture.invalid") };
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(scope.clone()).unwrap();
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for red in [0, 255] {
                encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(640, 360, image::Rgba([red, 0, 0, 255])))).unwrap();
            }
        }
        let webp = include_bytes!("../tests/fixtures/two-frame.webp").as_slice();
        let apng = include_bytes!("../tests/fixtures/two-frame-apng.png").as_slice();
        for (i, original) in [gif.as_slice(), webp, apng].into_iter().enumerate() {
            let event = EventId::new(format!("$viewer{i}:fixture.invalid"));
            let mut cache = MediaCache::new(1024 * 1024);
            assert!(cache.insert(MediaKey { variant: MediaVariant::Original, scope: scope.clone(), event_id: event.clone() }, original.to_vec()));
            let got = cached_image(&mut cache, &tag, &event, true).await.unwrap().unwrap().preview;
            let anim = got.anim.unwrap_or_else(|| panic!("case {i}: no frames"));
            assert_eq!(anim.rgba.len(), 2, "case {i}");
            assert_ne!(anim.rgba[0], anim.rgba[1], "case {i}");
            if i == 0 {
                assert_eq!((got.width, got.height, got.rgba.len()), (640, 360, 640 * 360 * 4), "the still stays full size");
            }
        }
    }

    #[tokio::test]
    async fn animated_auto_original_overrides_static_thumbnail() {
        let scope = RoomScope { account_id: AccountId::new(987621), room_id: RoomId::new("!animation:fixture.invalid") };
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(scope.clone()).unwrap();
        for (i, original) in [include_bytes!("../tests/fixtures/two-frame.webp").as_slice(), include_bytes!("../tests/fixtures/two-frame-apng.png").as_slice()].into_iter().enumerate() {
            let event = EventId::new(format!("$animated{i}:fixture.invalid"));
            let mut cache = MediaCache::new(1024 * 1024);
            let mut thumb = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgba8(2, 2).write_to(&mut thumb, image::ImageFormat::Png).unwrap();
            assert!(cache.insert(MediaKey { variant: MediaVariant::Thumbnail, scope: scope.clone(), event_id: event.clone() }, thumb.into_inner()));
            let before = cached_image(&mut cache, &tag, &event, false).await.unwrap().unwrap();
            assert_eq!(before.variant, MediaVariant::Thumbnail);
            assert!(before.preview.anim.is_none());
            assert!(crate::media::auto_put(&scope, &event, original.to_vec()));
            let result = cached_image(&mut cache, &tag, &event, false).await.unwrap().unwrap();
            assert_eq!(result.variant, MediaVariant::Original);
            assert_eq!(result.preview.anim.unwrap().rgba.len(), 2);
        }
        let event = EventId::new("$static:fixture.invalid");
        let mut cache = MediaCache::new(1024 * 1024);
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(2, 2).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        assert!(cache.insert(MediaKey { variant: MediaVariant::Thumbnail, scope: scope.clone(), event_id: event.clone() }, png.clone()));
        assert!(crate::media::auto_put(&scope, &event, png));
        let still = cached_image(&mut cache, &tag, &event, false).await.unwrap().unwrap();
        assert_eq!(still.variant, MediaVariant::Thumbnail);
        assert!(still.preview.anim.is_none());
        crate::media::auto_clear(scope.account_id);
    }
}

/// One prefetch in its own task, like a save; its progress and answer go to `done`.
fn spawn_prefetch(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    stop: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    done: &tokio::sync::mpsc::UnboundedSender<crate::media::MediaEvent>,
    tag: crate::RequestTag,
    event: matrix_domain::EventId,
    max_bytes: usize,
) {
    let (client, stop, done) = (client.clone(), stop.clone(), done.clone());
    tokio::spawn(async move {
        let fetch = crate::video_file::prefetch_attachment(&client, account, &tag, &event, max_bytes, |received, total| {
            let _ = done.send(crate::media::MediaEvent::Progress { tag: tag.clone(), event: event.clone(), received, total });
        });
        let keep = crate::media_cache::deliver_then_keep(&stop, fetch, async |result| {
            let _ = done.send(crate::media::MediaEvent::Prefetched { tag: tag.clone(), event: event.clone(), result });
        });
        keep.await;
    });
}

/// The next media command; a finished save is forwarded to the UI while waiting for it.
async fn next_media_command(
    stop: &std::sync::atomic::AtomicBool,
    requests: &mut crate::Receiver<crate::media::MediaCommand>,
    saved: &mut tokio::sync::mpsc::UnboundedReceiver<crate::media::MediaEvent>,
    results: &mut crate::Sender<crate::media::MediaEvent>,
) -> Option<crate::media::MediaCommand> {
    loop {
        tokio::select! {
            Some(done) = saved.recv() => {
                let _ = until_stopped(stop, results.send(done)).await;
            }
            command = shutdown_receive(stop, requests) => return command,
        }
    }
}

async fn shutdown_receive<T>(
    stop: &std::sync::atomic::AtomicBool,
    receiver: &mut crate::Receiver<T>,
) -> Option<T> {
    match until_stopped(stop, receiver.recv()).await {
        Some(value) => value,
        None => {
            receiver.close();
            receiver.recv().await
        }
    }
}

pub(crate) async fn until_stopped<F: std::future::Future>(
    stop: &std::sync::atomic::AtomicBool,
    work: F,
) -> Option<F::Output> {
    use std::{future::Future, task::Poll};
    let cancellation = async {
        while !stop.load(std::sync::atomic::Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    let mut work = std::pin::pin!(work);
    let mut cancellation = std::pin::pin!(cancellation);
    std::future::poll_fn(|cx| {
        if cancellation.as_mut().poll(cx).is_ready() {
            Poll::Ready(None)
        } else {
            work.as_mut().poll(cx).map(Some)
        }
    })
    .await
}

/// Rows per history page.
pub(crate) const PAGE: usize = 25;

/// One SDK `Timeline` per room the user opened: the SDK owns edits, reactions, redactions,
/// replies and decryption; the engine only translates its items to `HistoryEvent`.
// shortcut: timelines are never evicted before the account closes, upgrade when memory shows it.
#[derive(Clone, Default)]
pub(crate) struct Timelines(
    std::sync::Arc<tokio::sync::Mutex<std::collections::HashMap<TimelineKey, std::sync::Arc<matrix_sdk_ui::timeline::Timeline>>>>,
    pub(crate) crate::sending::VideoContext,
    pub(crate) crate::thread_counts::ThreadCounts,
    Watchers,
);

/// One task per room timeline that signals its changes; dropped with the set.
#[derive(Clone, Default)]
pub(crate) struct Watchers {
    changed: std::sync::Arc<tokio::sync::Notify>,
    tasks: std::sync::Arc<std::sync::Mutex<tokio::task::JoinSet<()>>>,
}

/// Peer markers of a small room some view has open. Reader circles are drawn there only, so the room list
/// never builds a `Timeline` (one per room held the first live round for seconds).
async fn open_receipts(timelines: &Timelines, room: &matrix_sdk::Room) -> Vec<crate::receipts::PublicReadReceipt> {
    if room.state() != RoomState::Joined || room.joined_members_count() > crate::receipts::MAX_RECEIPT_ROOM {
        return Vec::new();
    }
    let Some(timeline) = timelines.0.lock().await.get(&(room.room_id().to_owned(), None)).cloned() else {
        return Vec::new();
    };
    let own = room.own_user_id().to_string();
    crate::receipts::peer_receipts(&timeline, &own).await
}

/// A room's own timeline (no root) or one of its threads.
type TimelineKey = (matrix_sdk::ruma::OwnedRoomId, Option<matrix_sdk::ruma::OwnedEventId>);

impl Timelines {
    pub(crate) fn new(store: Option<&crate::persistence::AccountStore>) -> Self {
        Self(Default::default(), crate::sending::VideoContext::for_store(store), Default::default(), Default::default())
    }
    async fn open_rooms(&self) -> Vec<matrix_sdk::ruma::OwnedRoomId> {
        self.0.lock().await.keys().filter(|k| k.1.is_none()).map(|k| k.0.clone()).collect()
    }

    pub(crate) async fn clear(&self) {
        self.0.lock().await.clear();
        self.2.clear();
        // A subscription keeps the SDK timeline alive: stop them too.
        if let Ok(mut tasks) = self.3.tasks.lock() {
            tasks.abort_all();
        }
    }

    pub(crate) async fn get(
        &self,
        room: &matrix_sdk::Room,
    ) -> Result<std::sync::Arc<matrix_sdk_ui::timeline::Timeline>, crate::history::HistoryError>
    {
        self.focused(room, None).await
    }

    /// Where a queued message goes: the thread of a sticker answering one, else the room.
    pub(crate) async fn for_request(
        &self,
        room: &matrix_sdk::Room,
        request: &crate::sending::SendRequest,
    ) -> Result<std::sync::Arc<matrix_sdk_ui::timeline::Timeline>, crate::sending::SendError> {
        match request.sticker.as_ref().and_then(|s| s.thread.as_ref()) {
            Some(root) => {
                let root = matrix_sdk::ruma::EventId::parse(root.as_str()).map_err(|_| crate::sending::SendError::InvalidInput)?;
                self.thread(room, &root).await
            }
            None => self.get(room).await,
        }
        .map_err(|_| crate::sending::SendError::Unavailable)
    }

    /// The timeline item of `id`: in the room's own timeline (threaded replies are hidden there), else in one of its open threads.
    pub(crate) async fn item(&self, room: &matrix_sdk::Room, id: &matrix_sdk::ruma::EventId) -> Option<matrix_sdk_ui::timeline::EventTimelineItem> {
        if let Ok(main) = self.get(room).await
            && let Some(item) = main.item_by_event_id(id).await
        {
            return Some(item);
        }
        let threads: Vec<_> = self.0.lock().await.iter().filter(|(k, _)| k.1.is_some() && k.0 == room.room_id()).map(|(_, t)| t.clone()).collect();
        for thread in threads {
            if let Some(item) = thread.item_by_event_id(id).await {
                return Some(item);
            }
        }
        None
    }

    /// The timeline of one thread (same cache and same SDK `Timeline` type as the room's).
    pub(crate) async fn thread(
        &self,
        room: &matrix_sdk::Room,
        root: &matrix_sdk::ruma::EventId,
    ) -> Result<std::sync::Arc<matrix_sdk_ui::timeline::Timeline>, crate::history::HistoryError>
    {
        self.focused(room, Some(root.to_owned())).await
    }

    async fn focused(
        &self,
        room: &matrix_sdk::Room,
        root: Option<matrix_sdk::ruma::OwnedEventId>,
    ) -> Result<std::sync::Arc<matrix_sdk_ui::timeline::Timeline>, crate::history::HistoryError>
    {
        use matrix_sdk_ui::timeline::{RoomExt, TimelineFocus};
        let mut all = self.0.lock().await;
        let key = (room.room_id().to_owned(), root.clone());
        if let Some(timeline) = all.get(&key) {
            return Ok(timeline.clone());
        }
        let builder = room.timeline_builder();
        let builder = match root {
            Some(root_event_id) => builder.with_focus(TimelineFocus::Thread { thread_id: root_event_id }),
            // Replies live in the thread panel only; the root stays with its summary.
            None => builder.with_focus(TimelineFocus::Live { hide_threaded_events: true }),
        };
        let timeline = std::sync::Arc::new(
            builder
                .build()
                .await
                .map_err(|_| crate::history::HistoryError::Unavailable)?,
        );
        if key.1.is_none() {
            let (_, changes) = timeline.subscribe().await;
            let changed = self.3.changed.clone();
            if let Ok(mut tasks) = self.3.tasks.lock() {
                tasks.spawn(async move {
                    let mut changes = std::pin::pin!(changes);
                    loop {
                        changed.notify_one();
                        if futures_util::StreamExt::next(&mut changes).await.is_none() {
                            break;
                        }
                    }
                });
            }
        }
        all.insert(key, timeline.clone());
        Ok(timeline)
    }
}

/// What a `Timeline` holds now, oldest first: rows, live reaction counts, and whether the
/// start of the room was reached (the SDK adds a virtual start item then).
pub(crate) struct Loaded {
    pub(crate) rows: Vec<crate::history::HistoryEvent>,
    pub(crate) reactions: Vec<crate::history::ReactionCount>,
    pub(crate) at_start: bool,
    /// Own messages the server has no ID for yet (queued, being sent, or failed), oldest first.
    pub(crate) local: Vec<crate::history::LocalEcho>,
}

async fn thread_info(
    room: &matrix_sdk::Room,
    content: &matrix_sdk_ui::timeline::MsgLikeContent,
    senders: &mut Senders,
) -> Option<crate::history::ThreadInfo> {
    use matrix_sdk_ui::timeline::TimelineDetails;
    let summary = content.thread_summary.as_ref()?;
    let latest_sender = match &summary.latest_event {
        TimelineDetails::Ready(e) => Some(sender_of(room, &e.sender, senders).await),
        _ => None,
    };
    // The SDK's number can be low: `annotate_unread` and `ThreadCounts` give the true one.
    Some(crate::history::ThreadInfo { num_replies: None, latest_sender, unread: 0, mentions: 0 })
}

/// The rows of `loaded`, for the disposable-server tests in `tests/`.
#[doc(hidden)]
pub async fn rows_for_test(room: &matrix_sdk::Room, timeline: &std::sync::Arc<matrix_sdk_ui::timeline::Timeline>) -> Vec<crate::history::HistoryEvent> {
    loaded(room, timeline).await.rows
}

/// One line for an undecryptable row; the cause (public variant fields only) picks between
/// «keys may still arrive» and «will never be recoverable». Never includes message content.
fn utd_text(message: &matrix_sdk_ui::timeline::EncryptedMessage) -> &'static str {
    match message {
        matrix_sdk_ui::timeline::EncryptedMessage::MegolmV1AesSha2 { cause, .. } => utd_cause_text(*cause),
        _ => UTD_DEFAULT,
    }
}
const UTD_DEFAULT: &str = "Cifrato · chiavi non disponibili";
fn utd_cause_text(cause: matrix_sdk_crypto::types::events::UtdCause) -> &'static str {
    use matrix_sdk_crypto::types::events::UtdCause::*;
    match cause {
        HistoricalMessageAndDeviceIsUnverified => "Cifrato · chiavi non ancora arrivate o recuperabili",
        SentBeforeWeJoined | HistoricalMessageAndBackupIsDisabled => "Cifrato · inviato prima della tua verifica, non recuperabile",
        _ => UTD_DEFAULT,
    }
}

/// The members one `loaded` has already read: a big room repeats the same few senders on every row.
type Senders = std::collections::HashMap<String, crate::history::HistorySender>;

async fn sender_of(room: &matrix_sdk::Room, id: &matrix_sdk::ruma::UserId, senders: &mut Senders) -> crate::history::HistorySender {
    if let Some(known) = senders.get(id.as_str()) {
        return known.clone();
    }
    let found = history_sender(room, id).await;
    senders.insert(id.to_string(), found.clone());
    found
}

/// The reactions of one message with the names of who reacted.
async fn reactions_of(
    room: &matrix_sdk::Room,
    reactions: &matrix_sdk_ui::timeline::ReactionsByKeyBySender,
    senders: &mut Senders,
) -> Vec<crate::history::Reaction> {
    use matrix_sdk_ui::timeline::EventSendState;
    let groups = reactions
        .iter()
        .map(|(key, by)| {
            let who = by
                .iter()
                .map(|(user, info)| (user.to_string(), info.send_state.as_ref().is_some_and(|s| !matches!(s, EventSendState::Sent { .. }))))
                .collect();
            (key.clone(), who)
        })
        .collect();
    let mut all = crate::history::aggregate_reactions(groups, room.own_user_id().as_str());
    for sender in all.iter_mut().flat_map(|r| r.senders.iter_mut()) {
        if let Ok(user) = matrix_sdk::ruma::UserId::parse(sender.user_id.as_str()) {
            sender.name = sender_of(room, &user, senders).await.name;
        }
    }
    all
}

/// Translate the items. Never downloads: media rows keep only the sources of the event.
pub(crate) async fn loaded(room: &matrix_sdk::Room, timeline: &std::sync::Arc<matrix_sdk_ui::timeline::Timeline>) -> Loaded {
    use crate::history::{HistoryEvent, ReactionCount};
    use matrix_sdk_ui::timeline::{EventSendState, MsgLikeKind, VirtualTimelineItem};
    let mut out = Loaded {
        rows: Vec::new(),
        reactions: Vec::new(),
        at_start: false,
        local: Vec::new(),
    };
    let items = timeline.items().await;
    let mut senders = Senders::new();
    // Only the newest call notification can still be the call that is on.
    let latest_call = items.iter().rev().filter_map(|i| i.as_event()).find(|e| matches!(e.content(), matrix_sdk_ui::timeline::TimelineItemContent::RtcNotification { .. })).and_then(|e| e.event_id().map(ToOwned::to_owned));
    let rings: Vec<u64> = items.iter().filter_map(|i| i.as_event()).filter(|e| matches!(e.content(), matrix_sdk_ui::timeline::TimelineItemContent::RtcNotification { .. })).map(|e| e.timestamp().0.into()).collect();
    let steps = if rings.is_empty() { Vec::new() } else { call_steps(room).await };
    // The originals of replies that are already loaded (what a click on the quote scrolls to).
    let by_id: std::collections::HashMap<&str, &matrix_sdk_ui::timeline::EventTimelineItem> =
        items.iter().filter_map(|i| i.as_event()).filter_map(|e| Some((e.event_id()?.as_str(), e))).collect();
    for item in items.iter() {
        if let Some(VirtualTimelineItem::TimelineStart) = item.as_virtual() {
            out.at_start = true;
        }
        let Some(event) = item.as_event() else {
            continue;
        };
        // A local echo the server has not answered yet has no event ID: it is shown now under the queue's transaction ID.
        let unsent = event.event_id().is_none().then(|| event.transaction_id().map(ToOwned::to_owned)).flatten();
        let placeholder = unsent.as_ref().and_then(|txn| matrix_sdk::ruma::EventId::parse(format!("${txn}")).ok());
        let Some(id) = event.event_id().or(placeholder.as_deref()) else {
            continue;
        };
        let Some(content) = event.content().as_msglike() else {
            // Membership, profile and room-state items: shown as status rows, never as bubbles.
            if let Some(row) = status_row(room, event, id, latest_call.as_deref() == Some(id), (&rings, &steps), &mut senders).await {
                out.rows.push(row);
            }
            continue;
        };
        let (mut video, mut audio, mut styles, mut attachment_name, mut attachment_size) = (None, None, Vec::new(), None, None);
        let mut mentions = Vec::new();
        let mut poll = None;
        let mut location = None;
        let mut media = None;
        // The sender's own content: the typed one has lost the forward mark and its true text.
        let own = matches!(content.kind, MsgLikeKind::Message(_) | MsgLikeKind::Sticker(_)).then(|| own_content(event)).flatten();
        // The mark counts on the content the message shows now: after an edit, the edit's.
        let marked = own.as_ref().and_then(|o| current_content(o, edit_content(event).as_ref(), matches!(&content.kind, MsgLikeKind::Message(m) if m.is_edited())));
        let marked = marked.as_ref();
        let forwarded = marked.is_some_and(crate::forward::is_forwarded);
        let body = match &content.kind {
            MsgLikeKind::Message(message) => {
                let shown = marked.and_then(|m| match event.original_json() {
                    Some(_) => crate::forward::shown_message(m),
                    None => crate::forward::shown(m).and_then(|s| with_text(message.msgtype(), &s)),
                });
                let msgtype = shown.as_ref().unwrap_or(message.msgtype());
                attachment_name = match msgtype {
                    MessageType::Image(m) => Some(crate::history::proposed_name(m.filename())),
                    MessageType::Video(m) => Some(crate::history::proposed_name(m.filename())),
                    MessageType::Audio(m) => Some(crate::history::proposed_name(m.filename())),
                    MessageType::File(m) => Some(crate::history::proposed_name(m.filename())),
                    _ => None,
                };
                attachment_size = match msgtype {
                    MessageType::Image(m) => m.info.as_deref().and_then(|i| i.size),
                    MessageType::Video(m) => m.info.as_deref().and_then(|i| i.size),
                    MessageType::Audio(m) => m.info.as_deref().and_then(|i| i.size),
                    MessageType::File(m) => m.info.as_deref().and_then(|i| i.size),
                    _ => None,
                }
                .map(u64::from);
                video = match msgtype {
                    MessageType::Video(v) => Some(video_info(v)),
                    _ => None,
                };
                // The waveform is what the sender attached; a decode fills it in when it sent none.
                audio = match msgtype {
                    MessageType::Audio(a) => Some(audio_info(a)),
                    _ => None,
                };
                let at_room = message.mentions().is_some_and(|m| m.room);
                media = media_of(msgtype).map(|m| as_gif(m, marked)).map(|mut m| {
                    m.album = own.as_ref().and_then(crate::sending::Album::from_content)
                        .or_else(|| event.transaction_id().and_then(|t| crate::sending::sent_album(t.as_str())));
                    m
                });
                // A GIF has no player, length or play badge.
                if media.as_ref().is_some_and(|m| m.kind == crate::history::MediaKind::Image) {
                    video = None;
                }
                let (body, spans, pills) = if media.is_some() {
                    caption_rich(room, msgtype, at_room).await
                } else {
                    message_rich(room, msgtype, at_room).await
                };
                (styles, mentions) = (spans, pills);
                // A location that parses is drawn as a map: its body is only the place's name. One that does not keeps the body as text.
                match msgtype {
                    MessageType::Location(l) => match place(&l.geo_uri, &l.body) {
                        Some((fix, name)) => {
                            location = Some(fix);
                            name
                        }
                        None if l.body.trim().is_empty() => body,
                        None => l.body.clone(),
                    },
                    _ => body,
                }
            }
            // Shown as an inline image; the alt text stays in the accessible label, never as caption.
            MsgLikeKind::Sticker(sticker) => {
                use matrix_sdk::ruma::events::sticker::StickerMediaSource;
                let content = sticker.content();
                let animated = crate::history::sticker_can_animate(content.info.mimetype.as_deref());
                let url = match &content.source {
                    StickerMediaSource::Plain(uri) => Some(uri.to_string()),
                    StickerMediaSource::Encrypted(file) => Some(file.url.to_string()),
                    _ => None,
                };
                let number = |n: Option<matrix_sdk::ruma::UInt>| n.and_then(|n| u32::try_from(u64::from(n)).ok());
                let shortcode = crate::stickers::shortcode_from(&content.body);
                let own = url.map(|url| crate::stickers::Sticker { body: shortcode.clone(), shortcode, url, mimetype: content.info.mimetype.clone(), width: number(content.info.width), height: number(content.info.height), size: number(content.info.size) });
                media = Some(crate::history::Media { kind: crate::history::MediaKind::Image, label: "Sticker".into(), animated, encrypted: false, dims: None, album: None, thumb: None, sticker: own });
                String::new()
            }
            MsgLikeKind::Poll(state) => {
                let built = poll_from_results(&state.results(), room.own_user_id().as_str(), event.is_own());
                let question = built.question.clone();
                poll = Some(built);
                question
            }
            MsgLikeKind::Redacted => "[Messaggio eliminato]".into(),
            // A UTD stays a real row with server identity, never ciphertext or silence.
            MsgLikeKind::UnableToDecrypt(message) => utd_text(message).into(),
            _ => continue,
        };
        out.reactions.extend(
            event
                .reactions()
                .iter()
                .map(|(key, senders)| ReactionCount {
                    target: matrix_domain::EventId::new(id.as_str()),
                    key: key.clone(),
                    count: senders.len(),
                }),
        );
        let reactions = reactions_of(room, event.reactions(), &mut senders).await;
        let row = HistoryEvent {
            event_id: matrix_domain::EventId::new(id.as_str()),
            body,
            outgoing: event.is_own(),
            redacted: matches!(content.kind, MsgLikeKind::Redacted),
            timestamp_ms: event.timestamp().0.into(),
            sender: sender_of(room, event.sender(), &mut senders).await,
            video,
            audio,
            media,
            styles,
            mentions,
            highlighted: event.is_highlighted(),
            thread: thread_info(room, content, &mut senders).await,
            thread_root: content.thread_root.as_ref().map(|r| matrix_domain::EventId::new(r.as_str())),
            reply_to: match &content.in_reply_to {
                Some(r) => Some(reply_ref(room, timeline, r, by_id.get(r.event_id.as_str()).copied(), &mut senders).await),
                None => None,
            },
            status: false,
            status_row: None,
            reactions, utd: matches!(content.kind, MsgLikeKind::UnableToDecrypt(_)),
            attachment_name,
            attachment_size,
            poll,
            forwarded,
            location,
        };
        match unsent {
            Some(txn) => out.local.push(crate::history::LocalEcho {
                transaction_id: matrix_domain::TransactionId::new(txn.as_str()),
                failed: matches!(event.send_state(), Some(EventSendState::SendingFailed { .. })),
                event: row,
            }),
            None => out.rows.push(row),
        }
    }
    out
}

fn raw_content(raw: &matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::AnySyncTimelineEvent>) -> Option<serde_json::Value> {
    raw.get_field("content").ok().flatten()
}

/// The sender's own content of a timeline item (the typed one has lost the forward mark). A local echo has no raw JSON: a
/// forward this run queued is remembered by its transaction id.
pub(crate) fn own_content(event: &matrix_sdk_ui::timeline::EventTimelineItem) -> Option<serde_json::Value> {
    match event.original_json() {
        Some(raw) => raw_content(raw),
        None => event.transaction_id().and_then(|t| crate::forward::queued_content(t.as_str())),
    }
}

/// The content of the latest edit of a timeline item.
pub(crate) fn edit_content(event: &matrix_sdk_ui::timeline::EventTimelineItem) -> Option<serde_json::Value> {
    event.latest_edit_json().and_then(raw_content)
}

/// The content a message shows now (see `forward::current`). `None` when it was edited here and the edit has no JSON yet
/// (a local echo of an edit): the typed content is the new text and carries no mark, so the message is attributed anew.
pub(crate) fn current_content(own: &serde_json::Value, edit: Option<&serde_json::Value>, edited: bool) -> Option<serde_json::Value> {
    (edit.is_some() || !edited).then(|| crate::forward::current(own, edit).clone())
}

/// The true text of a forwarded message (`None` when it is not forwarded: the typed body is the text).
pub(crate) fn shown_text(own: &serde_json::Value, edit: Option<&serde_json::Value>, edited: bool) -> Option<String> {
    let shown = crate::forward::shown(&current_content(own, edit, edited)?)?;
    shown.get("body").and_then(serde_json::Value::as_str).map(str::to_owned)
}

/// The content of an event the event cache holds (never asks the server: this runs on every read of the timeline).
async fn cached_content(room: &matrix_sdk::Room, id: &matrix_sdk::ruma::EventId) -> Option<serde_json::Value> {
    let (cache, _drop) = room.client().event_cache()?.room(room.room_id()).await.ok()?;
    raw_content(cache.find_event(id).await.ok()??.raw())
}

/// What the original of a reply or of a thread shows when it is a forwarded message: its true text on its own attachment.
/// `fetched`: the text of a forwarded original the quote fetched itself. An edited original has no mark of its own to read.
pub(crate) async fn forwarded_text(
    room: &matrix_sdk::Room,
    id: &matrix_sdk::ruma::EventId,
    in_timeline: Option<&matrix_sdk_ui::timeline::EventTimelineItem>,
    typed: &matrix_sdk_ui::timeline::Message,
    fetched: Option<&serde_json::Value>,
) -> Option<MessageType> {
    let shown = match (in_timeline, fetched) {
        (Some(item), _) => crate::forward::shown(&current_content(&own_content(item)?, edit_content(item).as_ref(), typed.is_edited())?),
        (None, _) if typed.is_edited() => None,
        (None, Some(shown)) => Some(shown.clone()),
        (None, None) => crate::forward::shown(&cached_content(room, id).await?),
    }?;
    with_text(typed.msgtype(), &shown)
}

/// `msgtype` with the text of `shown` (body and HTML): a local echo has the right attachment but the fallback as text.
fn with_text(msgtype: &MessageType, shown: &serde_json::Value) -> Option<MessageType> {
    let mut content = serde_json::to_value(matrix_sdk::ruma::events::room::message::RoomMessageEventContent::new(msgtype.clone())).ok()?;
    let map = content.as_object_mut()?;
    for key in ["body", "format", "formatted_body"] {
        map.remove(key);
        if let Some(v) = shown.get(key) {
            map.insert(key.into(), v.clone());
        }
    }
    serde_json::from_value::<matrix_sdk::ruma::events::room::message::RoomMessageEventContent>(content).ok().map(|c| c.msgtype)
}

/// Originals of replies: asked (since), fetched, or failed (since).
enum ReplyFetch {
    Asked(std::time::Instant),
    /// The quoted event, the text it shows when it is a forwarded message, and since when it is undecryptable (retried later).
    Done(std::sync::Arc<matrix_sdk_ui::timeline::EmbeddedEvent>, Option<serde_json::Value>, Option<std::time::Instant>),
    Failed(std::time::Instant),
}
/// By (own user, room, original): accounts and homeservers do not share what they saw or failed to see.
type ReplyKey = (matrix_sdk::ruma::OwnedUserId, matrix_sdk::ruma::OwnedRoomId, matrix_sdk::ruma::OwnedEventId);
// shortcut: a fetched original is kept until restart (an edit of it shows after that); upgrade with a size cap if memory matters.
static REPLY_FETCHED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<ReplyKey, ReplyFetch>>> = std::sync::LazyLock::new(Default::default);
use crate::history::REPLY_FETCH_TIMEOUT;

/// The quote of reply `r`: the original from the timeline's own items, else the SDK detail, else the
/// SDK's single-event fetch (`Room::load_or_fetch_event`) in the background, with a timeout (the next read shows the result).
/// The timeline's own `fetch_details_for_event` is not used: it leaves the detail «pending» for ever when the request fails or hangs.
async fn reply_ref(
    room: &matrix_sdk::room::Room,
    timeline: &std::sync::Arc<matrix_sdk_ui::timeline::Timeline>,
    r: &matrix_sdk_ui::timeline::InReplyToDetails,
    in_timeline: Option<&matrix_sdk_ui::timeline::EventTimelineItem>,
    senders: &mut Senders,
) -> crate::history::ReplyRef {
    use crate::history::{ReplyDetail, ReplyEntry, ReplySource, ReplyState};
    use matrix_sdk_ui::timeline::{EmbeddedEvent, MsgLikeKind, TimelineDetails};
    let key: ReplyKey = (room.own_user_id().to_owned(), room.room_id().to_owned(), r.event_id.clone());
    let (detail, asked, refetch, cached) = match (&r.event, REPLY_FETCHED.lock().unwrap().get(&key)) {
        (TimelineDetails::Ready(_), _) => (ReplyDetail::Ready, None, false, None),
        (_, found) => {
            let entry = found.map(|f| match f {
                ReplyFetch::Asked(t) => ReplyEntry::Asked(t.elapsed()),
                ReplyFetch::Done(_, _, u) => ReplyEntry::Done { undecrypted: u.map(|t| t.elapsed()) },
                ReplyFetch::Failed(t) => ReplyEntry::Failed(t.elapsed()),
            });
            let (d, a, re) = crate::history::reply_entry_view(entry);
            let cached = match found {
                Some(ReplyFetch::Done(e, shown, _)) => Some((e.clone(), shown.clone())),
                _ => None,
            };
            (d, a, re, cached)
        }
    };
    let (source, fetch) = crate::history::reply_plan(detail, in_timeline.is_some(), asked);
    if (fetch || refetch) && in_timeline.is_none() {
        // A retry keeps what is shown (failure, or the undecryptable original) and only restarts its clock; the first request is «asked».
        let mut cache = REPLY_FETCHED.lock().unwrap();
        let now = std::time::Instant::now();
        match cache.get_mut(&key) {
            Some(ReplyFetch::Done(_, _, u)) => *u = Some(now),
            Some(f) => *f = ReplyFetch::Failed(now),
            None => {
                cache.insert(key.clone(), ReplyFetch::Asked(now));
            }
        }
        drop(cache);
        let (room, timeline, target) = (room.clone(), timeline.clone(), r.event_id.clone());
        tokio::spawn(async move {
            let got = tokio::time::timeout(REPLY_FETCH_TIMEOUT, async {
                let event = room.load_or_fetch_event(&target, None).await.ok()?;
                let shown = raw_content(event.raw()).and_then(|c| crate::forward::shown(&c));
                Some((timeline.make_replied_to(event).await.ok().flatten()?, shown))
            })
            .await;
            let mut cache = REPLY_FETCHED.lock().unwrap();
            match got {
                Ok(Some((e, shown))) => {
                    let undecrypted = matches!(e.content.as_msglike().map(|m| &m.kind), Some(MsgLikeKind::UnableToDecrypt(_))).then(std::time::Instant::now);
                    cache.insert(key, ReplyFetch::Done(std::sync::Arc::new(e), shown, undecrypted));
                }
                // A failed retry leaves a shown original as it is.
                _ if matches!(cache.get(&key), Some(ReplyFetch::Done(..))) => {}
                _ => {
                    cache.insert(key, ReplyFetch::Failed(std::time::Instant::now()));
                }
            }
        });
    }
    let own;
    let orig: Option<&EmbeddedEvent> = match (source, &r.event) {
        (ReplySource::Timeline, _) => {
            own = EmbeddedEvent::from_timeline_item(in_timeline.expect("planned from the timeline"));
            Some(&own)
        }
        (ReplySource::Detail, TimelineDetails::Ready(e)) => Some(e),
        (ReplySource::Detail, _) => cached.as_ref().map(|(e, _)| &**e),
        _ => None,
    };
    let mut state = match source {
        ReplySource::Loading => ReplyState::Loading,
        _ => ReplyState::Unavailable,
    };
    let (mut author, mut preview, mut placeholder) = (None, None, false);
    if let Some(orig) = orig {
        let text = match orig.content.as_msglike().map(|m| &m.kind) {
            Some(MsgLikeKind::Message(m)) => {
                let forwarded = forwarded_text(room, &r.event_id, in_timeline, m, cached.as_ref().and_then(|(_, s)| s.as_ref())).await;
                let msgtype = forwarded.as_ref().unwrap_or(m.msgtype());
                let media = media_of(msgtype);
                let body = if media.is_some() { caption_rich(room, msgtype, false).await.0 } else { message_rich(room, msgtype, false).await.0 };
                placeholder = media.is_some() && body.trim().is_empty();
                Some(crate::history::quote_preview(&body, media.as_ref(), 80))
            }
            Some(MsgLikeKind::Sticker(_)) => {
                placeholder = true;
                Some("Sticker".to_owned())
            }
            Some(MsgLikeKind::Poll(p)) => Some(crate::history::quote_preview(&p.results().question, None, 80)),
            Some(MsgLikeKind::Redacted) => {
                state = ReplyState::Deleted;
                None
            }
            Some(MsgLikeKind::UnableToDecrypt(_)) => {
                state = ReplyState::Encrypted;
                None
            }
            _ => None,
        };
        if text.is_some() {
            let s = sender_of(room, &orig.sender, senders).await;
            author = Some(s.name.unwrap_or(s.id));
            preview = text.filter(|t| !t.is_empty());
            state = ReplyState::Resolved;
        }
    }
    crate::history::ReplyRef { event_id: matrix_domain::EventId::new(r.event_id.as_str()), author, preview, placeholder, state }
}

/// The SDK result (already counted: last vote wins, votes after the end ignored) as a domain `Poll`.
fn poll_from_results(r: &matrix_sdk_ui::timeline::PollResult, own_user: &str, is_own_event: bool) -> matrix_domain::Poll {
    use matrix_sdk::ruma::events::poll::start::PollKind;
    poll_from_parts(
        &r.question,
        r.kind == PollKind::Disclosed,
        r.max_selections,
        r.answers.iter().map(|a| (a.id.as_str(), a.text.as_str())),
        &r.votes,
        r.end_time.is_some(),
        own_user,
        is_own_event,
    )
}

// Split from `poll_from_results` because the SDK's `PollResultAnswer` cannot be named in a test.
#[allow(clippy::too_many_arguments)]
pub(crate) fn poll_from_parts<'a>(
    question: &str,
    disclosed: bool,
    max_selections: u64,
    answers: impl Iterator<Item = (&'a str, &'a str)>,
    votes: &std::collections::HashMap<String, Vec<matrix_sdk::ruma::OwnedUserId>>,
    ended: bool,
    own_user: &str,
    is_own_event: bool,
) -> matrix_domain::Poll {
    let mut voters = std::collections::HashSet::new();
    let answers: Vec<_> = answers
        .map(|(id, text)| {
            let who = votes.get(id).map(Vec::as_slice).unwrap_or_default();
            voters.extend(who.iter().map(|u| u.as_str()));
            matrix_domain::PollAnswer {
                id: id.to_owned(),
                text: text.to_owned(),
                votes: who.len() as u32,
                own: who.iter().any(|u| u.as_str() == own_user),
                voted_by: { let mut by: Vec<String> = who.iter().map(ToString::to_string).collect(); by.sort(); by },
            }
        })
        .collect();
    // 0 on the wire would make the poll unvotable.
    let max_selections = max_selections.clamp(1, u32::MAX.into()) as u32;
    matrix_domain::Poll {
        question: question.to_owned(),
        answers,
        max_selections,
        multiple: max_selections > 1,
        disclosed,
        ended,
        voters: voters.len() as u32,
        can_end: is_own_event && !ended,
    }
}

/// What a membership item says. `M::None` is an event that changes nothing visible (a leave→leave,
/// or a member already in resending its join with other fields): only a leave is worded, a join
/// would be a false «joined» row. A first join without `prev_content` is already `M::Joined`.
fn member_status(
    change: matrix_sdk_ui::timeline::MembershipChange,
    membership: Option<&matrix_sdk::ruma::events::room::member::MembershipState>,
    sender_is_subject: bool,
) -> Option<crate::status_line::Status> {
    use crate::status_line::Status;
    use matrix_sdk::ruma::events::room::member::MembershipState as S;
    use matrix_sdk_ui::timeline::MembershipChange as M;
    Some(match change {
        M::Joined | M::InvitationAccepted => Status::Joined,
        M::Left => Status::Left,
        M::None if membership == Some(&S::Leave) => crate::status_line::unclassified_leave(sender_is_subject),
        M::Banned | M::KickedAndBanned => Status::Banned,
        M::Unbanned => Status::Unbanned,
        M::Kicked => Status::Kicked,
        M::Invited => Status::Invited,
        M::InvitationRejected => Status::InvitationRejected,
        M::InvitationRevoked => Status::InvitationRevoked,
        _ => return None,
    })
}

/// A status row from a membership, profile or room-state item; `None` for kinds we do not word
/// (unknown or hidden state stays out of the timeline).
async fn status_row(
    room: &matrix_sdk::Room,
    event: &matrix_sdk_ui::timeline::EventTimelineItem,
    id: &matrix_sdk::ruma::EventId,
    latest_call: bool,
    (rings, steps): (&[u64], &[crate::status_line::CallStep]),
    senders: &mut Senders,
) -> Option<crate::history::HistoryEvent> {
    use crate::status_line::{Status, StatusRow};
    use matrix_sdk::ruma::events::StateEventContentChange::Original;
    use matrix_sdk_ui::timeline::{AnyOtherStateEventContentChange as State, TimelineItemContent as C};
    let actor = sender_of(room, event.sender(), senders).await;
    let label = |s: &crate::history::HistorySender| crate::status_line::display_label(s.name.as_deref(), &s.id);
    // `shown` is the person whose avatar leads the row; `subject` is who the sentence is about.
    let mut reason = None;
    let (status, shown, subject) = match event.content() {
        C::MembershipChange(change) => {
            let membership = match change.content() {
                Original { content, .. } => Some(&content.membership),
                _ => None,
            };
            let status = member_status(change.change()?, membership, event.sender() == change.user_id())?;
            let mut who = sender_of(room, change.user_id(), senders).await;
            who.name = who.name.or_else(|| change.display_name());
            let name = label(&who);
            reason = match change.content() {
                Original { content, .. } => content.reason.clone(),
                _ => None,
            };
            (status, who, name)
        }
        C::ProfileChange(change) => {
            let who = sender_of(room, change.user_id(), senders).await;
            let status = match (change.displayname_change(), change.avatar_url_change()) {
                (Some(name), _) => Status::DisplayName { old: name.old.clone(), new: name.new.clone() },
                (None, Some(_)) => Status::MemberAvatar,
                (None, None) => return None,
            };
            let name = label(&who);
            (status, who, name)
        }
        C::OtherState(state) => {
            let status = match state.content() {
                State::RoomCreate(Original { .. }) if room.is_direct().await.unwrap_or(false) => Status::CreatedDirect,
                State::RoomCreate(Original { .. }) => Status::Created,
                State::RoomName(Original { content, .. }) => Status::RoomName(content.name.clone()),
                State::RoomTopic(Original { content, .. }) => Status::RoomTopic(if content.topic.is_empty() {
                    String::new()
                } else {
                    crate::rich_text::topic(&content.topic, content.topic_block.text.find_html()).text.replace('\n', " ")
                }),
                State::RoomAvatar(Original { .. }) => Status::RoomAvatar,
                _ => return None,
            };
            let name = label(&actor);
            (status, actor.clone(), name)
        }
        C::RtcNotification { active_call_info, declined_by, .. } => {
            let own = room.own_user_id();
            let mine = event.sender() == own;
            // The SDK's `active_call_info` sees only the state memberships (`m.call.member`); our calls and Element
            // Call with sticky events join with `m.rtc.member`, which only the SDK's sticky map holds.
            let live = latest_call
                && (active_call_info.is_some() || crate::call::running(room, mine).await);
            let rang: u64 = event.timestamp().0.into();
            let next = rings.iter().copied().filter(|at| *at > rang).min();
            let declined = declined_by.iter().any(|who| who != event.sender());
            let end = crate::status_line::call_end(event.sender().as_str(), rang, next, declined, steps);
            (Status::Call { mine, live, end }, actor.clone(), label(&actor))
        }
        _ => return None,
    };
    // An invitation for you needs attention: `highlighted` keeps it out of the «hide status rows» filter.
    // A call always stays too: its row is where it is answered.
    let for_me = matches!(status, Status::Call { .. }) || matches!(status, Status::Invited) && shown.id == room.own_user_id().as_str();
    Some(crate::history::HistoryEvent {
        forwarded: false,
        poll: None, location: None,
        event_id: matrix_domain::EventId::new(id.as_str()),
        body: String::new(),
        outgoing: false,
        redacted: false,
        timestamp_ms: event.timestamp().0.into(),
        sender: shown,
        video: None,
        audio: None,
        media: None,
        styles: Vec::new(),
        mentions: Vec::new(),
        highlighted: for_me,
        thread: None,
        thread_root: None,
        reply_to: None,
        status: true,
        status_row: Some(StatusRow { status, actor: label(&actor), subject, reason }),
        reactions: Vec::new(), utd: false,
        attachment_name: None,
        attachment_size: None,
    })
}

/// The call memberships among the events the room holds, in time order: the sticky `m.rtc.member` of
/// Element Call and ours, and the older state events. The timeline lists neither.
async fn call_steps(room: &matrix_sdk::Room) -> Vec<crate::status_line::CallStep> {
    let Some(Ok((cache, _drop_handles))) = (match room.client().event_cache() {
        Some(events) => Some(events.room(room.room_id()).await),
        None => None,
    }) else {
        return Vec::new();
    };
    let Ok(events) = cache.events().await else { return Vec::new() };
    let mut steps: Vec<_> = events
        .iter()
        .filter_map(|e| {
            let raw = e.raw();
            let field = |name| raw.get_field::<String>(name).ok().flatten();
            let kind = field("type")?;
            let legacy = kind == "org.matrix.msc3401.call.member";
            if !legacy && !matches!(kind.as_str(), "m.rtc.member" | "org.matrix.msc4143.rtc.member") {
                return None;
            }
            let content = raw.get_field::<serde_json::Value>("content").ok().flatten()?;
            let (member, join) = if legacy {
                (field("state_key")?, content.as_object().is_some_and(|c| !c.is_empty()))
            } else {
                (content["member"]["id"].as_str()?.to_owned(), content["member"]["membership"] == "join")
            };
            let at_ms = raw.get_field::<u64>("origin_server_ts").ok().flatten()?;
            Some(crate::status_line::CallStep { sender: field("sender")?, member, join, failed: crate::call::never_connected(&content), at_ms })
        })
        .collect();
    steps.sort_by_key(|s| s.at_ms);
    steps
}

/// The oldest event the room's cache holds that the room's own timeline lists (no thread reply, edit or reaction).
async fn oldest_shown(room: &matrix_sdk::Room) -> Option<matrix_sdk::ruma::OwnedEventId> {
    let (cache, _drop_handles) = room.client().event_cache()?.room(room.room_id()).await.ok()?;
    let events = cache.events().await.ok()?;
    events.iter().find(|e| {
        let raw = e.raw();
        let kind = raw.get_field::<String>("type").ok().flatten();
        let related = raw.get_field::<serde_json::Value>("content").ok().flatten().is_some_and(|c| !c["m.relates_to"]["rel_type"].is_null());
        !related && (matches!(kind.as_deref(), Some("m.room.message" | "m.room.encrypted" | "m.sticker" | "org.matrix.msc3381.poll.start" | "org.matrix.msc4075.rtc.notification" | "m.rtc.notification")) || raw.get_field::<String>("state_key").ok().flatten().is_some())
    })?.event_id().map(ToOwned::to_owned)
}

/// One page back of `limit` events, waiting until the timeline shows them. Returns whether the start was reached.
async fn page_back(
    timeline: &matrix_sdk_ui::timeline::Timeline,
    limit: u16,
    thread: Option<&matrix_sdk::event_cache::ThreadEventCache>,
) -> Result<bool, ()> {
    let step_started = std::time::Instant::now();
    let items_before = timeline.items().await.len();
    // A thread timeline pages through its event cache, which is what `Timeline::paginate_backwards` does
    // for it; going there ourselves tells whether the page brought events (the timeline does not).
    let paged = match thread {
        Some(cache) => cache.pagination().run_backwards_once(limit).await.map(|o| (o.reached_start, !o.events.is_empty())).map_err(|_| ()),
        None => timeline.paginate_backwards(limit).await.map(|reached| (reached, true)).map_err(|_| ()),
    };
    tracing::info!("paginate_backwards source=network ms={} ok={}", step_started.elapsed().as_millis(), paged.is_ok());
    let (reached_start, added) = paged?;
    // The timeline applies the cache updates in its own task, and on the last page the SDK adds the start marker
    // before the events are in: wait for the events themselves. Returning early lost them and said "nothing older".
    // Ask by ID, never through `loaded`: that converts every row and, on this single-thread runtime, starved the
    // very task that applies the page.
    // shortcut: polling with a deadline, upgrade to the timeline's diff stream if it flickers.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    match thread {
        None => {
            if let Some(oldest) = oldest_shown(timeline.room()).await {
                while timeline.item_by_event_id(&oldest).await.is_none() && tokio::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
        // A thread has no marker: its count changes only when the events are in.
        Some(_) => {
            while added && timeline.items().await.len() == items_before && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }
    Ok(reached_start)
}

/// Grow the timeline backwards until at least `want` rows are loaded or the room starts.
/// Saved chunks come first, then the server; a failed server step still returns what the
/// saved chunks added.
pub(crate) async fn fill(
    room: &matrix_sdk::Room,
    timeline: &std::sync::Arc<matrix_sdk_ui::timeline::Timeline>,
    want: usize,
    thread: Option<&matrix_sdk::event_cache::ThreadEventCache>,
) -> (Loaded, Result<(), crate::history::HistoryError>) {
    // shortcut: at most 10 steps of one page for a long absence, then the newest part is shown. Pages that show
    // nothing (all thread replies) go on, to 200 steps: a page with no older row would read as "nothing older".
    let mut now = loaded(room, timeline).await;
    let had = now.rows.len();
    for step in 0..200 {
        if now.rows.len() >= want || now.at_start || (step >= 10 && now.rows.len() > had) {
            return (now, Ok(()));
        }
        let Ok(reached_start) = page_back(timeline, PAGE as u16, thread).await else {
            return (
                loaded(room, timeline).await,
                Err(crate::history::HistoryError::Transport),
            );
        };
        now = loaded(room, timeline).await;
        // The server has nothing older. A thread has no start marker of its own, so without this it paged on to the step
        // limit while the rows it wanted did not exist.
        if reached_start {
            break;
        }
    }
    (now, Ok(()))
}

/// The cursor is the event ID of the oldest row sent: a stable anchor for the scroll position,
/// still opaque to the UI. None once nothing older exists.
fn cursor(rows: &[crate::history::HistoryEvent], at_start: bool) -> Option<String> {
    rows.first()
        .filter(|_| !at_start)
        .map(|e| e.event_id.as_str().to_owned())
}

fn joined(
    client: &matrix_sdk::Client,
    tag: &crate::RequestTag,
    account_id: matrix_domain::AccountId,
) -> Result<matrix_sdk::Room, crate::history::HistoryError> {
    use crate::history::HistoryError;
    if tag.scope().account_id != account_id {
        return Err(HistoryError::WrongScope);
    }
    let id = matrix_sdk::ruma::RoomId::parse(tag.scope().room_id.as_str())
        .map_err(|_| HistoryError::WrongScope)?;
    client
        .get_room(&id)
        .filter(|r| r.state() == RoomState::Joined)
        .ok_or(HistoryError::Unavailable)
}

const SAVED_BUDGET: Duration = Duration::from_millis(300);

/// Saved messages of one room, as the room's Timeline holds them. With fewer than a PAGE of visible
/// saved rows the loop steps back through older saved chunks for at most `SAVED_BUDGET` in all (a step
/// that has to leave the disk is cut), so the first emission never waits for the network: the full list follows.
async fn saved_page(
    client: &matrix_sdk::Client,
    timelines: &Timelines,
    account_id: matrix_domain::AccountId,
    tag: crate::RequestTag,
) -> Result<crate::history::HistoryPage, crate::history::HistoryError> {
    let t0 = std::time::Instant::now();
    let room = joined(client, &tag, account_id)?;
    let timeline = timelines.get(&room).await?;
    let mut now = loaded(&room, &timeline).await;
    // The timeline starts from the newest saved chunk only (the reply may sit there while its root is in
    // an older one): step back through the older saved chunks until a page is full; the SDK reads the disk first.
    // shortcut: a step that has to leave the disk is dropped when the budget ends, and at most 10 steps.
    let deadline = tokio::time::Instant::now() + SAVED_BUDGET;
    for _ in 0..10 {
        if now.rows.iter().filter(|r| !r.status).count() >= PAGE || now.at_start {
            break;
        }
        let step_started = std::time::Instant::now();
        let step = tokio::time::timeout_at(deadline, timeline.paginate_backwards(PAGE as u16)).await;
        tracing::info!("paginate_backwards source=cache_step ms={} done={}", step_started.elapsed().as_millis(), matches!(step, Ok(Ok(_))));
        if !matches!(step, Ok(Ok(_))) {
            break;
        }
        // The timeline applies the chunk in its own task; a disk read lands within milliseconds.
        tokio::time::sleep(Duration::from_millis(150)).await;
        now = loaded(&room, &timeline).await;
    }
    crate::threads::annotate_unread(timelines, &room, &mut now.rows, false).await;
    let next = cursor(&now.rows, now.at_start);
    tracing::info!("room_open first_items source=cache ms={} rows={}", t0.elapsed().as_millis(), now.rows.len());
    Ok(crate::history::HistoryPage {
        tag,
        events: now.rows,
        next,
        local: now.local,
    })
}

/// Everything the Timeline holds, after the SDK filled what sync left missing (a first
/// page when it holds less than one).
pub(crate) async fn open_page(
    client: &matrix_sdk::Client,
    timelines: &Timelines,
    tag: crate::RequestTag,
) -> Result<
    (
        crate::history::HistoryPage,
        Vec<crate::history::ReactionCount>,
    ),
    crate::history::HistoryError,
> {
    let id = matrix_sdk::ruma::RoomId::parse(tag.scope().room_id.as_str())
        .map_err(|_| crate::history::HistoryError::WrongScope)?;
    let room = client
        .get_room(&id)
        .filter(|r| r.state() == RoomState::Joined)
        .ok_or(crate::history::HistoryError::Unavailable)?;
    let timeline = timelines.get(&room).await?;
    // Best effort: a failed gap keeps what is saved.
    let (mut now, _) = fill(&room, &timeline, PAGE, None).await;
    crate::threads::annotate_unread(timelines, &room, &mut now.rows, true).await;
    let next = cursor(&now.rows, now.at_start);
    Ok((
        crate::history::HistoryPage {
            tag,
            events: now.rows,
            next,
        local: now.local,
        },
        now.reactions,
    ))
}

/// Answer one history request. An opened room that has saved messages emits them first,
/// then the full list with what was missed; a failed gap keeps the saved list. A room
/// never seen (nothing saved) takes the plain server page.
pub(crate) async fn serve_history(
    client: &matrix_sdk::Client,
    timelines: &Timelines,
    account: matrix_domain::AccountId,
    request: crate::history::HistoryRequest,
    out: &mut crate::Sender<crate::history::HistoryResult>,
) -> bool {
    let tag = request.tag;
    let opened = std::time::Instant::now();
    // False once the receiver is gone.
    let mut emit = async |result: crate::history::HistoryResult| {
        result.tag.is_cancelled() || out.send(result).await.is_ok()
    };
    if request.open
        && let Ok(saved) = saved_page(client, timelines, account, tag.clone()).await
        && !saved.events.is_empty()
    {
        if !emit(crate::history::HistoryResult {
            tag: tag.clone(),
            page: Ok(saved),
        })
        .await
        {
            return false;
        }
        return match open_page(client, timelines, tag.clone()).await {
            Ok((page, _)) => {
                retry_backup_keys(client, &page);
                tracing::info!("room_open full_list source=network ms={} rows={}", opened.elapsed().as_millis(), page.events.len());
                emit(crate::history::HistoryResult {
                    tag,
                    page: Ok(page),
                })
                .await
            }
            Err(_) => true,
        };
    }
    let page = fetch_history(client, timelines, account, tag.clone(), request.before).await;
    if let Ok(page) = &page {
        retry_backup_keys(client, page);
    }
    tracing::info!("room_open first_items source=network ms={} rows={} open={}", opened.elapsed().as_millis(), page.as_ref().map_or(0, |p| p.events.len()), request.open);
    emit(crate::history::HistoryResult { tag, page }).await
}

/// A page with unreadable rows asks the key backup again, a few times over the next minute: the SDK tries once per
/// failure, so a key uploaded later is never fetched. Imported keys make the SDK redecrypt and signal the view.
/// shortcut: one series per room per minute, also for rooms that keep unrecoverable rows; upgrade if that load shows.
fn retry_backup_keys(client: &matrix_sdk::Client, page: &crate::history::HistoryPage) {
    static LAST: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> = std::sync::LazyLock::new(Default::default);
    if !page.events.iter().any(|e| e.utd) {
        return;
    }
    let room = page.tag.scope().room_id.as_str().to_owned();
    let now = std::time::Instant::now();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.get(&room).is_some_and(|at| now.duration_since(*at) < Duration::from_secs(60)) {
        return;
    }
    last.insert(room.clone(), now);
    let (client, Ok(room)) = (client.clone(), matrix_sdk::ruma::RoomId::parse(&room)) else { return };
    tokio::spawn(async move {
        for wait in [0, 2, 3, 5, 10, 20] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let _ = client.encryption().backups().download_room_keys_for_room(&room).await;
        }
    });
}

/// Name shown on a bubble. Single place for the policy: a unique display name stands alone; an
/// SDK-ambiguous one keeps the user id (Matrix spec, open point with Marco); no name → `None`,
/// the UI then falls back to the id.
fn disambiguated_name(name: Option<&str>, ambiguous: bool, id: &str) -> Option<String> {
    name.map(|n| if ambiguous { format!("{n} ({id})") } else { n.to_owned() })
}

pub(crate) async fn history_sender(
    room: &matrix_sdk::room::Room,
    id: &matrix_sdk::ruma::UserId,
) -> crate::history::HistorySender {
    let member = room.get_member_no_sync(id).await.ok().flatten();
    let name = member
        .as_ref()
        .and_then(|m| disambiguated_name(m.display_name(), m.name_ambiguous(), id.as_str()));
    crate::history::HistorySender::new(id.as_str(), name.as_deref())
        .with_avatar(
            member
                .as_ref()
                .and_then(|m| m.avatar_url())
                .map(|u| u.to_string()),
        )
}

pub(crate) async fn fetch_history(
    client: &matrix_sdk::Client,
    timelines: &Timelines,
    account_id: matrix_domain::AccountId,
    tag: crate::RequestTag,
    before: Option<String>,
) -> Result<crate::history::HistoryPage, crate::history::HistoryError> {
    use crate::history::HistoryError;
    use std::future::Future;
    let work = tokio::time::timeout(
        Duration::from_secs(15),
        load_history(client, timelines, account_id, tag.clone(), before),
    );
    let cancellation = async {
        loop {
            if tag.is_cancelled() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    let mut work = std::pin::pin!(work);
    let mut cancellation = std::pin::pin!(cancellation);
    std::future::poll_fn(|cx| {
        if cancellation.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(Err(HistoryError::Cancelled));
        }
        work.as_mut().poll(cx).map(|result| {
            result
                .map_err(|_| HistoryError::Transport)
                .and_then(|result| result)
        })
    })
    .await
}

fn video_info(
    v: &matrix_sdk::ruma::events::room::message::VideoMessageEventContent,
) -> crate::history::VideoInfo {
    let info = v.info.as_deref();
    crate::history::VideoInfo {
        duration_ms: info.and_then(|i| i.duration).map(|d| d.as_millis() as u64),
        size: info.and_then(|i| i.size).map(Into::into),
        thumbnail: info.and_then(|i| i.thumbnail_source.clone()),
    }
}

/// Audio facts of an `m.audio` row: duration, size, the voice marker and the waveform.
fn audio_info(
    a: &matrix_sdk::ruma::events::room::message::AudioMessageEventContent,
) -> crate::history::AudioInfo {
    let info = a.info.as_deref();
    crate::history::AudioInfo {
        duration_ms: info.and_then(|i| i.duration).map(|d| d.as_millis() as u64),
        size: info.and_then(|i| i.size).map(Into::into),
        voice: a.voice.is_some(),
        // MSC1767 amplitudes are 0..=1024.
        waveform: a.audio.as_ref().map_or_else(Vec::new, |b| b.waveform.iter().map(|v| u64::from(v.get()) as f32 / 1024.).collect()),
    }
}

/// What the links of `html` point at: members here (joined or invited), named as on their bubbles; then the
/// joined rooms and other users the client already knows (a user: from a joined DM). Local store only.
/// A room one is only invited to is not named: whoever invites picks that name.
async fn mention_senders(
    room: &matrix_sdk::room::Room,
    html: &str,
) -> (
    std::collections::HashMap<String, crate::history::HistorySender>,
    std::collections::HashMap<String, crate::history::HistorySender>,
) {
    use crate::matrix_link::{MatrixLink, parse_matrix_link};
    use matrix_sdk::{RoomState, ruma::{RoomId, UserId, events::room::member::MembershipState}};
    let (mut members, mut linked) = (std::collections::HashMap::new(), std::collections::HashMap::new());
    let present = |m: &matrix_sdk::room::RoomMember| matches!(m.membership(), MembershipState::Join | MembershipState::Invite);
    let client = room.client();
    // shortcut: at most 32 links per message are looked up, the rest show their id.
    for (at, _) in html.match_indices("https://matrix.to/#/").chain(html.match_indices("matrix:")).take(32) {
        let raw: String = html[at..].chars().take_while(|c| !"\"'<> ".contains(*c)).collect();
        let Ok(link) = parse_matrix_link(&raw.replace("&amp;", "&")) else { continue };
        match link {
            MatrixLink::User { user_id } => {
                let Ok(id) = UserId::parse(&user_id) else { continue };
                if room.get_member_no_sync(&id).await.ok().flatten().is_some_and(|m| present(&m)) {
                    members.insert(user_id, history_sender(room, &id).await);
                    continue;
                }
                for dm in client.get_dm_rooms(&id).filter(|r| r.state() == RoomState::Joined) {
                    if dm.get_member_no_sync(&id).await.ok().flatten().is_some_and(|m| present(&m)) {
                        linked.insert(user_id, history_sender(&dm, &id).await);
                        break;
                    }
                }
            }
            MatrixLink::Room { target, .. } => {
                let known = match RoomId::parse(&target) {
                    Ok(id) => client.get_room(&id),
                    Err(_) => client.rooms().into_iter().find(|r| r.canonical_alias().is_some_and(|a| a.as_str() == target)),
                };
                let Some(known) = known.filter(|r| r.state() == RoomState::Joined) else { continue };
                let name = known.display_name().await.ok().map(|n| n.to_string());
                let sender = crate::history::HistorySender::new(&target, name.as_deref()).with_avatar(room_avatar(&known).await);
                linked.insert(target, sender);
            }
        }
    }
    (members, linked)
}

/// Row text, styles and mention pills of a message: its sanitized HTML body when the sender gave
/// one, else `message_label`. `at_room` is the event's `m.mentions.room`.
async fn message_rich(
    room: &matrix_sdk::room::Room,
    msgtype: &MessageType,
    at_room: bool,
) -> (String, Vec<crate::rich_text::StyleSpan>, Vec<crate::rich_text::MentionSpan>) {
    use matrix_sdk::ruma::events::room::message::MessageFormat;
    let formatted = match msgtype {
        MessageType::Text(t) => t.formatted.as_ref(),
        MessageType::Notice(n) => n.formatted.as_ref(),
        _ => None,
    };
    if let Some(f) = formatted.filter(|f| f.format == MessageFormat::Html) {
        let (users, linked) = mention_senders(room, &f.body).await;
        let ctx = crate::rich_text::MentionCtx { users: &users, linked: Some(&linked), me: room.own_user_id().as_str(), at_room };
        let (text, styles, mentions) = crate::rich_text::from_html_mentions(&f.body, &ctx);
        if !text.trim().is_empty() {
            return (text, styles, mentions);
        }
    }
    let label = message_label(msgtype);
    let pills = if at_room { crate::rich_text::at_room_spans(&label, &[], &[]) } else { Vec::new() };
    (label, Vec::new(), pills)
}

/// The point of an `m.location` and its name: the body unless it only repeats the coordinates or the `geo:` URI
/// (clients that send no description put one of those there). None when the `geo_uri` is not a valid point.
pub(crate) fn place(geo_uri: &str, body: &str) -> Option<(matrix_domain::Fix, String)> {
    let fix = matrix_domain::Fix::parse(geo_uri)?;
    let body = body.trim();
    let bare = body.is_empty() || body == fix.body() || body.contains(geo_uri.trim()) || body.to_ascii_lowercase().starts_with("geo:");
    Some((fix, if bare { String::new() } else { body.to_owned() }))
}

/// A video marked as a GIF is a moving picture: drawn, fetched and saved like one, on every platform.
fn as_gif(mut media: crate::history::Media, content: Option<&serde_json::Value>) -> crate::history::Media {
    if media.kind == crate::history::MediaKind::Video && content.is_some_and(crate::clip::is_marked) {
        (media.kind, media.animated) = (crate::history::MediaKind::Image, true);
    }
    media
}

#[cfg(test)]
mod gif_tests {
    #[test]
    fn a_video_marked_as_a_gif_is_a_moving_picture() {
        let media = || crate::history::Media { kind: crate::history::MediaKind::Video, label: "Video".into(), animated: false, encrypted: false, dims: None, album: None, thumb: None, sticker: None };
        let content = serde_json::json!({"msgtype": "m.video", "info": {"fi.mau.gif": true, "size": 10}});
        let got = super::as_gif(media(), Some(&content));
        assert_eq!((got.kind, got.animated), (crate::history::MediaKind::Image, true));
        let long = serde_json::json!({"msgtype": "m.video", "info": {"fi.mau.gif": true, "duration": 60000}});
        for other in [Some(&long), Some(&serde_json::json!({"msgtype": "m.video"})), None] {
            assert_eq!(super::as_gif(media(), other).kind, crate::history::MediaKind::Video);
        }
    }
}

/// Kind and label of an attachment message; None for every other msgtype.
fn media_of(msgtype: &MessageType) -> Option<crate::history::Media> {
    use crate::history::{Media, MediaKind};
    let kind = match msgtype {
        MessageType::Image(_) => MediaKind::Image,
        MessageType::Video(_) => MediaKind::Video,
        MessageType::Audio(_) => MediaKind::Audio,
        MessageType::File(_) if file_is_picture(msgtype) => MediaKind::Image,
        MessageType::File(_) => MediaKind::File,
        _ => return None,
    };
    let animated = match msgtype {
        MessageType::Image(i) => crate::history::can_animate(i.info.as_ref().and_then(|i| i.mimetype.as_deref())),
        MessageType::File(f) => kind == MediaKind::Image && crate::history::can_animate(f.info.as_ref().and_then(|i| i.mimetype.as_deref())),
        _ => false,
    };
    let dims = match msgtype {
        MessageType::Image(i) => i.info.as_deref().and_then(|i| Some((u32::try_from(u64::from(i.width?)).ok()?, u32::try_from(u64::from(i.height?)).ok()?))),
        MessageType::Video(v) => v.info.as_deref().and_then(|i| Some((u32::try_from(u64::from(i.width?)).ok()?, u32::try_from(u64::from(i.height?)).ok()?))),
        _ => None,
    };
    // Still pictures only: an animation keeps its frames elsewhere, a video's poster is another source.
    let thumb = match msgtype {
        MessageType::Image(i) if !animated => Some(thumb_key_of(&i.source)),
        MessageType::File(f) if kind == MediaKind::Image && !animated => Some(thumb_key_of(&f.source)),
        _ => None,
    };
    // A file sent as a picture is labelled like one: its name is never shown.
    let label = if kind == MediaKind::Image { "Image".into() } else { message_label(msgtype) };
    Some(Media { kind, label, animated, encrypted: match msgtype { MessageType::Image(i) => matches!(i.source, matrix_sdk::ruma::events::room::MediaSource::Encrypted(_)), MessageType::File(f) => kind == MediaKind::Image && matches!(f.source, matrix_sdk::ruma::events::room::MediaSource::Encrypted(_)), _ => false }, dims, album: None, thumb, sticker: None })
}

fn thumb_key_of(source: &matrix_sdk::ruma::events::room::MediaSource) -> String {
    crate::media_sdk::thumb_key(match source {
        matrix_sdk::ruma::events::room::MediaSource::Plain(uri) => uri,
        matrix_sdk::ruma::events::room::MediaSource::Encrypted(file) => &file.url,
    }.as_str())
}

/// An `m.file` whose MIME the picture decoder knows (png, jpeg, webp, gif, svg), or named `.svg`, is shown as a picture; any other file stays a card.
fn file_is_picture(msgtype: &MessageType) -> bool {
    matches!(msgtype, MessageType::File(f) if crate::media_sdk::svg_by_name(f.filename(), f.info.as_deref().and_then(|i| i.mimetype.clone())).as_deref().is_some_and(crate::media_sdk::decodable_mime))
}

/// Caption of an attachment, from the SDK only (`caption()` is None when the body is the file name):
/// its sanitized HTML when it gives some text, else the plain text, else nothing (blank = none).
async fn caption_rich(
    room: &matrix_sdk::room::Room,
    msgtype: &MessageType,
    at_room: bool,
) -> (String, Vec<crate::rich_text::StyleSpan>, Vec<crate::rich_text::MentionSpan>) {
    use matrix_sdk::ruma::events::room::message::MessageFormat;
    let (plain, formatted) = caption_sources(msgtype);
    if let Some(f) = formatted.filter(|f| f.format == MessageFormat::Html) {
        let (users, linked) = mention_senders(room, &f.body).await;
        let ctx = crate::rich_text::MentionCtx { users: &users, linked: Some(&linked), me: room.own_user_id().as_str(), at_room };
        let (text, styles, mentions) = crate::rich_text::from_html_mentions(&f.body, &ctx);
        if !text.trim().is_empty() {
            return (text, styles, mentions);
        }
    }
    match plain.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => (c.to_owned(), Vec::new(), if at_room { crate::rich_text::at_room_spans(c, &[], &[]) } else { Vec::new() }),
        None => (String::new(), Vec::new(), Vec::new()),
    }
}

fn caption_sources(
    msgtype: &MessageType,
) -> (Option<&str>, Option<&matrix_sdk::ruma::events::room::message::FormattedBody>) {
    match msgtype {
        MessageType::Image(m) => (m.caption(), m.formatted_caption()),
        MessageType::Video(m) => (m.caption(), m.formatted_caption()),
        MessageType::Audio(m) => (m.caption(), m.formatted_caption()),
        MessageType::File(m) => (m.caption(), m.formatted_caption()),
        _ => (None, None),
    }
}

/// Row text for a message type: its content when textual, otherwise a short real label.
fn message_label(msgtype: &MessageType) -> String {
    let join = |name: &str, parts: Vec<String>| {
        std::iter::once(name.to_owned())
            .chain(parts)
            .collect::<Vec<_>>()
            .join(" · ")
    };
    match msgtype {
        MessageType::Text(_) | MessageType::Notice(_) | MessageType::Emote(_)
            if msgtype.body().trim().is_empty() =>
        {
            "Message without text".into()
        }
        MessageType::Emote(_) => format!("* {}", msgtype.body()),
        MessageType::Text(_) | MessageType::Notice(_) => msgtype.body().to_owned(),
        MessageType::ServerNotice(n) => n.body.clone(),
        MessageType::Video(v) => {
            let info = v.info.as_deref();
            let duration = info
                .and_then(|i| i.duration)
                .map(|d| crate::history::duration_label(d.as_millis() as u64));
            let size = info
                .and_then(|i| i.size)
                .map(|s| crate::history::human_size(s.into()));
            join("Video", duration.into_iter().chain(size).collect())
        }
        MessageType::Audio(a) => {
            let duration = a
                .info
                .as_deref()
                .and_then(|i| i.duration)
                .map(|d| crate::history::duration_label(d.as_millis() as u64));
            join(
                if a.voice.is_some() {
                    "Voice message"
                } else {
                    "Audio"
                },
                duration.into_iter().collect(),
            )
        }
        MessageType::File(f) => {
            let size = f
                .info
                .as_deref()
                .and_then(|i| i.size)
                .map(|s| crate::history::human_size(s.into()));
            join(
                "File",
                std::iter::once(f.filename().to_owned())
                    .chain(size)
                    .collect(),
            )
        }
        MessageType::Location(_) => "Location".into(),
        MessageType::VerificationRequest(_) => "Verification request".into(),
        MessageType::Image(_) => "Image".into(),
        other => other.msgtype().to_owned(),
    }
}

/// Events one page asks for while looking for an anchor row (servers may answer with fewer).
const ANCHOR_PAGE: u16 = 500;

/// Most rows loaded while looking for it (memory).
const ANCHOR_MAX_ROWS: usize = 10_000;

/// Pages back until the Timeline holds `target`, the history starts, or the row limit is hit (the request's own
/// deadline bounds the time).
async fn page_back_to(
    timeline: &matrix_sdk_ui::timeline::Timeline,
    target: &matrix_sdk::ruma::EventId,
    tag: &crate::RequestTag,
) -> Result<(), crate::history::HistoryError> {
    use crate::history::HistoryError;
    let mut items = timeline.items().await.len();
    // Big pages, and the caller converts the rows once at the end: converting them after every page is quadratic.
    while timeline.item_by_event_id(target).await.is_none() && items < ANCHOR_MAX_ROWS && !tag.is_cancelled() {
        let reached_start = page_back(timeline, ANCHOR_PAGE, None).await.map_err(|_| HistoryError::Transport)?;
        items = timeline.items().await.len();
        if reached_start {
            break;
        }
    }
    Ok(())
}

/// One page: the newest, or the one just older than the row `before` (the cursor of the
/// previous page). Oldest first. The Timeline pages the server only when it holds too little.
async fn load_history(
    client: &matrix_sdk::Client,
    timelines: &Timelines,
    account_id: matrix_domain::AccountId,
    tag: crate::RequestTag,
    before: Option<String>,
) -> Result<crate::history::HistoryPage, crate::history::HistoryError> {
    use crate::history::{HistoryError, HistoryPage};
    if tag.is_cancelled() {
        return Err(HistoryError::Cancelled);
    }
    let room = joined(client, &tag, account_id)?;
    let timeline = timelines.get(&room).await?;
    let (mut now, step) = fill(&room, &timeline, PAGE, None).await;
    step?;
    let newest = before.is_none();
    if let Some(anchor) = before {
        let at = |rows: &[crate::history::HistoryEvent]| {
            rows.iter().position(|e| e.event_id.as_str() == anchor)
        };
        // A limited sync leaves only the newest saved chunk loaded: the rows on screen may be older than it.
        if at(&now.rows).is_none() {
            let oldest = matrix_sdk::ruma::EventId::parse(&anchor).map_err(|_| HistoryError::Unavailable)?;
            page_back_to(&timeline, &oldest, &tag).await?;
            now = loaded(&room, &timeline).await;
        }
        let mut shown = at(&now.rows).ok_or(HistoryError::Unavailable)?;
        if shown < PAGE && !now.at_start {
            let step;
            (now, step) = fill(&room, &timeline, now.rows.len() + PAGE, None).await;
            step?;
            shown = at(&now.rows).ok_or(HistoryError::Unavailable)?;
        }
        now.rows.truncate(shown);
    }
    if tag.is_cancelled() {
        return Err(HistoryError::Cancelled);
    }
    let from = now.rows.len().saturating_sub(PAGE);
    let mut events: Vec<_> = now.rows.drain(from..).collect();
    crate::threads::annotate_unread(timelines, &room, &mut events, true).await;
    // Rows left over older than this page still count as "more" even at the start.
    let next = cursor(&events, now.at_start && from == 0);
    // Only the newest page ends at the room's tail, where the unsent messages sit.
    let local = if newest { std::mem::take(&mut now.local) } else { Vec::new() };
    Ok(HistoryPage { tag, events, next, local })
}

/// Saved events of a room oldest first, and whether a hole sits after some saved messages.
pub(crate) async fn stored_events(
    client: &matrix_sdk::Client,
    id: &matrix_sdk::ruma::RoomId,
) -> Result<
    (
        Vec<matrix_sdk::deserialized_responses::TimelineEvent>,
        bool,
        Option<String>,
    ),
    crate::history::HistoryError,
> {
    use crate::history::HistoryError;
    use matrix_sdk::linked_chunk::{ChunkContent, LinkedChunkId};
    let lock = client
        .event_cache_store()
        .lock()
        .await
        .map_err(|_| HistoryError::Unavailable)?;
    let guard = match &lock {
        matrix_sdk::cross_process_lock::MappedCrossProcessLockState::Clean(g)
        | matrix_sdk::cross_process_lock::MappedCrossProcessLockState::Dirty(g) => g,
    };
    let mut chunks: std::collections::HashMap<_, _> = guard
        .load_all_chunks(LinkedChunkId::Room(id))
        .await
        .map_err(|_| HistoryError::Unavailable)?
        .into_iter()
        .map(|c| (c.identifier, c))
        .collect();
    let mut next = chunks
        .values()
        .find(|c| c.previous.is_none())
        .map(|c| c.identifier);
    let (mut cached, mut hole, mut older) = (Vec::new(), false, None);
    while let Some(chunk) = next.and_then(|n| chunks.remove(&n)) {
        next = chunk.next;
        match chunk.content {
            ChunkContent::Items(items) => cached.extend(items),
            ChunkContent::Gap(gap) if cached.is_empty() => older = Some(gap.token),
            ChunkContent::Gap(_) => hole = true,
        }
    }
    Ok((cached, hole, older))
}

#[cfg(test)]
mod utd_text_tests {
    use super::*;
    use matrix_sdk_crypto::types::events::UtdCause as C;
    #[test]
    fn cause_picks_the_one_line() {
        assert!(utd_cause_text(C::HistoricalMessageAndDeviceIsUnverified).contains("non ancora arrivate"));
        assert!(utd_cause_text(C::SentBeforeWeJoined).contains("non recuperabile"));
        assert!(utd_cause_text(C::HistoricalMessageAndBackupIsDisabled).contains("non recuperabile"));
        assert_eq!(utd_cause_text(C::Unknown), UTD_DEFAULT);
        let all = [UTD_DEFAULT, utd_cause_text(C::HistoricalMessageAndDeviceIsUnverified), utd_cause_text(C::SentBeforeWeJoined)];
        assert!(all.iter().all(|t| !t.contains('\n')), "one line each");
        assert!(all[1] != all[2] && all[0] != all[1] && all[0] != all[2], "the cases read differently");
    }
}

#[cfg(test)]
mod reply_key_tests {
    use super::ReplyKey;
    use matrix_sdk::ruma::{event_id, room_id, user_id};

    #[test]
    fn reply_cache_keys_differ_by_account_room_and_event() {
        let key = |u: &matrix_sdk::ruma::UserId, r: &matrix_sdk::ruma::RoomId, e: &matrix_sdk::ruma::EventId| -> ReplyKey { (u.to_owned(), r.to_owned(), e.to_owned()) };
        let base = key(user_id!("@a:x"), room_id!("!r:x"), event_id!("$e"));
        assert_eq!(base, key(user_id!("@a:x"), room_id!("!r:x"), event_id!("$e")));
        assert_ne!(base, key(user_id!("@b:x"), room_id!("!r:x"), event_id!("$e")));
        assert_ne!(base, key(user_id!("@a:x"), room_id!("!s:x"), event_id!("$e")));
        assert_ne!(base, key(user_id!("@a:x"), room_id!("!r:x"), event_id!("$f")));
    }
}

#[cfg(test)]
mod place_tests {
    use super::place;

    #[test]
    fn a_description_is_the_name_and_coordinates_are_not() {
        let (fix, name) = place("geo:45.4642,9.19;u=12", "Duomo di Milano").unwrap();
        assert_eq!((fix.lat, fix.lon, fix.accuracy, name.as_str()), (45.4642, 9.19, Some(12.), "Duomo di Milano"));
        for echo in ["", "  ", "45.464200, 9.190000", "Geo URI: geo:45.4642,9.19", "geo:45.4642,9.19", "GEO:1,2"] {
            assert_eq!(place("geo:45.4642,9.19", echo).unwrap().1, "", "{echo:?}");
        }
    }

    #[test]
    fn a_malformed_point_is_none_and_never_panics() {
        for bad in ["", "geo:", "geo:abc,def", "geo:91,0", "geo:0,181", "geo:1,2;crs=other", "https://x/1,2", "geo:1", "geo:NaN,1", "geo:1e3,1", "\u{0}\u{ffff}"] {
            assert!(place(bad, "x").is_none(), "{bad:?}");
        }
    }
}

#[cfg(test)]
mod member_status_tests {
    use super::member_status;
    use crate::status_line::{Status, display_label};
    use matrix_sdk::ruma::events::room::member::MembershipState as S;
    use matrix_sdk_ui::timeline::MembershipChange as M;

    #[test]
    fn join_with_displayname_shows_the_name() {
        assert_eq!(member_status(M::Joined, Some(&S::Join), true), Some(Status::Joined));
        assert_eq!(display_label(Some("Marco"), "@marco:x.test"), "Marco");
    }

    #[test]
    fn join_without_displayname_falls_back_to_the_mxid() {
        // First join, no previous event: the SDK already says `Joined`; `None` + join is a resent join, no row.
        assert_eq!(member_status(M::Joined, Some(&S::Join), true), Some(Status::Joined));
        assert_eq!(member_status(M::None, Some(&S::Join), true), None);
        assert_eq!(display_label(None, "@marco:x.test"), "marco");
    }

    #[test]
    fn empty_content_is_never_a_blank_row() {
        assert_eq!(member_status(M::None, None, true), None); // no row at all rather than an empty one
        assert_eq!(display_label(Some(""), ""), ""); // the UI words «A user»
    }
}
