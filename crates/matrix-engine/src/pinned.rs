//! Pinned messages on top of the SDK: the data is the SDK `PinnedEventsCache` (no copy is kept
//! here), pin/unpin write `m.room.pinned_events` (`rewrite`: the list is read from the server first).
//! The pure part (order, «1/3» cycle, menu entry) is `matrix_domain::pinned`.
//!
//! UI use: `PinnedWatch::open` once per open room (the client's event cache must be on,
//! as the sync service makes it), feed the entries to a `PinnedList`, then `changed().await` in a task for
//! live updates; `may_pin` + `matrix_domain::pinned::pin_action` decide the menu entry;
//! `pin` / `unpin` run it. The jump to `PinnedList::advance()` is the usual jump-to-event.
use matrix_domain::pinned::PinnedEntry;
use matrix_sdk::{
    Client, Room,
    event_cache::{EventCacheDropHandles, EventCacheError, PinnedEventsCache},
    ruma::{EventId, OwnedEventId, RoomId, events::{StateEventType, room::{pinned_events::RoomPinnedEventsEventContent, power_levels::RoomPowerLevels}}, UserId},
};
use std::sync::Arc;
use tokio::sync::broadcast::error::RecvError;

/// Live view of a room's pinned events.
pub struct PinnedWatch {
    cache: PinnedEventsCache,
    room: Room,
    /// The ids read from the server, used while the room state has no `m.room.pinned_events` yet.
    server: Vec<OwnedEventId>,
    updates: tokio::sync::broadcast::Receiver<matrix_sdk::event_cache::TimelineVectorDiffs>,
    _handles: Arc<EventCacheDropHandles>,
}

impl PinnedWatch {
    /// Open the cache for `room_id`; returns the watch and the current pinned events.
    pub async fn open(client: &Client, room: &Room, server: Vec<OwnedEventId>) -> Result<(Self, Vec<PinnedEntry>), EventCacheError> {
        let (cache, _handles) = client.event_cache().ok_or(EventCacheError::ClientDropped)?.pinned_events(room.room_id()).await?;
        let (events, updates) = cache.subscribe().await?;
        let watch = Self { cache, room: room.clone(), server, updates, _handles };
        let entries = entries(&events, &watch.ids());
        Ok((watch, entries))
    }

    /// The pinned ids: the room state's, or the server's while the state is not known yet. The cache also holds the events
    /// related to a pin (reactions, edits): only these ids are entries.
    pub fn ids(&self) -> Vec<OwnedEventId> {
        self.room.pinned_event_ids().unwrap_or_else(|| self.server.clone())
    }

    /// Waits for the cache to change and returns the full current list (feed it to
    /// `PinnedList::set`). None: the cache is gone, stop watching.
    pub async fn changed(&mut self) -> Option<Vec<PinnedEntry>> {
        match self.updates.recv().await {
            Ok(_) | Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return None,
        }
        // The diff is only a trigger: re-reading the SDK snapshot keeps the SDK the single source.
        let (events, rx) = self.cache.subscribe().await.ok()?;
        self.updates = rx;
        Some(entries(&events, &self.ids()))
    }
}

