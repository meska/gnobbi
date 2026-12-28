//! The sealed SDK media store as the user sees it: the size chosen for this device, the space it takes, emptying it.
//! One setting for all accounts: the app says it here and every running account follows it (`serve`).
use matrix_sdk::media::{MediaRequestParameters, MediaRetentionPolicy, store::IgnoreMediaRetentionPolicy};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::watch;

const DEFAULT_SIZE: u64 = 2048 << 20;
/// Largest stored file: the receive cap of a video, plus the store's encryption envelope (the store measures sealed bytes).
const MAX_FILE: u64 = crate::media::MAX_SAVE_BYTES as u64 + 4096;

#[derive(Clone, Copy, Default)]
struct Wanted {
    /// `None` until the app says it (a helper process leaves the saved size alone).
    total: Option<u64>,
    clears: u64,
    /// Bumped when the store or the accounts changed: sizes and shares are read again.
    changes: u64,
}

struct State {
    wanted: watch::Sender<Wanted>,
    /// Store writes hold it shared, emptying and cleaning hold it alone. A write that finds them running is dropped,
    /// never queued: nobody's bytes wait for a cleanup.
    gate: tokio::sync::RwLock<()>,
    /// Space taken by each running account (`None` until read).
    accounts: Mutex<BTreeMap<u64, Option<u64>>>,
}

fn state() -> &'static State {
    let new = || State { wanted: watch::Sender::new(Wanted::default()), gate: Default::default(), accounts: Default::default() };
    #[cfg(not(test))]
    {
        static STATE: std::sync::OnceLock<State> = std::sync::OnceLock::new();
        STATE.get_or_init(new)
    }
    // Tests run in parallel: a «Clear» of one must not drop the writes of another.
    #[cfg(test)]
    {
        thread_local!(static STATE: std::cell::OnceCell<&'static State> = const { std::cell::OnceCell::new() });
        STATE.with(|s| *s.get_or_init(|| Box::leak(Box::new(new()))))
    }
}

fn accounts() -> std::sync::MutexGuard<'static, BTreeMap<u64, Option<u64>>> {
    state().accounts.lock().unwrap_or_else(|e| e.into_inner())
}

fn changed() {
    state().wanted.send_modify(|w| w.changes += 1);
}

/// The size chosen on this device, in bytes. A smaller one cleans at once.
pub fn set_limit(total: u64) {
    state().wanted.send_if_modified(|w| w.total.replace(total) != Some(total));
}

/// Empty the stored media of every account. What is being downloaded now is not stored either.
pub fn clear() {
    state().wanted.send_modify(|w| w.clears += 1);
}

/// Read the sizes again (the SDK's own daily cleanup does not say when it removed something).
pub fn refresh() {
    changed();
}

/// Bytes the media stores of the running accounts take (database size); `None` until one has been read.
pub fn used() -> Option<u64> {
    accounts().values().copied().flatten().reduce(|a, b| a + b)
}

// shortcut: an even share per running account, never under one video, so very small sizes with several accounts can add
// up to more than chosen; a store that is not running keeps what it had.
fn share(total: u64, accounts: usize) -> u64 {
    (total / accounts.max(1) as u64).max(MAX_FILE)
}

/// 30 days since last access; the size is enforced at cleanup, which the SDK also runs by itself daily.
fn policy(size: u64) -> MediaRetentionPolicy {
    MediaRetentionPolicy::new()
        .with_max_cache_size(Some(size))
        .with_max_file_size(Some(MAX_FILE))
        .with_last_access_expiry(Some(Duration::from_secs(30 * 24 * 3600)))
}

/// The policy of a store being opened. A failure only leaves the SDK default: the account must still open.
pub(crate) async fn apply_at_open(client: &matrix_sdk::Client) {
    let total = state().wanted.borrow().total;
    let running = accounts().len();
    let size = match total {
        // Counting the account being opened, so its first cleanup does not keep more than its share.
        Some(total) => share(total, running + 1),
        None => client.media().media_retention_policy().await.ok().and_then(|p| p.max_cache_size).unwrap_or(DEFAULT_SIZE),
    };
    if client.media().set_media_retention_policy(policy(size)).await.is_err() {
        tracing::warn!("media retention policy not applied");
    }
}

async fn size_of(client: &matrix_sdk::Client) -> Option<u64> {
    let size = client.media_store().lock().await.ok()?.get_size().await.ok()??;
    Some(size as u64)
}

/// Room for the database itself before a store counts as too big.
const SLACK: u64 = 1 << 20;

/// Whether the store grew past `size`; `left` is what the last cleanup could not remove.
fn over(used: u64, size: u64, left: u64) -> bool {
    used > size.max(left) + SLACK
}

/// Where a cleanup for growth stops: below the size, so a full cache is not rewritten at every download.
fn headroom(size: u64) -> u64 {
    (size - size / 10).max(MAX_FILE)
}

/// Clean down to `target` and leave `size` as the limit.
async fn clean_under(client: &matrix_sdk::Client, dir: Option<&Path>, target: u64, size: u64) {
    clean_to(client, dir, target).await;
    if client.media().set_media_retention_policy(policy(size)).await.is_err() {
        tracing::warn!("media retention policy not applied");
    }
}

/// Whether the media database in `dir` was born without auto-vacuum: bytes 52..56 of the SQLite header are zero.
fn without_auto_vacuum(dir: &Path) -> bool {
    let mut header = [0; 56];
    std::fs::File::open(dir.join("matrix-sdk-media.sqlite3")).and_then(|mut file| file.read_exact(&mut header)).is_ok()
        && header[52..] == [0; 4]
}

