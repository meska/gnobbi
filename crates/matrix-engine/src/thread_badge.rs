//! Unread thread replies in the room's badge. The SDK leaves them out of the room's counters and keeps
//! them per thread, but has no list of a room's threads: the roots are remembered in the state store and
//! their counters read from the event cache. Roots come from the replies the sync delivers and, when a
//! delivery skipped events (the room list carries one per room), from the server's thread list, read back
//! to the last delivery seen. Counting never makes a request.
use matrix_sdk::ruma::{EventId, OwnedEventId, OwnedRoomId, events::receipt};
use std::collections::{BTreeMap, BTreeSet};
use tokio::sync::mpsc;

/// Clocks of other servers may run late: threads this much older than the last delivery are read again.
const SKEW_MS: u64 = 60_000;

/// What a thread holds unread, kept so that only a thread that moved is read again. Stored per room: the list
/// at start counts from it without loading a thread.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Count {
    unread: u64,
    notifications: u64,
    mentions: u64,
    /// Time of the newest reply held; 0 = never counted.
    latest: u64,
    /// The last answer about the subscription was «not followed». The SDK's store forgets that one: any
    /// later lookup of a thread without subscription removes the row.
    unfollowed: bool,
    /// Says whether the thread's counters moved since they were read; `None` = not read since start.
    /// Holds a subscriber: without one the SDK shrinks the thread's cache to its newest chunk, and the next
    /// reply would be counted over that chunk alone.
    #[serde(skip)]
    moved: Option<std::sync::Mutex<Box<dyn FnMut() -> bool + Send>>>,
}

type Roots = BTreeMap<OwnedEventId, Count>;

impl Count {
    /// Reads the thread again if it moved; returns whether the stored numbers changed.
    async fn refresh(&mut self, room: &matrix_sdk::Room, root: &EventId) -> bool {
        use futures_util::{FutureExt as _, StreamExt as _};
        if self.moved.as_mut().is_some_and(|moved| moved.get_mut().is_ok_and(|moved| !moved())) {
            return false;
        }
        let client = room.client();
        let Some(events) = client.event_cache() else { return false };
        let Ok((cache, _handles)) = events.thread(room.room_id(), root).await else { return false };
        // Subscribed before reading, so that a change in between is seen next time.
        let Ok(mut info) = cache.subscribe_to_thread_info().await else { return false };
        let Ok(read) = cache.read_receipts().await else { return false };
        let Ok((held, subscriber)) = cache.subscribe().await else { return false };
        self.moved = Some(std::sync::Mutex::new(Box::new(move || {
            let _held = &subscriber;
            info.next().now_or_never().is_some()
        })));
        let latest = held.last().and_then(|e| e.timestamp()).map_or(0, |ts| ts.get().into());
        let new = (read.num_unread, read.num_notifications, read.num_mentions, latest);
        let old = (self.unread, self.notifications, self.mentions, self.latest);
        (self.unread, self.notifications, self.mentions, self.latest) = new;
        new != old
    }
}

/// Roots per room with replies to count, a copy of the state store's.
#[derive(Default)]
pub(crate) struct Index {
    rooms: BTreeMap<OwnedRoomId, Roots>,
    /// Threads already filled since start.
    filled: BTreeSet<OwnedEventId>,
    scans: BTreeMap<OwnedRoomId, Scan>,
    reports: Option<mpsc::UnboundedSender<Report>>,
}

/// How far a room's threads are known, in server time (ms).
#[derive(Default)]
struct Scan {
    /// Every thread active up to here is known; 0 = the room was never delivered.
    since: u64,
    /// Newest delivered event.
    latest: u64,
    /// A delivery after `since` skipped events (stored with `since`: an app closed mid scan reads again).
    missed: bool,
    /// Deliveries that skipped events so far, to see one that came during a scan.
    gaps: u64,
    running: bool,
}

/// What the background tasks tell the sync loop.
pub(crate) enum Report {
    /// A thread changed: count the room again.
    Changed(OwnedRoomId),
    Found(OwnedRoomId, Vec<OwnedEventId>),
    NotFollowed(OwnedRoomId, OwnedEventId),
    /// A scan ended, complete or not, that began at `gaps` and covers events up to `until`.
    Scanned { room: OwnedRoomId, gaps: u64, until: u64, complete: bool },
}

fn key(room: &matrix_sdk::Room) -> Vec<u8> {
    format!("gnobbi.thread_roots.{}", room.room_id()).into_bytes()
}

