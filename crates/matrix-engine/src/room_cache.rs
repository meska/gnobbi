//! Debug mode, «Cache» in room info: what the SDK keeps for one room, read from the local stores only (no request).
/// One known event: its id and its server time in ms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownEvent {
    pub event_id: String,
    pub ts: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomCache {
    /// Events the event cache holds in memory for the room.
    pub in_memory: usize,
    /// Events saved in the event cache store for the room.
    pub on_disk: usize,
    /// Oldest and newest saved event (the in-memory ones when nothing is saved).
    pub first: Option<KnownEvent>,
    pub last: Option<KnownEvent>,
    /// Back-pagination token of the saved history (the gap before the oldest saved event).
    pub back_token: bool,
    /// The sync token of the client; sliding sync does not set one, so it is usually absent.
    pub forward_token: bool,
    /// The room start was reached (`None`: the cache has no answer yet).
    pub start_reached: Option<bool>,
    /// Messages in the room's local search index (`None`: nothing indexed).
    pub indexed: Option<u64>,
}

/// The first and last event of `events` (oldest first), as shown.
#[cfg(feature = "sdk")]
fn ends(events: &[matrix_sdk::deserialized_responses::TimelineEvent]) -> (Option<KnownEvent>, Option<KnownEvent>) {
    let known = |e: &matrix_sdk::deserialized_responses::TimelineEvent| {
        Some(KnownEvent { event_id: e.event_id()?.to_string(), ts: e.timestamp().map(|t| u64::from(t.0)) })
    };
    (events.iter().find_map(known), events.iter().rev().find_map(known))
}

/// Reached is only in memory: after a restart it is `false` with the whole history on disk, so «no older page» (no back token) is not proof of «No».
fn start_of_history(reached: Option<bool>, back_token: bool) -> Option<bool> {
    match (reached, back_token) {
        (Some(true), _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

/// The cache of `scope`; `None` when it is not a room of this account.
#[cfg(feature = "sdk")]
pub(crate) async fn room_cache(client: &matrix_sdk::Client, account: matrix_domain::AccountId, scope: &matrix_domain::RoomScope) -> Option<RoomCache> {
    use matrix_sdk::event_cache::PaginationStatus;
    let id = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok().filter(|_| scope.account_id == account)?;
    let room = client.get_room(&id)?;
    let (memory, start_reached) = match client.event_cache() {
        Some(cache) => match cache.room(&id).await {
            Ok((cache, _keep)) => (
                cache.events().await.unwrap_or_default(),
                match cache.pagination().status().get() {
                    PaginationStatus::Idle { hit_timeline_start } => Some(hit_timeline_start),
                    PaginationStatus::Paginating => None,
                },
            ),
            Err(_) => (Vec::new(), None),
        },
        None => (Vec::new(), None),
    };
    let (saved, _hole, older) = crate::room_sync::stored_events(client, &id).await.unwrap_or_default();
    let (first, last) = if saved.is_empty() { ends(&memory) } else { ends(&saved) };
    Some(RoomCache {
        in_memory: memory.len(),
        on_disk: saved.len(),
        first,
        last,
        back_token: older.is_some(),
        forward_token: matches!(client.state_store().get_kv_data(matrix_sdk::store::StateStoreDataKey::SyncToken).await, Ok(Some(_))),
        start_reached: start_of_history(start_reached, older.is_some()),
        indexed: room.indexed_message_count().await,
    })
}

#[cfg(test)]
mod tests {
    use super::start_of_history;

    #[test]
    fn start_of_history_is_yes_no_or_unknown() {
        assert_eq!(start_of_history(Some(true), false), Some(true));
        assert_eq!(start_of_history(Some(true), true), Some(true));
        assert_eq!(start_of_history(Some(false), true), Some(false));
        assert_eq!(start_of_history(None, true), Some(false));
        // After a restart: nothing older to fetch but the flag is gone, so not «No».
        assert_eq!(start_of_history(Some(false), false), None);
        assert_eq!(start_of_history(None, false), None);
    }
}
