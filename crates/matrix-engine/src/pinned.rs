//! Pinned messages on top of the SDK: the data is the SDK `PinnedEventsCache` (no copy is kept
//! here), pin/unpin write `m.room.pinned_events` through `Room::pin_event` / `unpin_event`.
//! The pure part (order, «1/3» cycle, menu entry) is `matrix_domain::pinned`.
//!
//! UI use: `PinnedWatch::open` once per open room (needs `client.event_cache().subscribe()` done,
//! as the app does at start), feed the entries to a `PinnedList`, then `changed().await` in a task for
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
    updates: tokio::sync::broadcast::Receiver<matrix_sdk::event_cache::TimelineVectorDiffs>,
    _handles: Arc<EventCacheDropHandles>,
}

impl PinnedWatch {
    /// Open the cache for `room_id`; returns the watch and the current pinned events.
    pub async fn open(client: &Client, room_id: &RoomId) -> Result<(Self, Vec<PinnedEntry>), EventCacheError> {
        let (cache, _handles) = client.event_cache().pinned_events(room_id).await?;
        let (events, updates) = cache.subscribe().await?;
        let entries = entries(&events);
        Ok((Self { cache, updates, _handles }, entries))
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
        Some(entries(&events))
    }
}

fn entries(events: &[matrix_sdk::deserialized_responses::TimelineEvent]) -> Vec<PinnedEntry> {
    use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent as M, AnySyncTimelineEvent as T, room::message::MessageType as K};
    events
        .iter()
        .filter_map(|e| {
            let mut entry = PinnedEntry { event_id: e.event_id()?.to_string(), ts: e.timestamp().map_or(0, |t| t.get().into()), ..Default::default() };
            // shortcut: the original content (an edit shows after the next sync of the cache); an encrypted event pins without text.
            if let Ok(T::MessageLike(M::RoomMessage(m))) = e.raw().deserialize() && let Some(m) = m.as_original() {
                entry.sender = m.sender.to_string();
                entry.text = match &m.content.msgtype {
                    K::Image(c) => c.caption().unwrap_or_default().to_owned(),
                    K::File(c) => c.filename().to_owned(),
                    other => other.body().to_owned(),
                };
                entry.kind = match &m.content.msgtype {
                    K::Image(_) => matrix_domain::pinned::PinKind::Image,
                    K::File(_) => matrix_domain::pinned::PinKind::File,
                    _ => matrix_domain::pinned::PinKind::Text,
                };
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
pub struct Following(tokio::task::JoinHandle<()>);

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
async fn from_server(room: &Room) -> Vec<PinnedEntry> {
    use futures_util::StreamExt;
    let Ok(Some(ids)) = room.load_pinned_events().await else { return Vec::new() };
    // shortcut: the SDK's own limit is 100 pins and 10 requests at once; the cache replaces this list as soon as it has the state.
    let events: Vec<_> = futures_util::stream::iter(ids.into_iter().rev().take(100).map(|id| async move { room.load_or_fetch_event(&id, None).await.ok() }))
        .buffer_unordered(10)
        .filter_map(std::future::ready)
        .collect()
        .await;
    entries(&events)
}

/// Follows the pinned events of `scope` and sends the list (with the pin right) once and after every change,
/// as `OperationResult::Pinned`; abort the handle to stop (then `unsubscribe` or follow another room). Ends by itself when the room or its cache is gone.
pub fn follow(client: Client, account: matrix_domain::AccountId, scope: matrix_domain::RoomScope, out: tokio::sync::mpsc::UnboundedSender<crate::operations::OperationResult>, mut rooms: RoomListSlot) -> Following {
    Following(tokio::spawn(async move {
        let Some(room) = (scope.account_id == account).then(|| RoomId::parse(scope.room_id.as_str()).ok()).flatten().and_then(|id| client.get_room(&id)) else { return };
        let seed = from_server(&room).await;
        let seeded = !seed.is_empty();
        if seeded && out.send(crate::operations::OperationResult::Pinned { scope: scope.clone(), entries: seed, may_pin: may_pin(&client, &room).await }).is_err() {
            return;
        }
        // Only a subscribed room carries `m.room.pinned_events` in its sliding-sync required state; the call replaces the previous subscription.
        let Ok(service) = rooms.wait_for(Option::is_some).await.map(|s| s.clone()) else { return };
        if let Some(service) = service {
            service.set_room_subscriptions(&[room.room_id()]).await;
        }
        let Ok((mut watch, mut entries)) = PinnedWatch::open(&client, room.room_id()).await else { return };
        loop {
            // An empty cache whose room has not had the state yet is «not known», not «nothing pinned»: it must not wipe the server's list.
            if !(seeded && entries.is_empty() && room.pinned_event_ids().is_none()) {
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
