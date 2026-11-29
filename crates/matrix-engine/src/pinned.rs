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
    ruma::{EventId, RoomId, events::{StateEventType, room::power_levels::RoomPowerLevels}, UserId},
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
    events
        .iter()
        .filter_map(|e| Some(PinnedEntry { event_id: e.event_id()?.to_string(), ts: e.timestamp().map_or(0, |t| t.get().into()) }))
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

/// Pin; Ok(false) when it already was pinned.
pub async fn pin(room: &Room, event_id: &EventId) -> matrix_sdk::Result<bool> {
    room.pin_event(event_id).await
}

/// Unpin; Ok(false) when it was not pinned.
pub async fn unpin(room: &Room, event_id: &EventId) -> matrix_sdk::Result<bool> {
    room.unpin_event(event_id).await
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
}