/// Set `size` as the limit and clean down to it. `dir` is the store's directory (`None`: kept in memory).
async fn clean_to(client: &matrix_sdk::Client, dir: Option<&Path>, size: u64) {
    if client.media().set_media_retention_policy(policy(size)).await.is_err() {
        tracing::warn!("media retention policy not applied");
        return;
    }
    // `clean` does nothing while the SDK's own cleanup runs: try again while the store is still too big.
    for _ in 0..3 {
        if client.media().clean().await.is_err() {
            tracing::warn!("media cache not cleaned");
        }
        if size_of(client).await.is_none_or(|used| used <= size + SLACK) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    // A store born before SDK 0.21 has no auto-vacuum, so `clean` frees no space: rewrite the media database (no keys
    // in it). That also turns auto-vacuum on. It gives up while another process has it open: a later cleanup retries.
    // Only such a store: the file of a healthy one is above `size` by its own rows and indexes.
    if dir.is_some_and(without_auto_vacuum)
        && size_of(client).await.is_some_and(|used| used > size + SLACK)
        && let Ok(store) = client.media_store().lock().await
        && let Err(error) = store.optimize().await
    {
        tracing::warn!(%error, "media cache not compacted");
    }
}

struct Running(u64);
impl Drop for Running {
    fn drop(&mut self) {
        accounts().remove(&self.0);
        changed();
        crate::wake::now();
    }
}

/// Keeps one account's store to the setting while its worker lives, and reports the space it takes.
pub(crate) async fn serve(client: matrix_sdk::Client, dir: Option<PathBuf>) {
    let dir = dir.as_deref();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let running = Running(NEXT.fetch_add(1, Ordering::Relaxed));
    let mut wanted = state().wanted.subscribe();
    accounts().insert(running.0, None);
    changed();
    let mut applied = None;
    let mut cleared = wanted.borrow().clears;
    let mut left = 0;
    loop {
        let now = *wanted.borrow_and_update();
        let size = now.total.map(|total| share(total, accounts().len()));
        let mut cleaned = true;
        if now.clears != cleared {
            cleared = now.clears;
            let _alone = state().gate.write().await;
            let keep = match size {
                Some(size) => size,
                None => client.media().media_retention_policy().await.ok().and_then(|p| p.max_cache_size).unwrap_or(DEFAULT_SIZE),
            };
            // A zero limit removes every cached file and leaves what waits to be sent (it ignores the policy).
            clean_under(&client, dir, 0, keep).await;
        } else if let Some(size) = size && applied != Some(size) {
            let _alone = state().gate.write().await; // a write during the VACUUM would fail
            clean_to(&client, dir, size).await;
        } else if let Some(size) = size && size_of(&client).await.is_some_and(|used| over(used, size, left)) {
            let _alone = state().gate.write().await;
            clean_under(&client, dir, headroom(size), size).await;
        } else {
            cleaned = false;
        }
        applied = size.or(applied);
        let used = size_of(&client).await;
        let now_used = used.unwrap_or(0);
        left = if cleaned { now_used } else { left.min(now_used) };
        if accounts().insert(running.0, used) != Some(used) {
            crate::wake::now();
        }
        if wanted.changed().await.is_err() {
            return;
        }
    }
}

/// How many times the user emptied the cache: a download notes it when it starts.
pub(crate) fn clears() -> u64 {
    state().wanted.borrow().clears
}

/// How long a picture already stored may take to be read while a cleanup runs.
const CLEANING_READ: Duration = Duration::from_millis(500);

/// A store read that does not wait out a cleanup, which keeps the database locked while it rewrites it.
pub(crate) async fn read<T>(work: impl Future<Output = Option<T>>) -> Option<T> {
    if state().gate.try_read().is_ok() {
        return work.await;
    }
    tokio::time::timeout(CLEANING_READ, work).await.ok().flatten()
}

struct Write {
    client: matrix_sdk::Client,
    key: MediaRequestParameters,
    bytes: Vec<u8>,
    since: u64,
}

impl Write {
    /// A store error, or a cleanup running now, is only a later miss.
    async fn run(self) {
        {
            let Ok(_shared) = state().gate.try_read() else { return };
            if clears() != self.since {
                return;
            }
            let Ok(store) = self.client.media_store().lock().await else { return };
            let _ = store.add_media_content(&self.key, self.bytes, IgnoreMediaRetentionPolicy::No).await;
        }
        changed();
    }
}

tokio::task_local! {
    static LATER: RefCell<Vec<Write>>;
}

/// Keep a downloaded file: at once, or inside [`deliver_then_keep`] after its result is delivered.
/// `since` is [`clears`] as read when the download started.
pub(crate) async fn keep(client: &matrix_sdk::Client, key: &MediaRequestParameters, bytes: Vec<u8>, since: u64) {
    let mut write = Some(Write { client: client.clone(), key: key.clone(), bytes, since });
    let _ = LATER.try_with(|later| later.borrow_mut().extend(write.take()));
    if let Some(write) = write {
        write.run().await;
    }
}

/// Run `work`, hand its result to `deliver`, then store what it downloaded: the player does not wait for the store.
/// The writes belong to the calling task: `stop` (the worker ending, a logout) drops them.
pub(crate) async fn deliver_then_keep<T>(stop: &AtomicBool, work: impl Future<Output = T>, deliver: impl AsyncFnOnce(T)) {
    let all = LATER.scope(RefCell::default(), async {
        deliver(work.await).await;
        // Sealing is CPU-bound on this thread: let whoever received the result pass it on first.
        tokio::task::yield_now().await;
        for write in LATER.with(RefCell::take) {
            if stop.load(Ordering::Acquire) {
                break;
            }
            write.run().await;
        }
    });
    crate::room_sync::until_stopped(stop, all).await;
}

#[cfg(test)]
#[path = "media_store_setting_tests.rs"]
mod tests;
