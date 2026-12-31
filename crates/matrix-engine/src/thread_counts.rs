//! Reply counts of thread roots, asked to the server (the bundled summary of the root event) and kept
//! in memory. Only the roots a view shows are asked; the pages read the cache alone.
use matrix_sdk::ruma::{EventId, OwnedEventId, OwnedRoomId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FRESH: Duration = Duration::from_secs(600);
const RETRY: [Duration; 3] = [Duration::from_secs(30), Duration::from_secs(120), Duration::from_secs(600)];
const AT_ONCE: usize = 4;

/// What the SDK knows of a thread (replies counted, newest event): it changes when a reply arrives.
pub(crate) type Signature = (u32, Option<OwnedEventId>);
type Key = (OwnedRoomId, OwnedEventId);

pub(crate) enum State {
    InFlight { tries: usize },
    Known(u32, Instant),
    Failed { tries: usize, retry_at: Instant },
}

#[derive(Clone)]
pub(crate) struct ThreadCounts {
    map: Arc<Mutex<HashMap<Key, (Signature, State)>>>,
    slots: Arc<tokio::sync::Semaphore>,
}

impl Default for ThreadCounts {
    fn default() -> Self {
        Self { map: Default::default(), slots: Arc::new(tokio::sync::Semaphore::new(AT_ONCE)) }
    }
}

pub(crate) async fn signature(room: &matrix_sdk::Room, root: &EventId) -> Signature {
    let info = match room.client().event_cache() {
        Some(cache) => cache.thread_info(room.room_id(), root).await.ok().flatten(),
        None => None,
    };
    info.map_or((0, None), |i| (i.number_of_replies, i.latest_event))
}

impl ThreadCounts {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<Key, (Signature, State)>> {
        self.map.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The ignore list changed: the server counts other replies now.
    pub(crate) fn clear(&self) {
        self.map().clear();
    }

    pub(crate) fn cached(&self, key: &Key, sig: &Signature, now: Instant) -> Option<u32> {
        match self.map().get(key) {
            Some((s, State::Known(n, at))) if s == sig && now.duration_since(*at) < FRESH => Some(*n),
            _ => None,
        }
    }

    /// True when the caller has to ask the server now; the root is then in flight until `store`.
    pub(crate) fn claim(&self, key: &Key, sig: &Signature, now: Instant) -> bool {
        let mut map = self.map();
        let tries = match map.get(key) {
            Some((_, State::InFlight { .. })) => return false,
            Some((s, State::Known(_, at))) if s == sig && now.duration_since(*at) < FRESH => return false,
            Some((s, State::Failed { tries, retry_at })) if s == sig => {
                if *tries >= RETRY.len() || now < *retry_at {
                    return false;
                }
                *tries
            }
            _ => 0,
        };
        map.insert(key.clone(), (sig.clone(), State::InFlight { tries }));
        true
    }

    /// `Ok(None)` or zero: the server has no summary for this root, not asked again until a new reply.
    pub(crate) fn store(&self, key: &Key, answer: Result<Option<u32>, ()>, now: Instant) {
        let mut map = self.map();
        let Some((_, state)) = map.get_mut(key) else { return };
        let tries = match state {
            State::InFlight { tries } => *tries,
            _ => 0,
        };
        *state = match answer {
            Ok(Some(n)) if n > 0 => State::Known(n, now),
            Ok(_) => State::Failed { tries: RETRY.len(), retry_at: now },
            Err(()) => State::Failed { tries: tries + 1, retry_at: now + RETRY[tries.min(RETRY.len() - 1)] },
        };
    }

    /// The server's count: from the cache, else one request for the root event (nothing is written to the SDK's store).
    pub(crate) async fn fetch(&self, room: &matrix_sdk::Room, root: &EventId) -> Option<u32> {
        let key = (room.room_id().to_owned(), root.to_owned());
        // Twice: a reply that came while the server was asked makes the first answer old.
        for _ in 0..2 {
            if !self.claim(&key, &signature(room, root).await, Instant::now()) {
                break;
            }
            let _slot = self.slots.acquire().await.ok()?;
            let answer = room.event(root, None).await.map(|e| e.thread_summary().map(|s| s.num_replies)).map_err(|_| ());
            self.store(&key, answer, Instant::now());
        }
        self.cached(&key, &signature(room, root).await, Instant::now())
    }
}