fn scan_key(room: &matrix_sdk::Room) -> Vec<u8> {
    format!("gnobbi.thread_scan.{}", room.room_id()).into_bytes()
}

async fn load<T: serde::de::DeserializeOwned + Default>(room: &matrix_sdk::Room, key: &[u8]) -> T {
    let bytes = room.client().state_store().get_custom_value(key).await.ok().flatten();
    bytes.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

async fn store(room: &matrix_sdk::Room, key: Vec<u8>, value: &impl serde::Serialize) {
    let Ok(bytes) = serde_json::to_vec(value) else { return };
    if let Err(e) = room.client().state_store().set_custom_value_no_read(&key, bytes).await {
        tracing::warn!("save thread roots: {e}");
    }
}

fn muted(room: &matrix_sdk::Room) -> bool {
    room.cached_user_defined_notification_mode() == Some(matrix_sdk::notification_settings::RoomNotificationMode::Mute)
}

/// Time of the newest unthreaded receipt of the user (another client's): it reads every thread up to there,
/// which the SDK's thread counter ignores.
async fn unthreaded_read_at(room: &matrix_sdk::Room) -> Option<matrix_sdk::ruma::MilliSecondsSinceUnixEpoch> {
    let me = room.client().user_id()?.to_owned();
    let mut read_at = None;
    for kind in [receipt::ReceiptType::Read, receipt::ReceiptType::ReadPrivate] {
        if let Ok(Some((_, r))) = room.load_user_receipt(kind, &receipt::ReceiptThread::Unthreaded, &me).await {
            read_at = read_at.max(r.ts);
        }
    }
    read_at
}

/// What one thread adds to the room's `(unread, mentions)`: a followed one (all, on a server without
/// subscriptions) its notifications, an unfollowed one only its mentions. Also whether `count` changed.
async fn share(room: &matrix_sdk::Room, root: &EventId, count: &mut Count, subscriptions: bool, read_at: u64) -> ((u64, u64), bool) {
    use matrix_sdk::store::ThreadSubscriptionStatus;
    if (count.notifications == 0 && count.mentions == 0) || count.latest <= read_at {
        return ((0, 0), false);
    }
    let mut changed = false;
    // Unknown counts, as in the notifications.
    if subscriptions && let Ok(Some(s)) = room.client().state_store().load_thread_subscription(room.room_id(), root).await {
        let unfollowed = s.status == ThreadSubscriptionStatus::Unsubscribed;
        changed = std::mem::replace(&mut count.unfollowed, unfollowed) != unfollowed;
    }
    let followed = !subscriptions || !count.unfollowed;
    ((if followed { count.notifications } else { count.mentions }, count.mentions), changed)
}

fn silent(room: &matrix_sdk::Room) -> bool {
    room.state() != matrix_sdk::RoomState::Joined || muted(room)
}

/// One remembered thread as the thread list sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct State {
    pub unread: u64,
    pub mentions: u64,
    /// Newest cached event: a change means the server's list is stale.
    pub latest: Option<OwnedEventId>,
}

/// The same threads and numbers the room badge adds up, one by one.
pub(crate) async fn states(room: &matrix_sdk::Room) -> BTreeMap<OwnedEventId, State> {
    let client = room.client();
    let subscriptions = client.enabled_thread_subscriptions().await.unwrap_or(false);
    let read_at = unthreaded_read_at(room).await.map_or(0, |ts| ts.get().into());
    let events = client.event_cache();
    let mut out = BTreeMap::new();
    for (root, mut count) in load::<Roots>(room, &key(room)).await {
        let (unread, mentions) = if silent(room) { (0, 0) } else { share(room, &root, &mut count, subscriptions, read_at).await.0 };
        let mut latest = None;
        if let Some(events) = &events
            && let Ok((cache, _handles)) = events.thread(room.room_id(), &root).await
            && let Ok((held, _)) = cache.subscribe().await
        {
            latest = held.last().and_then(|e| e.event_id().map(ToOwned::to_owned));
        }
        out.insert(root, State { unread, mentions, latest });
    }
    out
}

/// Replies of one thread not read yet, whatever the room counts: where a reader starts.
pub(crate) async fn unread_replies(room: &matrix_sdk::Room, root: &EventId) -> u64 {
    let mut count = Count::default();
    count.refresh(room, root).await;
    let read_at = unthreaded_read_at(room).await.map_or(0, |ts| ts.get().into());
    if count.latest <= read_at { 0 } else { count.unread }
}

