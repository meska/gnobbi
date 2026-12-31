//! Unread thread replies in the room's badge. The SDK leaves them out of the room's counters and keeps
//! them per thread, but has no list of a room's threads: the roots seen in sync are remembered in the
//! state store and their counters read from the event cache. No request beyond a missing subscription.
use matrix_sdk::ruma::{EventId, OwnedEventId, OwnedRoomId, events::receipt};
use std::collections::{BTreeMap, BTreeSet};

/// Roots per room with replies to count, a copy of the state store's.
// shortcut: only threads with a reply delivered by this client's sync are known; older ones join at their next reply.
#[derive(Default)]
pub(crate) struct Index {
    rooms: BTreeMap<OwnedRoomId, BTreeSet<OwnedEventId>>,
    /// Threads already filled since start.
    filled: BTreeSet<OwnedEventId>,
}

fn key(room: &matrix_sdk::Room) -> Vec<u8> {
    format!("gnobbi.thread_roots.{}", room.room_id()).into_bytes()
}

async fn stored(room: &matrix_sdk::Room) -> BTreeSet<OwnedEventId> {
    let bytes = room.client().state_store().get_custom_value(&key(room)).await.ok().flatten();
    bytes.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

async fn save(room: &matrix_sdk::Room, roots: &BTreeSet<OwnedEventId>) {
    let Ok(bytes) = serde_json::to_vec(roots) else { return };
    if let Err(e) = room.client().state_store().set_custom_value_no_read(&key(room), bytes).await {
        tracing::warn!("save thread roots: {e}");
    }
}

async fn counters(room: &matrix_sdk::Room, root: &EventId) -> Option<(matrix_sdk::event_cache::ThreadEventCache, u64, u64, u64)> {
    let client = room.client();
    let (cache, _) = client.event_cache()?.thread(room.room_id(), root).await.ok()?;
    let read = cache.read_receipts().await.ok()?;
    Some((cache, read.num_unread, read.num_notifications, read.num_mentions))
}

/// An unthreaded receipt (another client's) reads every thread up to its time; the SDK's thread counter ignores it.
async fn read_unthreaded(room: &matrix_sdk::Room, cache: &matrix_sdk::event_cache::ThreadEventCache) -> bool {
    let Some(me) = room.client().user_id().map(ToOwned::to_owned) else { return false };
    let mut read_at = None;
    for kind in [receipt::ReceiptType::Read, receipt::ReceiptType::ReadPrivate] {
        if let Ok(Some((_, r))) = room.load_user_receipt(kind, &receipt::ReceiptThread::Unthreaded, &me).await {
            read_at = read_at.max(r.ts);
        }
    }
    if read_at.is_none() {
        return false;
    }
    let Ok((events, _subscriber)) = cache.subscribe().await else { return false };
    events.last().and_then(|e| e.timestamp()).is_some_and(|latest| Some(latest) <= read_at)
}

/// One page of a thread into its cache, once the delivered event is there. A limited sync carries only the
/// newest events (one per room in the list), and after a restart only the newest saved chunk is loaded: without
/// this the counters miss the other replies. Spawned: the sync never waits for it.
fn fill(room: matrix_sdk::Room, root: OwnedEventId, delivered: OwnedEventId) {
    tokio::spawn(async move {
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
    });
}

impl Index {
    async fn roots(&mut self, room: &matrix_sdk::Room) -> &mut BTreeSet<OwnedEventId> {
        if !self.rooms.contains_key(room.room_id()) {
            // Once per start, the threads read to the end are forgotten: a new reply brings them back.
            let mut roots = stored(room).await;
            let before = roots.len();
            for root in roots.clone() {
                if counters(room, &root).await.is_some_and(|c| c.1 == 0) {
                    roots.remove(&root);
                }
            }
            if roots.len() != before {
                save(room, &roots).await;
            }
            self.rooms.insert(room.room_id().to_owned(), roots);
        }
        self.rooms.get_mut(room.room_id()).expect("inserted above")
    }

    /// Remembers the threads replied to in a sync delivery.
    pub(crate) async fn note(&mut self, client: &matrix_sdk::Client, updates: &matrix_sdk::sync::RoomUpdates) {
        for (id, update) in &updates.joined {
            // Root and newest delivered reply of each thread.
            let seen: BTreeMap<_, _> = update.timeline.events.iter().filter_map(|e| Some((crate::notify::thread_root(e.raw())?, e.event_id()?.to_owned()))).collect();
            if seen.is_empty() {
                continue;
            }
            let Some(room) = client.get_room(id) else { continue };
            for (root, delivered) in &seen {
                let first = self.filled.insert(root.clone());
                if first || update.timeline.limited {
                    fill(room.clone(), root.clone(), delivered.clone());
                }
            }
            let roots = self.roots(&room).await;
            let before = roots.len();
            roots.extend(seen.into_keys());
            if roots.len() != before {
                save(&room, roots).await;
            }
        }
    }

    /// `(unread, mentions)` of the room's threads: followed ones (all, on a server without subscriptions)
    /// count their notifications, unfollowed ones only their mentions, a muted room nothing.
    pub(crate) async fn unread(&mut self, room: &matrix_sdk::Room) -> (u64, u64) {
        use matrix_sdk::notification_settings::RoomNotificationMode;
        if room.state() != matrix_sdk::RoomState::Joined || room.cached_user_defined_notification_mode() == Some(RoomNotificationMode::Mute) {
            return (0, 0);
        }
        let roots = self.roots(room).await;
        if roots.is_empty() {
            return (0, 0);
        }
        let subscriptions = room.client().enabled_thread_subscriptions().await.unwrap_or(false);
        let mut total = (0, 0);
        for root in roots.iter() {
            let Some((cache, _, notifications, mentions)) = counters(room, root).await else { continue };
            if (notifications == 0 && mentions == 0) || read_unthreaded(room, &cache).await {
                continue;
            }
            // Unknown (a failed or slow lookup) counts, as in the notifications.
            let followed = !subscriptions
                || !matches!(tokio::time::timeout(std::time::Duration::from_secs(2), room.load_or_fetch_thread_subscription(root)).await, Ok(Ok(None)));
            total.0 += if followed { notifications } else { mentions };
            total.1 += mentions;
        }
        total
    }
}

/// The threads with something to read: an explicit «mark as read» of the room reads them too.
pub(crate) async fn unread_roots(room: &matrix_sdk::Room) -> Vec<OwnedEventId> {
    let mut out = Vec::new();
    for root in stored(room).await {
        if counters(room, &root).await.is_some_and(|c| c.1 > 0) {
            out.push(root);
        }
    }
    out
}