fn entries(events: &[matrix_sdk::deserialized_responses::TimelineEvent], ids: &[OwnedEventId]) -> Vec<PinnedEntry> {
    use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent as M, AnySyncTimelineEvent as T, room::message::{MessageType as K, Relation}};
    use matrix_domain::pinned::PinKind;
    let say = |entry: &mut PinnedEntry, k: &K| {
        entry.text = match k {
            K::Image(c) => c.caption().unwrap_or_default().to_owned(),
            K::File(c) => c.filename().to_owned(),
            other => other.body().to_owned(),
        };
        entry.kind = match k { K::Image(_) => PinKind::Image, K::File(_) => PinKind::File, _ => PinKind::Text };
    };
    // The latest edit that the cache holds (it carries the pin's edits with it); only the sender's own count.
    let mut edits = std::collections::HashMap::new();
    for e in events {
        if let Ok(T::MessageLike(M::RoomMessage(m))) = e.raw().deserialize() && let Some(m) = m.as_original() && let Some(Relation::Replacement(r)) = &m.content.relates_to {
            let at = (m.origin_server_ts, r.new_content.msgtype.clone());
            edits.entry((r.event_id.clone(), m.sender.clone())).and_modify(|old: &mut (_, _)| if at.0 > old.0 { *old = at.clone() }).or_insert(at);
        }
    }
    events
        .iter()
        .filter(|e| e.event_id().is_some_and(|id| ids.iter().any(|i| i.as_str() == id.as_str())))
        .filter_map(|e| {
            let id = e.event_id()?;
            let mut entry = PinnedEntry { event_id: id.to_string(), ts: e.timestamp().map_or(0, |t| t.get().into()), ..Default::default() };
            // An encrypted event pins without text; a redacted one keeps its type and is «deleted» all the same.
            match e.raw().deserialize() {
                Ok(T::MessageLike(M::RoomMessage(m))) => {
                    entry.sender = m.sender().to_string();
                    match m.as_original() {
                        Some(m) => match edits.get(&(id.to_owned(), m.sender.clone())) {
                            Some((_, k)) => say(&mut entry, k),
                            None => say(&mut entry, &m.content.msgtype),
                        },
                        None => entry.kind = PinKind::Deleted,
                    }
                }
                Ok(T::MessageLike(M::RoomEncrypted(m))) if m.as_original().is_none() => {
                    entry.sender = m.sender().to_string();
                    entry.kind = PinKind::Deleted;
                }
                _ => {}
            }
            Some(entry)
        })
        .collect()
}

/// May `user` send `m.room.pinned_events` under these power levels.
pub fn can_pin(levels: &RoomPowerLevels, user: &UserId) -> bool {
    levels.user_can_send_state(user, StateEventType::RoomPinnedEvents)
}

/// Whether the signed-in user may pin here; false when the levels or the user are unknown.
pub async fn may_pin(client: &Client, room: &Room) -> bool {
    match (room.power_levels().await, client.user_id()) {
        (Ok(levels), Some(me)) => can_pin(&levels, me),
        _ => false,
    }
}

/// The watching task of `follow`; dropping it stops the task.
pub struct Following(pub(crate) tokio::task::JoinHandle<()>);