/// Tells the index about a thread the server has no subscription for: counting only reads the store, which
/// holds nothing for it. A request at most: background tasks only.
async fn look_up_subscription(room: &matrix_sdk::Room, root: &EventId, reports: &mpsc::UnboundedSender<Report>) {
    let client = room.client();
    if client.enabled_thread_subscriptions().await.unwrap_or(false)
        && matches!(client.state_store().load_thread_subscription(room.room_id(), root).await, Ok(None))
        && matches!(room.load_or_fetch_thread_subscription(root).await, Ok(None))
    {
        let _ = reports.send(Report::NotFollowed(room.room_id().to_owned(), root.to_owned()));
    }
}

/// Older pages of a thread into its cache. A limited sync carries only the newest events, and after a restart
/// only the newest saved chunk is loaded: without this the counters miss the other replies.
async fn page_back(cache: &matrix_sdk::event_cache::ThreadEventCache) {
    // A step reads one saved chunk or one server page.
    // shortcut: at most 8 steps of 50; a longer unread tail counts what was read.
    for _ in 0..8 {
        match cache.pagination().run_backwards_once(50).await {
            Ok(page) if !page.reached_start => {}
            Ok(_) => break,
            Err(e) => {
                tracing::warn!("fill thread for its unread count: {e}");
                break;
            }
        }
    }
}

/// One thread, once the delivered reply is in its cache. Spawned: the sync never waits for it.
fn fill(room: matrix_sdk::Room, root: OwnedEventId, delivered: OwnedEventId, reports: Option<mpsc::UnboundedSender<Report>>) {
    tokio::spawn(async move {
        if let Some(reports) = &reports {
            look_up_subscription(&room, &root, reports).await;
        }
        let client = room.client();
        let Some(events) = client.event_cache() else { return };
        let Ok((cache, _handles)) = events.thread(room.room_id(), &root).await else { return };
        // The event cache applies the delivery on its own task.
        for _ in 0..40 {
            if cache.find_event_with_relations(&delivered, None).await.ok().flatten().is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        page_back(&cache).await;
        if let Some(reports) = reports {
            let _ = reports.send(Report::Changed(room.room_id().to_owned()));
        }
    });
}

/// `(root, newest reply)` of the threads replied to after `since`, newest activity first.
async fn threads_since(room: &matrix_sdk::Room, since: u64) -> matrix_sdk::Result<Vec<(OwnedEventId, OwnedEventId)>> {
    let mut found = Vec::new();
    let mut from = None;
    // shortcut: at most 20 pages of 50 threads with news since the last delivery.
    for _ in 0..20 {
        let options = matrix_sdk::room::ListThreadsOptions { from, limit: Some(50u32.into()), ..Default::default() };
        let page = room.list_threads(options).await?;
        for root in page.chunk {
            let (Some(id), Some(latest)) = (root.event_id().map(ToOwned::to_owned), root.bundled_latest_thread_event()) else { continue };
            if latest.timestamp().is_some_and(|ts| u64::from(ts.get()) + SKEW_MS < since) {
                return Ok(found);
            }
            if let Some(latest) = latest.event_id() {
                found.push((id, latest.to_owned()));
            }
        }
        from = page.prev_batch_token;
        if from.is_none() {
            break;
        }
    }
    Ok(found)
}

/// Brings a thread's cache up to its newest reply `latest`, which the sync did not deliver.
async fn catch_up(room: &matrix_sdk::Room, root: &EventId, latest: &EventId, reports: &mpsc::UnboundedSender<Report>) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use matrix_sdk::room::{IncludeRelations, RelationsOptions};
    look_up_subscription(room, root, reports).await;
    let client = room.client();
    let Some(events) = client.event_cache() else { return Ok(()) };
    let (cache, _handles) = events.thread(room.room_id(), root).await?;
    // The thread's own events: the store also finds those the room alone holds.
    let held = cache.subscribe().await?.0;
    if held.iter().any(|event| event.event_id().is_some_and(|id| id == latest)) {
        return Ok(());
    }
    // Paging only goes back from what the cache holds: newer replies go in as a sync would put them.
    if !held.is_empty() {
        let options = RelationsOptions {
            dir: matrix_sdk::ruma::api::Direction::Backward,
            limit: Some(50u32.into()),
            include_relations: IncludeRelations::AllRelations,
            recurse: true,
            ..Default::default()
        };
        let mut page = room.relations(root.to_owned(), options).await?;
        page.chunk.reverse();
        cache.push_missed(page.chunk, page.next_batch_token).await?;
    }
    page_back(&cache).await;
    Ok(())
}

