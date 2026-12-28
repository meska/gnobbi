//! Gnobbi: courtesy towards each homeserver, shared by every client of the process that talks to it: bounded parallel
//! reads, a common pause after a `429`, and requests let through one at a time when the pause ends.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, MutexGuard},
    time::Duration,
};

use ruma::api::{
    EndpointError as _,
    error::{Error as ApiError, ErrorKind, RetryAfter},
};
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    time::{Instant, sleep, sleep_until},
};
use tracing::warn;

/// Like a browser per host. Sync and writes have no cap, so a queue of downloads never holds them up.
const MEDIA_PARALLEL: usize = 6;
const READ_PARALLEL: usize = 8;
/// After a pause, for this long, each lane lets one request through every [`SPACING`].
const RECOVERY: Duration = Duration::from_secs(10);
const SPACING: Duration = Duration::from_millis(200);
/// Without an indication from the server: 2, 4, 8, ... seconds, up to this.
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// A server cannot silence an account for longer than this in one answer.
const MAX_PAUSE: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy)]
pub(super) enum Lane {
    Other,
    Read,
    Media,
}

/// Also tells whether the request can be sent again after a `429` without surprising the caller: reads and syncs.
pub(super) fn lane(method: &http::Method, path: &str) -> (Lane, bool) {
    if path.ends_with("/sync") {
        (Lane::Other, true)
    } else if method != http::Method::GET {
        (Lane::Other, false)
    } else if path.contains("/media/") {
        (Lane::Media, true)
    } else {
        (Lane::Read, true)
    }
}

/// Synapse limits these per action and per user (a second presence update within 10 s is refused): the caller handles
/// the refusal, and it says nothing about the rest of the traffic.
pub(super) fn pauses_the_server(path: &str) -> bool {
    !(path.contains("/presence/") || path.ends_with("/login"))
}

#[derive(Default)]
struct Pause {
    until: Option<Instant>,
    strikes: u32,
}

pub(crate) struct Server {
    pause: Mutex<Pause>,
    turns: [tokio::sync::Mutex<()>; 3],
    media: Semaphore,
    reads: Semaphore,
}

static SERVERS: LazyLock<Mutex<HashMap<String, Arc<Server>>>> = LazyLock::new(Default::default);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The state shared by all requests to one `host[:port]`.
pub(crate) fn server(authority: &str) -> Arc<Server> {
    lock(&SERVERS)
        .entry(authority.to_ascii_lowercase())
        .or_insert_with(|| {
            Arc::new(Server {
                pause: Default::default(),
                turns: Default::default(),
                media: Semaphore::new(MEDIA_PARALLEL),
                reads: Semaphore::new(READ_PARALLEL),
            })
        })
        .clone()
}

impl Server {
    pub(super) async fn permit(&self, lane: Lane) -> Option<SemaphorePermit<'_>> {
        match lane {
            Lane::Other => None,
            // Never closed, so never an error.
            Lane::Read => self.reads.acquire().await.ok(),
            Lane::Media => self.media.acquire().await.ok(),
        }
    }

    /// Paused, or just out of a pause.
    pub(crate) fn is_holding(&self) -> bool {
        lock(&self.pause)
            .until
            .is_some_and(|until| Instant::now() < until + RECOVERY)
    }

    /// Returns when a request may leave. Waiters queue per lane (fair, and cancelling one frees its turn).
    pub(super) async fn wait(&self, lane: Lane) {
        if !self.is_holding() {
            return;
        }
        let _turn = self.turns[lane as usize].lock().await;
        loop {
            let until = lock(&self.pause).until;
            if let Some(until) = until {
                sleep_until(until).await;
            }
            sleep(SPACING).await;
            // Another 429 may have arrived meanwhile.
            if lock(&self.pause)
                .until
                .is_none_or(|until| until <= Instant::now())
            {
                return;
            }
        }
    }

    /// A `429` arrived: everything to this server waits.
    pub(super) fn refused(&self, response: http::Response<&[u8]>) {
        let header = response
            .headers()
            .get(http::header::RETRY_AFTER)
            .and_then(|value| RetryAfter::try_from(value).ok());
        let error = ApiError::from_http_response(response);
        let asked = match error.error_kind() {
            Some(ErrorKind::LimitExceeded(limit)) => limit.retry_after,
            _ => None,
        };
        let asked = asked.or(header).map(|after| match after {
            RetryAfter::Delay(delay) => delay,
            RetryAfter::DateTime(at) => at
                .duration_since(std::time::SystemTime::now())
                .unwrap_or_default(),
        });

        let now = Instant::now();
        let mut pause = lock(&self.pause);
        // Requests already in flight when the pause began are the same episode, not a reason to back off more.
        let new_episode = pause.until.is_none_or(|until| until <= now);
        if new_episode {
            pause.strikes += 1;
        }
        let wait = asked
            .unwrap_or_else(|| Duration::from_secs(1 << pause.strikes.min(6)).min(MAX_BACKOFF))
            .min(MAX_PAUSE);
        pause.until = pause.until.max(Some(now + wait));
        if new_episode {
            // No URL, server name or token: this goes to the error log.
            warn!(
                "429 from a homeserver: its requests wait {} ms",
                wait.as_millis()
            );
        }
    }

    /// A request sent after the last pause got through: the next backoff starts from the bottom.
    pub(super) fn accepted(&self, sent: Instant) {
        let mut pause = lock(&self.pause);
        if pause.until.is_some_and(|until| sent >= until) {
            pause.strikes = 0;
        }
    }
}

/// Most a `429` body is read, whatever the request's own limit.
pub(super) const REFUSAL_MAX_BYTES: usize = 64 * 1024;