impl Drop for Following {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The running sync's room list service (`None` until it exists).
pub type RoomListSlot = tokio::sync::watch::Receiver<Option<Arc<matrix_sdk_ui::RoomListService>>>;

/// Drops the room subscription (no room is open).
pub async fn unsubscribe(slot: &RoomListSlot) {
    let service = slot.borrow().clone();
    if let Some(service) = service {
        service.set_room_subscriptions(&[]).await;
    }
}

/// The pins as the server has them (`/state`, then each event): the first answer, before the sync service is up and the room's
/// subscription has brought the state to the SDK cache (tens of seconds after the start, the bar would stay empty meanwhile).
async fn from_server(room: &Room) -> (Vec<OwnedEventId>, Vec<PinnedEntry>) {
    use futures_util::StreamExt;
    let Ok(Some(ids)) = room.load_pinned_events().await else { return Default::default() };
    // shortcut: the SDK's own limit is 100 pins and 10 requests at once; the cache replaces this list as soon as it has the state.
    let events: Vec<_> = futures_util::stream::iter(ids.iter().rev().take(100).cloned().map(|id| async move { room.load_or_fetch_event(&id, None).await.ok() }))
        .buffer_unordered(10)
        .filter_map(std::future::ready)
        .collect()
        .await;
    let entries = entries(&events, &ids);
    (ids, entries)
}

/// Follows the pinned events of `scope` and sends the list (with the pin right) once and after every change,
/// as `OperationResult::Pinned`; abort the handle to stop (then `unsubscribe` or follow another room). Ends by itself when the room or its cache is gone.
pub fn follow(client: Client, account: matrix_domain::AccountId, scope: matrix_domain::RoomScope, out: tokio::sync::mpsc::UnboundedSender<crate::operations::OperationResult>, mut rooms: RoomListSlot) -> Following {
    Following(tokio::spawn(async move {
        let Some(room) = (scope.account_id == account).then(|| RoomId::parse(scope.room_id.as_str()).ok()).flatten().and_then(|id| client.get_room(&id)) else { return };
        // The room subscription (it waits for the sync service) runs alongside the server's list, not after it.
        // Only a subscribed room carries `m.room.pinned_events` in its sliding-sync required state; the call replaces the previous subscription.
        let room_id = room.room_id().to_owned();
        let seeding = async {
            let (server, seed) = from_server(&room).await;
            let shown: Vec<String> = seed.iter().map(|e| e.event_id.clone()).collect();
            if !seed.is_empty() && out.send(crate::operations::OperationResult::Pinned { scope: scope.clone(), entries: seed, may_pin: may_pin(&client, &room).await }).is_err() {
                return None;
            }
            Some((server, shown))
        };
        let (seeded, subscribed) = subscribe_alongside(&mut rooms, |service| async move { service.set_room_subscriptions(&[&room_id]).await }, seeding).await;
        let (Some((server, mut shown)), Some(())) = (seeded, subscribed) else { return };
        let Ok((mut watch, mut entries)) = PinnedWatch::open(&client, &room, server).await else { return };
        loop {
            // Pins that are known (state or server) but whose events the cache has not loaded yet (it answers empty while it reloads from the network)
            // are «not there yet», not «nothing pinned»: an empty list would wipe the bar until the reload ends.
            if !hold_back(&entries, &shown, &watch.ids()) {
                shown = entries.iter().map(|e| e.event_id.clone()).collect();
                let may_pin = may_pin(&client, &room).await;
                if out.send(crate::operations::OperationResult::Pinned { scope: scope.clone(), entries, may_pin }).is_err() {
                    return;
                }
            }
            match watch.changed().await {
                Some(next) => entries = next,
                None => return,
            }
        }
    }))
}

/// Runs `other` and, once the slot holds a service, `apply` on it, both in the caller's task: no inner task outlives an abort of `follow`,
/// so a closed room can never subscribe after the one that replaced it. None: the slot's sender is gone.
async fn subscribe_alongside<S: Clone, T, F: std::future::Future<Output = ()>>(rooms: &mut tokio::sync::watch::Receiver<Option<S>>, apply: impl FnOnce(S) -> F, other: impl std::future::Future<Output = T>) -> (T, Option<()>) {
    let subscribe = async {
        let service = rooms.wait_for(Option::is_some).await.ok()?.clone()?;
        apply(service).await;
        Some(())
    };
    tokio::join!(other, subscribe)
}

/// An empty list is not sent while one of the ids on show is still pinned (the cache is reloading); when none of them is, it is the truth.
fn hold_back(entries: &[PinnedEntry], shown: &[String], ids: &[OwnedEventId]) -> bool {
    entries.is_empty() && ids.iter().any(|i| shown.iter().any(|s| s == i.as_str()))
}

/// Pin (`on`) or unpin one event, with the usual 20 s limit. Already in the wanted state is success.
pub async fn set(client: &Client, account: matrix_domain::AccountId, scope: &matrix_domain::RoomScope, event_id: &str, on: bool) -> Result<(), crate::operations::OperationError> {
    use crate::operations::OperationError as E;
    let room = (scope.account_id == account).then(|| RoomId::parse(scope.room_id.as_str()).ok()).flatten().ok_or(E::WrongScope)?;
    let room = client.get_room(&room).ok_or(E::Unavailable)?;
    let event = EventId::parse(event_id).map_err(|_| E::InvalidInput)?;
    let call = async { if on { pin(&room, &event).await } else { unpin(&room, &event).await } };
    tokio::time::timeout(std::time::Duration::from_secs(20), call).await.map_err(|_| E::Transport)?.map(drop).map_err(|e| crate::operations::classify(&e))
}

/// Pin; Ok(false) when it already was pinned.
pub async fn pin(room: &Room, event_id: &EventId) -> matrix_sdk::Result<bool> {
    rewrite(room, event_id, true).await
}

/// Unpin; Ok(false) when it was not pinned.
pub async fn unpin(room: &Room, event_id: &EventId) -> matrix_sdk::Result<bool> {
    rewrite(room, event_id, false).await
}

/// The list after pinning/unpinning `id`; None when it is already in the wanted state.
fn changed_list(mut list: Vec<OwnedEventId>, id: &EventId, on: bool) -> Option<Vec<OwnedEventId>> {
    let at = list.iter().position(|e| e == id);
    match (on, at) {
        (true, None) => list.push(id.to_owned()),
        (false, Some(at)) => drop(list.remove(at)),
        _ => return None,
    }
    Some(list)
}

// shortcut: `Room::pin_event`/`unpin_event` edit the list kept in the local room state, which lags the server until the next sync:
// two quick pins (or unpins) overwrite each other. The list is read from the server each time; one request more, no lost entry.
// Upgrade to the SDK calls when they read the server state.
async fn rewrite(room: &Room, id: &EventId, on: bool) -> matrix_sdk::Result<bool> {
    let list = room.load_pinned_events().await?.unwrap_or_default();
    let Some(list) = changed_list(list, id, on) else { return Ok(false) };
    room.send_state_event(RoomPinnedEventsEventContent::new(list)).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::{Int, UserId, events::{TimelineEventType, room::power_levels::*}, room_version_rules::AuthorizationRules};

    fn levels(pinned_needs: Option<i32>, users: &[(&str, i32)]) -> RoomPowerLevels {
        let rules = AuthorizationRules::V10;
        let mut c = RoomPowerLevelsEventContent::new(&rules);
        for (u, l) in users {
            c.users.insert(UserId::parse(*u).unwrap(), Int::from(*l));
        }
        if let Some(n) = pinned_needs {
            c.events.insert(TimelineEventType::RoomPinnedEvents, Int::from(n));
        }
        RoomPowerLevels::new(c.into(), &rules, [])
    }

    fn event(id: &str, ts: u64, sender: &str, content: serde_json::Value, kind: &str) -> matrix_sdk::deserialized_responses::TimelineEvent {
        let raw = serde_json::json!({"event_id": id, "origin_server_ts": ts, "sender": sender, "type": kind, "content": content});
        matrix_sdk::deserialized_responses::TimelineEvent::from_plaintext(matrix_sdk::ruma::serde::Raw::new(&raw).unwrap().cast_unchecked())
    }

    #[test]
    fn only_the_pinned_ids_are_entries_and_the_latest_edit_is_the_text() {
        let msg = |b: &str| serde_json::json!({"msgtype": "m.text", "body": b});
        let edit = |id: &str, ts, by: &str, b: &str| event(id, ts, by, serde_json::json!({"msgtype": "m.text", "body": format!("* {b}"), "m.new_content": msg(b), "m.relates_to": {"rel_type": "m.replace", "event_id": "$p"}}), "m.room.message");
        let events = [
            event("$p", 1, "@a:x", msg("orig"), "m.room.message"),
            event("$r", 2, "@b:x", serde_json::json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": "$p", "key": "👍"}}), "m.reaction"),
            edit("$e1", 3, "@a:x", "uno"),
            edit("$e2", 4, "@a:x", "due"),
            edit("$e3", 5, "@b:x", "intruso"), // not the sender's: ignored
            event("$q", 0, "@a:x", msg("other"), "m.room.message"),
        ];
        let ids = [EventId::parse("$p").unwrap()];
        let got = entries(&events, &ids);
        assert_eq!(got.iter().map(|e| (e.event_id.as_str(), e.sender.as_str(), e.text.as_str())).collect::<Vec<_>>(), [("$p", "@a:x", "due")]);
        assert!(entries(&events, &[]).is_empty());
        // A redacted event of an encrypted room stays `m.room.encrypted`: same answer as in a clear one.
        for kind in ["m.room.message", "m.room.encrypted"] {
            let gone = matrix_sdk::deserialized_responses::TimelineEvent::from_plaintext(matrix_sdk::ruma::serde::Raw::new(&serde_json::json!({
                "event_id": "$d", "origin_server_ts": 1, "sender": "@a:x", "type": kind, "content": {},
                "unsigned": {"redacted_because": {"type": "m.room.redaction", "event_id": "$z", "sender": "@a:x", "origin_server_ts": 2, "content": {}}},
            })).unwrap().cast_unchecked());
            let ids = [EventId::parse("$d").unwrap()];
            assert_eq!(entries(&[gone], &ids).iter().map(|e| (e.sender.as_str(), e.kind)).collect::<Vec<_>>(), [("@a:x", matrix_domain::pinned::PinKind::Deleted)], "{kind}");
        }
    }

    #[tokio::test]
    async fn a_closed_room_never_replaces_the_open_rooms_subscription() {
        let (tx, rx) = tokio::sync::watch::channel(None::<u8>);
        let applied = Arc::new(std::sync::Mutex::new(Vec::new()));
        let follow = |room: &'static str| {
            let (mut rx, applied) = (rx.clone(), applied.clone());
            Following(tokio::spawn(async move { subscribe_alongside(&mut rx, move |_| async move { applied.lock().unwrap().push(room) }, std::future::pending::<()>()).await; }))
        };
        let a = follow("A");
        tokio::task::yield_now().await;
        drop(a);
        let _b = follow("B");
        tokio::task::yield_now().await;
        tx.send(Some(1)).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(*applied.lock().unwrap(), ["B"]);
    }

    #[test]
    fn the_bar_follows_the_server_when_no_shown_pin_is_left() {
        let id = |s: &str| EventId::parse(format!("${s}")).unwrap();
        let entry = |s: &str| PinnedEntry { event_id: format!("${s}"), ..Default::default() };
        // the pin on show is still pinned, the cache is reloading: keep the bar
        assert!(hold_back(&[], &["$a".into()], &[id("a")]));
        // replaced by pins this member cannot read: say «nothing»
        assert!(!hold_back(&[], &["$a".into()], &[id("b")]));
        assert!(!hold_back(&[], &["$a".into()], &[]));
        assert!(!hold_back(&[entry("b")], &["$a".into()], &[id("b")]));
    }

    #[test]
    fn pin_permission_follows_the_pinned_events_level() {
        let u = |s| UserId::parse(s).unwrap();
        // default: state events need 50
        let pl = levels(None, &[("@mod:x", 50)]);
        assert!(can_pin(&pl, &u("@mod:x")));
        assert!(!can_pin(&pl, &u("@member:x")));
        // room opened pinning to everyone / reserved to admins
        assert!(can_pin(&levels(Some(0), &[]), &u("@member:x")));
        assert!(!can_pin(&levels(Some(100), &[("@mod:x", 50)]), &u("@mod:x")));
    }

    #[test]
    fn missing_permission_hides_the_entry() {
        use matrix_domain::pinned::pin_action;
        let pl = levels(None, &[]);
        let me = UserId::parse("@member:x").unwrap();
        assert_eq!(pin_action(can_pin(&pl, &me), false), None);
        assert_eq!(pin_action(can_pin(&pl, &me), true), None);
    }

    #[test]
    fn quick_pins_keep_every_entry_and_the_last_unpin_empties() {
        let id = |s: &str| EventId::parse(format!("${s}")).unwrap();
        let list = changed_list(vec![id("a")], &id("b"), true).unwrap();
        let list = changed_list(list, &id("c"), true).unwrap();
        assert_eq!(list, [id("a"), id("b"), id("c")]);
        assert_eq!(changed_list(list.clone(), &id("b"), true), None);
        assert_eq!(changed_list(list, &id("d"), false), None);
        let list = changed_list(vec![id("a")], &id("a"), false).unwrap();
        assert!(list.is_empty());
    }
}