/// The SDK counts the main timeline across the skipped events when the read one sits before them: one page
/// of the room brings the newest of them in.
async fn fill_room_gap(room: &matrix_sdk::Room) {
    let client = room.client();
    let Some(events) = client.event_cache() else { return };
    let Ok((cache, _handles)) = events.room(room.room_id()).await else { return };
    if let Err(e) = cache.pagination().run_backwards_once(50).await {
        tracing::warn!("fill room for its unread count: {e}");
    }
}

fn scan(room: matrix_sdk::Room, since: u64, until: u64, gaps: u64, reports: mpsc::UnboundedSender<Report>) {
    tokio::spawn(async move {
        let id = room.room_id().to_owned();
        let complete = match threads_since(&room, since).await {
            Ok(threads) => {
                let _ = reports.send(Report::Found(id.clone(), threads.iter().map(|(root, _)| root.clone()).collect()));
                let mut complete = true;
                if !threads.is_empty() {
                    fill_room_gap(&room).await;
                }
                for (root, latest) in &threads {
                    if let Err(e) = catch_up(&room, root, latest, &reports).await {
                        tracing::warn!("catch up a thread for its unread count: {e}");
                        complete = false;
                    }
                    let _ = reports.send(Report::Changed(id.clone()));
                }
                complete
            }
            Err(e) => {
                tracing::warn!("list threads for their unread count: {e}");
                false
            }
        };
        let _ = reports.send(Report::Scanned { room: id, gaps, until, complete });
    });
}

impl Index {
    async fn roots(&mut self, room: &matrix_sdk::Room) -> &mut Roots {
        if !self.rooms.contains_key(room.room_id()) {
            // Once per start, the threads read to the end are forgotten: a new reply brings them back.
            let mut roots: Roots = load(room, &key(room)).await;
            let before = roots.len();
            roots.retain(|_, count| count.latest == 0 || count.unread > 0);
            if roots.len() != before {
                store(room, key(room), &roots).await;
            }
            self.rooms.insert(room.room_id().to_owned(), roots);
            let (since, missed): (u64, bool) = load(room, &scan_key(room)).await;
            self.scans.insert(room.room_id().to_owned(), Scan { since, latest: since, missed, ..Default::default() });
        }
        self.rooms.get_mut(room.room_id()).expect("inserted above")
    }

    /// The channel of the background tasks for this sync run; scans cut short by the last one start again.
    pub(crate) fn listen(&mut self, client: &matrix_sdk::Client) -> mpsc::UnboundedReceiver<Report> {
        let (sender, receiver) = mpsc::unbounded_channel();
        self.reports = Some(sender);
        let cut: Vec<_> = self.scans.iter_mut().filter(|(_, s)| s.missed).map(|(id, s)| {
            s.running = false;
            id.clone()
        }).collect();
        for room in cut.iter().filter_map(|id| client.get_room(id)) {
            self.start(&room);
        }
        receiver
    }

    fn start(&mut self, room: &matrix_sdk::Room) {
        let Some(reports) = self.reports.clone() else { return };
        let Some(state) = self.scans.get_mut(room.room_id()) else { return };
        if state.missed && !state.running {
            state.running = true;
            scan(room.clone(), state.since, state.latest, state.gaps, reports);
        }
    }

    /// Deliveries were lost (the sync loop fell behind): every delivered room is read again.
    pub(crate) async fn lost(&mut self, client: &matrix_sdk::Client) {
        let known: Vec<_> = self.scans.keys().filter_map(|id| client.get_room(id)).collect();
        for room in known {
            self.skipped(&room).await;
        }
    }

    async fn skipped(&mut self, room: &matrix_sdk::Room) {
        let Some(state) = self.scans.get_mut(room.room_id()) else { return };
        // shortcut: a muted room is not read (nothing to show); unmuted, it counts from then on.
        if state.since == 0 || muted(room) {
            return;
        }
        state.gaps += 1;
        if !std::mem::replace(&mut state.missed, true) {
            store(room, scan_key(room), &(state.since, true)).await;
        }
        self.start(room);
    }

