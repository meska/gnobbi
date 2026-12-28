//! «Media cache»: the chosen size, the space it takes, emptying it, and the order «bytes first, then the store».
use super::*;
use matrix_sdk::media::{MediaFormat, MediaRetentionPolicy};
use matrix_sdk::ruma::events::room::MediaSource;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const MIB: usize = 1 << 20;

fn request(name: &str) -> MediaRequestParameters {
    MediaRequestParameters { source: MediaSource::Plain(format!("mxc://fixture.invalid/{name}").into()), format: MediaFormat::File }
}

async fn client() -> matrix_sdk::Client {
    matrix_sdk::Client::builder().homeserver_url("https://fixture.invalid")
        .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_0]).build().await.unwrap()
}

async fn sqlite_client(dir: &std::path::Path) -> matrix_sdk::Client {
    matrix_sdk::Client::builder().homeserver_url("https://fixture.invalid")
        .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_0])
        .sqlite_store(dir, Some("fixture passphrase")).build().await.unwrap()
}

async fn stored(client: &matrix_sdk::Client, name: &str) -> bool {
    client.media_store().lock().await.unwrap().get_media_content(&request(name)).await.unwrap().is_some()
}

async fn until(mut done: impl AsyncFnMut() -> bool) {
    // Generous: hundreds of MiB are sealed, written and deleted while the other tests load the machine.
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(120) {
        if done().await { return; }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened");
}

fn run<F: Future>(work: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(work)
}

#[test]
fn the_result_is_delivered_before_the_bytes_go_into_the_store() {
    run(async {
        let client = client().await;
        let mut seen = None;
        deliver_then_keep(
            &AtomicBool::new(false),
            async { keep(&client, &request("v"), vec![7; 100], clears()).await },
            async |()| seen = Some(stored(&client, "v").await),
        ).await;
        assert_eq!(seen, Some(false), "the player has its bytes before the store write");
        assert!(stored(&client, "v").await, "and they are stored right after");
    });
}

#[test]
fn a_worker_that_stops_or_a_cache_emptied_after_delivery_writes_nothing() {
    run(async {
        let client = client().await;
        let stop = AtomicBool::new(false);
        deliver_then_keep(
            &stop,
            async { keep(&client, &request("logout"), vec![7; 100], clears()).await },
            async |()| stop.store(true, Ordering::Release),
        ).await;
        assert!(stop.load(Ordering::Acquire) && !stored(&client, "logout").await, "logout cancels the write");

        deliver_then_keep(
            &AtomicBool::new(false),
            async { keep(&client, &request("emptied"), vec![7; 100], clears()).await },
            async |()| clear(),
        ).await;
        assert!(!stored(&client, "emptied").await, "nothing comes back after «Clear»");
        // A download that started before «Clear» and ends after it.
        let since = clears();
        clear();
        keep(&client, &request("late"), vec![7; 100], since).await;
        assert!(!stored(&client, "late").await);
        keep(&client, &request("new"), vec![7; 100], clears()).await;
        assert!(stored(&client, "new").await, "later downloads are kept again");
    });
}

#[test]
fn a_smaller_size_cleans_at_once_and_clear_empties_all_but_what_waits_to_be_sent() {
    run(async {
        let dir = std::env::temp_dir().join(format!("gnobbi-media-setting-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let client = sqlite_client(&dir).await;
        set_limit(2048 * MIB as u64);
        let service = tokio::spawn(serve(client.clone(), Some(dir.clone())));
        until(async || used().is_some()).await;
        let empty = used().unwrap();
        for name in ["a", "b"] {
            keep(&client, &request(name), vec![1; 200 * MIB], clears()).await;
            tokio::time::sleep(Duration::from_millis(1100)).await; // last access is kept in seconds
        }
        client.media_store().lock().await.unwrap()
            .add_media_content(&request("outgoing"), vec![2; MIB], IgnoreMediaRetentionPolicy::Yes).await.unwrap();
        until(async || used().unwrap() > 400 * MIB as u64).await;

        let writing = state().gate.read().await;
        set_limit(300 * MIB as u64);
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(size_of(&client).await.unwrap() > 400 * MIB as u64, "no cleanup while a file is being written");
        drop(writing);
        until(async || used().unwrap() < 300 * MIB as u64).await;
        assert!(!stored(&client, "a").await && stored(&client, "b").await, "the least recently used goes first");
        let policy = client.media().media_retention_policy().await.unwrap();
        assert_eq!(policy.last_access_expiry, Some(Duration::from_secs(30 * 24 * 3600)));

        // Growing past the size cleans too, without a new setting.
        let writing = state().gate.read().await;
        client.media_store().lock().await.unwrap()
            .add_media_content(&request("c"), vec![1; 200 * MIB], IgnoreMediaRetentionPolicy::No).await.unwrap();
        refresh();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(size_of(&client).await.unwrap() > 400 * MIB as u64, "no cleanup while a file is being written");
        drop(writing);
        // Watching the size, not the entries: a read would refresh their last access.
        until(async || size_of(&client).await.is_some_and(|size| size < 300 * MIB as u64)).await;
        assert!(!stored(&client, "b").await && stored(&client, "c").await);
        until(async || client.media().media_retention_policy().await.unwrap().max_cache_size == Some(300 * MIB as u64)).await;

        // What only waits to be sent is over the size: cleaning would remove nothing, so it is not asked for.
        client.media_store().lock().await.unwrap()
            .add_media_content(&request("big outgoing"), vec![2; 200 * MIB], IgnoreMediaRetentionPolicy::Yes).await.unwrap();
        refresh();
        until(async || used().unwrap() > 400 * MIB as u64).await;
        tokio::time::sleep(Duration::from_millis(1000)).await; // the one cleanup that finds it cannot go lower
        let writing = state().gate.read().await;
        refresh();
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(state().gate.try_read().is_ok(), "a cleanup is waiting to run again");
        drop(writing);

        clear();
        until(async || used().unwrap() < empty + 203 * MIB as u64).await;
        assert!(!stored(&client, "c").await);
        assert!(stored(&client, "outgoing").await, "an attachment still to be sent is not a cache entry");
        until(async || client.media().media_retention_policy().await.unwrap().max_cache_size == Some(MAX_FILE.max(300 * MIB as u64))).await;
        service.abort();
        let _ = service.await;
        assert_eq!(used(), None, "a stopped account counts no more");
        drop(client);
        let _ = std::fs::remove_dir_all(dir);
    });
}

#[test]
fn a_store_born_without_auto_vacuum_still_shrinks_when_emptied() {
    run(async {
        let dir = std::env::temp_dir().join(format!("gnobbi-media-no-vacuum-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        // What SDK 0.20 left: a database that already has tables keeps its auto-vacuum mode.
        let database = dir.join("matrix-sdk-media.sqlite3");
        rusqlite::Connection::open(&database).unwrap()
            .execute_batch("PRAGMA journal_mode = wal; CREATE TABLE born_before (x);").unwrap();
        let client = sqlite_client(&dir).await;
        let auto_vacuum: u8 = rusqlite::Connection::open(&database).unwrap().query_row("PRAGMA auto_vacuum", (), |row| row.get(0)).unwrap();
        assert_eq!(auto_vacuum, 0, "the fixture is an old store");
        for i in 0..4 {
            client.media_store().lock().await.unwrap()
                .add_media_content(&request(&format!("f{i}")), vec![1; 5 * MIB], IgnoreMediaRetentionPolicy::No).await.unwrap();
        }
        assert!(size_of(&client).await.unwrap() > 20 * MIB as u64);
        clean_under(&client, Some(&dir), 0, 300 * MIB as u64).await;
        assert!(size_of(&client).await.unwrap() < MIB as u64, "the space is given back");
        assert!(std::fs::metadata(&database).unwrap().len() < MIB as u64);
        assert!(!stored(&client, "f0").await);
        client.media_store().lock().await.unwrap()
            .add_media_content(&request("after"), vec![1; MIB], IgnoreMediaRetentionPolicy::No).await.unwrap();
        assert!(stored(&client, "after").await, "the rewritten store works");
        drop(client);
        let _ = std::fs::remove_dir_all(dir);
    });
}

#[test]
fn a_healthy_store_full_of_small_files_is_not_rewritten_by_cleanups() {
    use std::os::unix::fs::MetadataExt;
    run(async {
        let dir = std::env::temp_dir().join(format!("gnobbi-media-small-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let client = sqlite_client(&dir).await;
        for i in 0..6000 {
            client.media_store().lock().await.unwrap()
                .add_media_content(&request(&format!("f{i}")), vec![1; 4096], IgnoreMediaRetentionPolicy::No).await.unwrap();
        }
        let inode = || std::fs::metadata(dir.join("matrix-sdk-media.sqlite3")).unwrap().ino();
        let born = inode();
        let target = 16 * MIB as u64;
        for round in 0..2 {
            clean_to(&client, Some(&dir), target).await;
            assert!(size_of(&client).await.unwrap() > target + SLACK, "the fixture's own overhead is above the slack");
            assert_eq!(inode(), born, "rewritten at round {round}");
        }
        drop(client);
        let _ = std::fs::remove_dir_all(dir);
    });
}

#[test]
fn bytes_never_wait_for_a_cleanup() {
    run(async {
        let client = client().await;
        let soon = Duration::from_secs(2);
        let cleaning = state().gate.write().await;
        tokio::time::timeout(soon, keep(&client, &request("picture"), vec![7; 100], clears())).await.expect("the picture waited for the cleanup");
        let mut delivered = false;
        tokio::time::timeout(soon, deliver_then_keep(
            &AtomicBool::new(false),
            async { keep(&client, &request("video"), vec![7; 100], clears()).await },
            async |()| delivered = true,
        )).await.expect("the next media request waited for the cleanup");
        // A read of the store that the cleanup keeps locked gives up: it is a miss, the file comes from the network.
        assert_eq!(tokio::time::timeout(soon, read(std::future::pending::<Option<()>>())).await, Ok(None));
        assert_eq!(read(async { Some(1) }).await, Some(1));
        drop(cleaning);
        assert!(delivered && !stored(&client, "picture").await && !stored(&client, "video").await, "not stored: only a later miss");
    });
}

#[test]
fn the_size_is_shared_among_the_running_accounts_and_one_video_always_fits() {
    let mib = |n: u64| n * MIB as u64;
    assert_eq!((headroom(mib(1000)), headroom(MAX_FILE)), (mib(900), MAX_FILE));
    assert!(over(mib(302), mib(300), 0) && !over(mib(300), mib(300), 0));
    // What a cleanup had to leave (waiting to be sent) does not start another one until the store grows.
    assert!(!over(mib(400), mib(300), mib(400)) && over(mib(402), mib(300), mib(400)));
    assert_eq!(share(2048 * MIB as u64, 1), 2048 * MIB as u64);
    assert_eq!(share(2048 * MIB as u64, 2), 1024 * MIB as u64);
    assert_eq!(share(500 * MIB as u64, 3), MAX_FILE);
    let policy: MediaRetentionPolicy = policy(MAX_FILE);
    assert!(!policy.exceeds_max_file_size(crate::video_file::MAX_VIDEO_BYTES as u64 + 1024));
}