    /// Applies what a background task found; returns the room to count again.
    pub(crate) async fn apply(&mut self, client: &matrix_sdk::Client, report: Report) -> Option<OwnedRoomId> {
        match report {
            Report::Changed(id) => Some(id),
            Report::Found(id, found) => {
                let room = client.get_room(&id)?;
                let roots = self.roots(&room).await;
                let before = roots.len();
                for root in found {
                    roots.entry(root).or_default();
                }
                if roots.len() != before {
                    store(&room, key(&room), roots).await;
                }
                Some(id)
            }
            Report::NotFollowed(id, root) => {
                let room = client.get_room(&id)?;
                let roots = self.roots(&room).await;
                roots.entry(root).or_default().unfollowed = true;
                store(&room, key(&room), roots).await;
                Some(id)
            }
            Report::Scanned { room: id, gaps, until, complete } => {
                let room = client.get_room(&id)?;
                let state = self.scans.get_mut(&id)?;
                state.running = false;
                // A failed scan waits for the next delivery that skips events.
                if complete {
                    state.missed = state.gaps != gaps;
                    state.since = if state.missed { until } else { state.latest };
                    store(&room, scan_key(&room), &(state.since, state.missed)).await;
                    self.start(&room);
                }
                Some(id)
            }
        }
    }

    /// Remembers the threads replied to in a sync delivery, and reads the server's list when it skipped events.
    pub(crate) async fn note(&mut self, client: &matrix_sdk::Client, updates: &matrix_sdk::sync::RoomUpdates) {
        let now = u64::from(matrix_sdk::ruma::MilliSecondsSinceUnixEpoch::now().get());
        for (id, update) in &updates.joined {
            let events = &update.timeline.events;
            let Some(newest) = events.iter().filter_map(|e| e.timestamp()).map(|ts| u64::from(ts.get()).min(now)).max() else { continue };
            let Some(room) = client.get_room(id) else { continue };
            // Root and newest delivered reply of each thread.
            let seen: BTreeMap<_, _> = events.iter().filter_map(|e| Some((crate::notify::thread_root(e.raw())?, e.event_id()?.to_owned()))).collect();
            for (root, delivered) in &seen {
                let first = self.filled.insert(root.clone());
                if first || update.timeline.limited {
                    fill(room.clone(), root.clone(), delivered.clone(), self.reports.clone());
                }
            }
            let roots = self.roots(&room).await;
            let before = roots.len();
            for root in seen.into_keys() {
                roots.entry(root).or_default();
            }
            if roots.len() != before {
                store(&room, key(&room), roots).await;
            }
            if update.timeline.limited {
                self.skipped(&room).await;
            }
            let state = self.scans.entry(id.clone()).or_default();
            state.latest = state.latest.max(newest);
            if !state.missed && state.since != state.latest {
                state.since = state.latest;
                store(&room, scan_key(&room), &(state.since, false)).await;
            }
        }
    }

    /// `(unread, mentions)` of the room's threads: followed ones (all, on a server without subscriptions)
    /// count their notifications, unfollowed ones only their mentions, a muted room nothing. No request;
    /// `stored`: only the counts kept in the state store, no thread is loaded.
    pub(crate) async fn unread(&mut self, room: &matrix_sdk::Room, stored: bool) -> (u64, u64) {
        if silent(room) {
            return (0, 0);
        }
        let roots = self.roots(room).await;
        if roots.is_empty() {
            return (0, 0);
        }
        let mut changed = false;
        if !stored {
            for (root, count) in roots.iter_mut() {
                changed |= count.refresh(room, root).await;
            }
        }
        let client = room.client();
        let subscriptions = client.enabled_thread_subscriptions().await.unwrap_or(false);
        let read_at = unthreaded_read_at(room).await.map_or(0, |ts| ts.get().into());
        let mut total = (0, 0);
        for (root, count) in roots.iter_mut() {
            let ((unread, mentions), moved) = share(room, root, count, subscriptions, read_at).await;
            changed |= moved;
            total = (total.0 + unread, total.1 + mentions);
        }
        if changed {
            store(room, key(room), roots).await;
        }
        total
    }
}

/// The threads with something to read: an explicit «mark as read» of the room reads them too.
pub(crate) async fn unread_roots(room: &matrix_sdk::Room) -> Vec<OwnedEventId> {
    let mut out = Vec::new();
    for (root, mut count) in load::<Roots>(room, &key(room)).await {
        count.refresh(room, &root).await;
        if count.unread > 0 {
            out.push(root);
        }
    }
    out
}
