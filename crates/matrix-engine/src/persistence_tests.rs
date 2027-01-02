#![cfg(feature = "sdk")]
use super::{AccountStore, SEALED_VERSION, StoreError};
use matrix_domain::AccountId;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::{fs, path::PathBuf};
const PASSPHRASE: &str = "long disposable fixture passphrase";

struct TestRoot(PathBuf);
impl TestRoot {
    fn new(label: &str) -> Self {
        let root = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("p017-{label}-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }
}
impl Drop for TestRoot {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn poster_leftovers_are_purged_only_after_exclusive_profile_open() {
    let root = TestRoot::new("poster-cleanup");
    let owner = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    let poster_dir = owner.video_dir().join("poster-tmp");
    fs::DirBuilder::new().mode(0o700).create(owner.video_dir()).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&poster_dir).unwrap();
    let leftover = poster_dir.join("poster-old.mp4");
    fs::write(&leftover, b"private fixture").unwrap();
    let outside = root.0.join("outside.mp4");
    fs::write(&outside, b"keep").unwrap();
    let shared = owner.video_dir().join("video-tmp");
    fs::create_dir(&shared).unwrap();
    fs::write(shared.join("open.mp4"), b"open").unwrap();
    assert!(AccountStore::open(&root.0, AccountId::new(17)).is_err());
    assert!(leftover.exists(), "a live profile's poster must survive another open");
    let decode_lock = owner._lock.try_clone().unwrap();
    drop(owner);
    assert!(AccountStore::open(&root.0, AccountId::new(17)).is_err());
    assert!(leftover.exists(), "a detached decode must keep its file");
    drop(decode_lock);
    // A concurrent process spawn can briefly inherit the lock before exec closes its CLOEXEC fd.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let _reopened = loop {
        match AccountStore::open(&root.0, AccountId::new(17)) {
            Ok(store) => break store,
            Err(StoreError::Busy) if std::time::Instant::now() < deadline => std::thread::yield_now(),
            Err(error) => panic!("profile did not reopen: {error:?}"),
        }
    };
    assert!(!leftover.exists(), "a crashed run's poster must be removed");
    assert_eq!(fs::read(outside).unwrap(), b"keep");
    assert_eq!(fs::read(shared.join("open.mp4")).unwrap(), b"open");
}

#[test]
fn logout_does_not_remove_an_active_poster_and_disables_queued_decodes() {
    let root = TestRoot::new("poster-logout");
    let owner = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    let (dir, _lock, gate) = owner.poster_context().unwrap();
    let file = dir.join("active.mp4");
    fs::write(&file, b"active").unwrap();
    let active = gate.decoding.blocking_lock();
    fs::write(owner.path.join("session.sealed"), b"fixture").unwrap();
    fs::write(owner.path.join("cache.db"), b"fixture").unwrap();
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel();
        let store = &owner;
        scope.spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
            let result = runtime.block_on(async {
                let mut pause = store.pause_posters().await;
                pause.commit();
                store.forget()
            });
            tx.send(result).unwrap();
        });
        let early = rx.recv_timeout(std::time::Duration::from_millis(200));
        assert_eq!(fs::read(&file).unwrap(), b"active");
        drop(active);
        assert!(matches!(early, Err(std::sync::mpsc::RecvTimeoutError::Timeout)), "cleanup must wait for the active decoder");
        assert_eq!(rx.recv().unwrap(), Ok(()), "one logout must finish cleanup");
    });
    assert!(!owner.path.join("session.sealed").exists());
    assert!(!owner.path.join("cache.db").exists());
    assert!(!gate.enabled.load(std::sync::atomic::Ordering::Acquire));
}

#[test]
fn poster_pause_recovers_from_decoder_panic_and_cancellation() {
    let root = TestRoot::new("poster-panic");
    let owner = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    let (_, _, gate) = owner.poster_context().unwrap();
    let decoder = gate.clone();
    assert!(std::thread::spawn(move || {
        let _active = decoder.decoding.blocking_lock();
        panic!("synthetic decoder panic");
    }).join().is_err());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let active = gate.decoding.lock().await;
        let future = owner.pause_posters();
        tokio::pin!(future);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(50), &mut future).await.is_err());
        assert!(!gate.enabled.load(std::sync::atomic::Ordering::Acquire));
        drop(future);
        drop(active);
    });
    assert!(gate.enabled.load(std::sync::atomic::Ordering::Acquire));
    runtime.block_on(async {
        let mut pause = owner.pause_posters().await;
        pause.commit();
        owner.forget().unwrap();
    });
}

#[test]
fn account_store_has_one_owner_until_drop() {
    let root = TestRoot::new("exclusive");
    let owner = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    assert!(
        AccountStore::open(&root.0, AccountId::new(17)).is_err(),
        "a second owner must not mutate the same SQLite/credential store"
    );
    drop(owner);
    assert!(AccountStore::open(&root.0, AccountId::new(17)).is_ok());
}

#[test]
fn encrypted_store_roundtrip_binds_local_account() {
    let root = TestRoot::new("roundtrip");
    let store = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    let secret = serde_json::json!({"token": "synthetic-p017-test-token"});
    store.seal(PASSPHRASE, &secret).unwrap();
    drop(store);
    let reopened = AccountStore::open(&root.0, AccountId::new(17)).unwrap();
    assert!(reopened.unseal(PASSPHRASE).unwrap() == secret);
    let raw = fs::read(root.0.join("account-17/session.sealed")).unwrap();
    assert!(
        !raw.windows(b"synthetic-p017-test-token".len())
            .any(|w| w == b"synthetic-p017-test-token")
    );
    assert_eq!(
        fs::metadata(&reopened.path).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(reopened.path.join("session.sealed"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
}

#[test]
fn wrong_passphrase_does_not_change_encrypted_session() {
    let root = TestRoot::new("wrong-key");
    let store = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    store
        .seal(PASSPHRASE, &serde_json::json!({"token": "synthetic"}))
        .unwrap();
    let before = fs::read(store.path.join("session.sealed")).unwrap();
    assert!(matches!(
        store.unseal("wrong disposable fixture passphrase"),
        Err(StoreError::LockedOrCorrupt)
    ));
    assert_eq!(before, fs::read(store.path.join("session.sealed")).unwrap());
    assert!(store.unseal(PASSPHRASE).is_ok());
}

#[test]
fn swapped_account_record_is_rejected_even_with_same_passphrase() {
    let root = TestRoot::new("swapped");
    let alice = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    let bob = AccountStore::create(&root.0, AccountId::new(18)).unwrap();
    alice
        .seal(PASSPHRASE, &serde_json::json!({"token": "synthetic"}))
        .unwrap();
    fs::copy(
        alice.path.join("session.sealed"),
        bob.path.join("session.sealed"),
    )
    .unwrap();
    assert!(matches!(
        bob.unseal(PASSPHRASE),
        Err(StoreError::AccountMismatch)
    ));
}

#[test]
fn ciphertext_tampering_fails_closed() {
    let root = TestRoot::new("tamper");
    let store = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    store
        .seal(PASSPHRASE, &serde_json::json!({"token": "synthetic"}))
        .unwrap();
    let path = store.path.join("session.sealed");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let payload_bytes: Vec<u8> = serde_json::from_value(record["payload"].clone()).unwrap();
    let mut payload: serde_json::Value = serde_json::from_slice(&payload_bytes).unwrap();
    let value = payload["ciphertext"][0].as_u64().unwrap();
    payload["ciphertext"][0] = serde_json::json!(value ^ 1);
    record["payload"] = serde_json::json!(serde_json::to_vec(&payload).unwrap());
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    assert!(matches!(
        store.unseal(PASSPHRASE),
        Err(StoreError::LockedOrCorrupt)
    ));
}

#[test]
fn existing_record_is_never_overwritten() {
    let root = TestRoot::new("no-overwrite");
    let store = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    store.seal(PASSPHRASE, &serde_json::json!("first")).unwrap();
    assert_eq!(
        store.seal(PASSPHRASE, &serde_json::json!("second")),
        Err(StoreError::AlreadyExists)
    );
    assert!(store.unseal(PASSPHRASE).unwrap() == "first");
    assert!(!store.path.join("session.pending").exists());
    assert!(matches!(
        AccountStore::create(&root.0, AccountId::new(17)),
        Err(StoreError::AlreadyExists)
    ));
}

#[test]
fn weak_passphrase_never_publishes_credential() {
    let root = TestRoot::new("weak");
    let store = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    assert_eq!(
        store.seal("", &serde_json::json!("synthetic")),
        Err(StoreError::WeakPassphrase)
    );
    assert_eq!(
        fs::read_dir(&store.path)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>(),
        vec![std::ffi::OsString::from(".lock")]
    );
}

#[test]
fn unsafe_root_or_session_permissions_fail_closed() {
    let root = TestRoot::new("permissions");
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        AccountStore::create(&root.0, AccountId::new(17)),
        Err(StoreError::UnsafePath)
    ));
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).unwrap();
    let store = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    store
        .seal(PASSPHRASE, &serde_json::json!("synthetic"))
        .unwrap();
    fs::set_permissions(
        store.path.join("session.sealed"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(matches!(
        store.unseal(PASSPHRASE),
        Err(StoreError::UnsafePath)
    ));
}

#[test]
fn symlinked_account_directory_is_rejected() {
    let root = TestRoot::new("symlink-dir");
    let target = root.0.join("private-target");
    fs::DirBuilder::new().mode(0o700).create(&target).unwrap();
    std::os::unix::fs::symlink(target, root.0.join("account-17")).unwrap();
    assert!(matches!(
        AccountStore::open(&root.0, AccountId::new(17)),
        Err(StoreError::UnsafePath)
    ));
}

#[test]
fn public_persistence_methods_reject_invalid_inputs_without_sdk_files() {
    let root = TestRoot::new("public-invalid");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let store = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
        let url = crate::discovery::HomeserverUrl::parse("https://fixture.invalid").unwrap();
        let result = store
            .password_login(url, "@alice", "unused", PASSPHRASE)
            .await;
        assert!(matches!(result, Err(crate::auth::AuthError::InvalidUserId)));
        assert_eq!(
            fs::read_dir(root.0.join("account-17"))
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect::<Vec<_>>(),
            vec![std::ffi::OsString::from(".lock")]
        );
        let store = AccountStore::open(&root.0, AccountId::new(17)).unwrap();
        let url = crate::discovery::HomeserverUrl::parse("https://fixture.invalid").unwrap();
        let result = store
            .password_login(url, "@alice:fixture.invalid", "unused", "")
            .await;
        assert!(matches!(result, Err(crate::auth::AuthError::Storage)));
        let store = AccountStore::open(&root.0, AccountId::new(17)).unwrap();
        assert!(matches!(
            store.restore(PASSPHRASE).await,
            Err(crate::auth::AuthError::Storage)
        ));
        assert_eq!(
            fs::read_dir(root.0.join("account-17"))
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect::<Vec<_>>(),
            vec![std::ffi::OsString::from(".lock")]
        );
    });
}

#[test]
fn hardlinked_store_file_is_rejected_before_sdk_open() {
    let root = TestRoot::new("hardlink-file");
    let store = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    let target = root.0.join("fixture-target");
    fs::write(&target, b"fixture never modified").unwrap();
    fs::hard_link(&target, store.path.join("matrix-sdk-state.sqlite3")).unwrap();
    assert!(matches!(
        AccountStore::open(&root.0, AccountId::new(17)),
        Err(StoreError::UnsafePath)
    ));
    assert_eq!(fs::read(target).unwrap(), b"fixture never modified");
}

#[test]
fn symlinked_store_file_is_rejected_before_sdk_open() {
    let root = TestRoot::new("symlink-file");
    let store = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    let target = root.0.join("fixture-target");
    fs::write(&target, b"fixture never modified").unwrap();
    std::os::unix::fs::symlink(&target, store.path.join("matrix-sdk-state.sqlite3")).unwrap();
    assert!(matches!(
        AccountStore::open(&root.0, AccountId::new(17)),
        Err(StoreError::UnsafePath)
    ));
    assert_eq!(fs::read(target).unwrap(), b"fixture never modified");
}

#[test]
fn profile_made_before_event_cache_opens_with_its_data_and_cache_on() {
    let root = TestRoot::new("event-cache");
    let store = AccountStore::create(&root.0, AccountId::new(270)).unwrap();
    let url = crate::discovery::HomeserverUrl::parse("https://example.invalid").unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        // A profile as created before the event cache was switched on.
        let old = matrix_sdk::Client::builder()
            .homeserver_url(url.as_str())
            .sqlite_store(&store.path, Some(PASSPHRASE))
            .build()
            .await
            .unwrap();
        old.state_store()
            .set_custom_value(b"kept", b"before".to_vec())
            .await
            .unwrap();
        drop(old);
        let client = store
            .client(&url, PASSPHRASE, reqwest::Client::new())
            .await
            .expect("old profile opens");
        assert!(fs::read_dir(&store.path).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .contains("event-cache")
        }));
        assert_eq!(
            client
                .state_store()
                .get_custom_value(b"kept")
                .await
                .unwrap(),
            Some(b"before".to_vec())
        );
    });
}

/// Contract with the iOS NSE: it re-implements the `session.sealed` reader, so the real writer must stay readable by it.
#[test]
fn sealed_session_is_readable_by_the_nse() {
    let root = TestRoot::new("nse-contract");
    let store = AccountStore::create(&root.0, AccountId::new(17)).unwrap();
    let session = serde_json::json!({"user_id": "@a:x.test", "device_id": "DEV", "access_token": "synthetic-token"});
    store
        .seal(PASSPHRASE, &serde_json::json!({"homeserver": "https://hs.test/", "session": session}))
        .unwrap();
    let (homeserver, got) = gnobbi_nse::unseal(&store.path, PASSPHRASE).expect("NSE cannot read the app's session.sealed");
    assert_eq!(homeserver, "https://hs.test/");
    assert_eq!(serde_json::to_value(&got).unwrap(), session);
    assert_eq!(gnobbi_nse::SEALED_VERSION, SEALED_VERSION);

    // A record of another version is refused by the NSE, not guessed at.
    let file = store.path.join("session.sealed");
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(record["version"], SEALED_VERSION);
    record["version"] = (SEALED_VERSION + 1).into();
    fs::write(&file, serde_json::to_vec(&record).unwrap()).unwrap();
    assert!(gnobbi_nse::unseal(&store.path, PASSPHRASE).is_err());
}

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

fn index_key(store: &AccountStore) -> String {
    let dir = store.search_dir();
    block(store.search_key(PASSPHRASE, &dir)).ok().unwrap().to_string()
}

#[test]
fn index_key_is_random_per_account_and_kept_across_restarts() {
    let root = TestRoot::new("search-key");
    let (a, b) = (AccountStore::create(&root.0, AccountId::new(1)).unwrap(), AccountStore::create(&root.0, AccountId::new(2)).unwrap());
    let (ka, kb) = (index_key(&a), index_key(&b));
    assert_eq!(ka.len(), 64);
    assert_ne!(ka, kb, "same passphrase, different keys");
    assert!(!ka.contains(PASSPHRASE));
    assert_eq!(index_key(&a), ka, "the saved key comes back");
    drop(a);
    let a = AccountStore::open(&root.0, AccountId::new(1)).unwrap();
    assert_eq!(index_key(&a), ka, "also after a restart");
}

fn files_containing(dir: &std::path::Path, needle: &[u8], hits: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files_containing(&path, needle, hits);
        } else if fs::read(&path).unwrap().windows(needle.len()).any(|w| w == needle) {
            hits.push(path);
        }
    }
}

#[test]
fn last_place_is_sealed_per_account_survives_restart_and_cleanup_and_goes_with_forget() {
    use crate::location::{last_place, remember};
    use matrix_domain::Fix;
    use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaRetentionPolicy, store::IgnoreMediaRetentionPolicy};
    use matrix_sdk::ruma::events::room::MediaSource;
    let root = TestRoot::new("last-place");
    let home = crate::discovery::HomeserverUrl::parse("https://fixture.invalid").ok().unwrap();
    let request = |name: &str| MediaRequestParameters { source: MediaSource::Plain(format!("mxc://gnobbi.invalid/{name}").into()), format: MediaFormat::File };
    // Made-up point.
    let fix = Fix::new(-12.345678, 78.901234, Some(25.)).unwrap();
    let saved = Some((Fix { accuracy: None, ..fix }, 11.));
    block(async {
        let open = async |store: &AccountStore| store.client(&home, PASSPHRASE, reqwest::Client::new()).await.ok().unwrap();
        let a = AccountStore::create(&root.0, AccountId::new(1)).unwrap();
        let client = open(&a).await;
        assert_eq!(last_place(&client).await, None);
        remember(&client, &Fix::new(1., 2., None).unwrap(), 5.).await;
        remember(&client, &fix, 11.).await;
        drop(client);
        drop(a);
        let a = AccountStore::open(&root.0, AccountId::new(1)).unwrap();
        let client = open(&a).await;
        assert_eq!(last_place(&client).await, saved, "read back after a restart, the newest");

        for needle in ["-12.345678", "78.901234"] {
            let mut hits = Vec::new();
            files_containing(&root.0, needle.as_bytes(), &mut hits);
            assert!(hits.is_empty(), "coordinate in clear in {hits:?}");
        }
        // Positive control: the same scan sees a value written plain.
        client.state_store().set_custom_value(b"control", b"-12.345678".to_vec()).await.unwrap();
        let mut hits = Vec::new();
        files_containing(&root.0, b"-12.345678", &mut hits);
        assert!(!hits.is_empty(), "the scan must see a plain value, or it proves nothing");

        let b = AccountStore::create(&root.0, AccountId::new(2)).unwrap();
        assert_eq!(last_place(&open(&b).await).await, None, "another account does not see it");

        client.media_store().lock().await.unwrap().add_media_content(&request("cached"), vec![1; 100], IgnoreMediaRetentionPolicy::No).await.unwrap();
        client.media().set_media_retention_policy(MediaRetentionPolicy::new().with_max_cache_size(Some(0))).await.unwrap();
        client.media().clean().await.unwrap();
        assert!(client.media_store().lock().await.unwrap().get_media_content(&request("cached")).await.unwrap().is_none(), "control: the cleanup ran");
        assert_eq!(last_place(&client).await, saved, "the cleanup leaves it");

        for bad in ["nonsense", "[91.0,0.0,3.0]", "[0.0,181.0,3.0]", "[0.0,0.0,null]", "[0.0,0.0]"] {
            client.media_store().lock().await.unwrap().add_media_content(&request("last-place"), bad.into(), IgnoreMediaRetentionPolicy::Yes).await.unwrap();
            assert_eq!(last_place(&client).await, None, "{bad}");
        }
        remember(&client, &fix, 11.).await;
        assert_eq!(last_place(&client).await, saved);
        drop(client);
        a.forget().unwrap();
        assert_eq!(last_place(&open(&a).await).await, None, "gone with the account");
    });
}

#[test]
fn index_key_is_not_in_clear_on_disk_and_needs_the_passphrase() {
    use matrix_sdk::StateStore;
    let root = TestRoot::new("search-clear");
    let store = AccountStore::create(&root.0, AccountId::new(5)).unwrap();
    block(store.search_store(PASSPHRASE)).ok().unwrap();
    let key = index_key(&store);
    // Positive control: a value written plain with `set_custom_value` is found by the same scan.
    let control = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    block(async {
        let state = matrix_sdk::SqliteStateStore::open(&store.path, Some(PASSPHRASE)).await.unwrap();
        state.set_custom_value(b"control", control.as_bytes().to_vec()).await.unwrap();
        let mut hits = Vec::new();
        files_containing(&store.path, control.as_bytes(), &mut hits);
        assert!(!hits.is_empty(), "the scan must see a plain value, or it proves nothing");
        let mut hits = Vec::new();
        files_containing(&store.path, key.as_bytes(), &mut hits);
        assert!(hits.is_empty(), "index key in clear in {hits:?}");
    });
    // Wrong phrase: no key, and the index is not touched.
    let room = store.search_dir().join("!room:example.org");
    fs::create_dir_all(&room).unwrap();
    let dir = store.search_dir();
    assert!(matches!(block(store.search_key("another wrong passphrase", &dir)), Err(crate::auth::AuthError::Storage)));
    assert!(room.exists());
}

#[test]
fn index_made_with_the_old_key_is_deleted_once_and_reopens_with_the_saved_key() {
    let root = TestRoot::new("search-migrate");
    let store = AccountStore::create(&root.0, AccountId::new(3)).unwrap();
    let room = store.search_dir().join("!room:example.org");
    fs::create_dir_all(&room).unwrap();
    fs::write(room.join("meta.json"), b"old").unwrap();
    // No saved key yet: this is an index of the old passphrase-derived key.
    assert!(block(store.search_store(PASSPHRASE)).is_ok());
    assert!(!room.exists(), "the old index is gone, the backfill rebuilds it");
    fs::create_dir_all(&room).unwrap();
    assert!(block(store.search_store(PASSPHRASE)).is_ok());
    assert!(room.exists(), "with the key saved, the index is kept");
}

#[test]
fn indexed_message_is_found_after_restart_with_the_saved_key() {
    use matrix_sdk::{authentication::matrix::MatrixSession, ruma::{room_id, serde::Raw, user_id}, SessionMeta, SessionTokens};
    let root = TestRoot::new("search-restart");
    let url = crate::discovery::HomeserverUrl::parse("https://example.invalid").unwrap();
    let room_id = room_id!("!r:example.org");
    let store = AccountStore::create(&root.0, AccountId::new(4)).unwrap();
    // A saved joined room, as a previous sync leaves it.
    block(async {
        let state = matrix_sdk::SqliteStateStore::open(&store.path, Some(PASSPHRASE)).await.unwrap();
        let mut changes = matrix_sdk::StateChanges::default();
        changes.add_room(matrix_sdk::RoomInfo::new(room_id, matrix_sdk::RoomState::Joined));
        matrix_sdk::StateStore::save_changes(&state, &changes).await.unwrap();
    });
    drop(store);
    let open = || {
        let store = AccountStore::open(&root.0, AccountId::new(4)).unwrap();
        let client = block(async {
            let client = store.client(&url, PASSPHRASE, reqwest::Client::new()).await.ok().unwrap();
            let meta = SessionMeta { user_id: user_id!("@a:example.org").to_owned(), device_id: "DEV".into() };
            let tokens = SessionTokens { access_token: "t".into(), refresh_token: None };
            client.restore_session(MatrixSession { meta, tokens }).await.unwrap();
            client
        });
        (store, client)
    };
    let (store, client) = open();
    block(async {
        let event = Raw::from_json_string(
            r#"{"type":"m.room.message","event_id":"$e:example.org","sender":"@a:example.org","origin_server_ts":1700000000000,"content":{"msgtype":"m.text","body":"ciao mondo"}}"#.to_owned(),
        )
        .unwrap();
        let event = matrix_sdk::deserialized_responses::TimelineEvent::from_plaintext(event);
        // The index reads edits from the event cache: the message has to be there, as after a sync.
        use matrix_sdk::linked_chunk::{ChunkIdentifier, LinkedChunkId, Position, Update};
        let chunk = ChunkIdentifier::new(0);
        client.event_cache_store().lock().await.unwrap().as_clean().unwrap().handle_linked_chunk_updates(
            LinkedChunkId::Room(room_id),
            vec![Update::NewItemsChunk { previous: None, new: chunk, next: None }, Update::PushItems { at: Position::new(chunk, 0), items: vec![event.clone()] }],
        ).await.unwrap();
        assert!(crate::search_index::index_events(&client, room_id, vec![event]).await);
        let found = client.get_room(room_id).unwrap().search("ciao mo", 10, None).await.unwrap();
        assert_eq!(found.events.len(), 1);
    });
    drop((client, store));
    let (_store, client) = open();
    let found = block(client.get_room(room_id).unwrap().search("ciao mo", 10, None)).unwrap();
    assert_eq!(found.events.len(), 1, "the reopened index reads with the saved key");
}

#[test]
fn message_index_is_private_per_account_and_forgotten_at_logout() {
    let root = TestRoot::new("search-index");
    let (a, b) = (AccountStore::create(&root.0, AccountId::new(1)).unwrap(), AccountStore::create(&root.0, AccountId::new(2)).unwrap());
    assert_ne!(a.search_dir(), b.search_dir());
    for store in [&a, &b] {
        assert!(block(store.search_store(PASSPHRASE)).is_ok());
        let mode = fs::metadata(store.search_dir()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "the index is owner-only");
        // What the SDK leaves in it: a directory per room, files inside.
        let room = store.search_dir().join("!room:example.org");
        fs::create_dir(&room).unwrap();
        fs::write(room.join("meta.json"), b"x").unwrap();
    }
    // A second call finds the directory again; it is not an error.
    assert!(block(a.search_store(PASSPHRASE)).is_ok());
    a.forget().unwrap();
    assert!(!a.search_dir().exists(), "logout removes the index");
    assert!(b.search_dir().join("!room:example.org/meta.json").exists(), "another account keeps its own");
}

#[test]
fn media_store_survives_restart_keeps_retention_and_is_forgotten_at_logout() {
    use matrix_sdk::media::{MediaFormat, MediaRequestParameters, store::IgnoreMediaRetentionPolicy};
    let root = TestRoot::new("media-store");
    let store = AccountStore::create(&root.0, AccountId::new(280)).unwrap();
    let url = crate::discovery::HomeserverUrl::parse("https://example.invalid").unwrap();
    let request = MediaRequestParameters {
        source: matrix_sdk::ruma::events::room::MediaSource::Plain("mxc://example.invalid/thumb".into()),
        format: MediaFormat::File,
    };
    const SECRET: &[u8] = b"thumb-bytes-recognisable-sequence-0123456789-abcdefghij";
    // Every file of the account directory (sqlite3, -wal, -shm) holds the sequence or not.
    let on_disk = |dir: &std::path::Path| fs::read_dir(dir).unwrap().any(|f| {
        let bytes = fs::read(f.unwrap().path()).unwrap_or_default();
        bytes.windows(SECRET.len()).any(|w| w == SECRET)
    });
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let first = store.client(&url, PASSPHRASE, reqwest::Client::new()).await.unwrap();
        let policy = first.media().media_retention_policy().await.unwrap();
        assert_eq!(policy.max_cache_size, Some(2048 * 1024 * 1024));
        assert_eq!(policy.last_access_expiry, Some(std::time::Duration::from_secs(30 * 24 * 3600)));
        first.media_store().lock().await.unwrap()
            .add_media_content(&request, SECRET.to_vec(), IgnoreMediaRetentionPolicy::No).await.unwrap();
        drop(first);
        assert!(!on_disk(&store.path), "media bytes are sealed at rest");
        // Positive control: the same scan sees the bytes in a store opened without a passphrase.
        let plain_dir = root.0.join("plain");
        fs::create_dir(&plain_dir).unwrap();
        let plain = matrix_sdk::Client::builder().homeserver_url("https://example.invalid").sqlite_store(&plain_dir, None).build().await.unwrap();
        plain.media_store().lock().await.unwrap()
            .add_media_content(&request, SECRET.to_vec(), IgnoreMediaRetentionPolicy::No).await.unwrap();
        drop(plain);
        assert!(on_disk(&plain_dir), "the scan finds unsealed bytes");
        // Restart: the host does not resolve, so a hit can only come from the disk store.
        let second = store.client(&url, PASSPHRASE, reqwest::Client::new()).await.unwrap();
        assert_eq!(second.media().get_media_content(&request, true).await.unwrap(), SECRET);
        drop(second);
        store.forget().unwrap();
        let third = store.client(&url, PASSPHRASE, reqwest::Client::new()).await.unwrap();
        assert!(third.media_store().lock().await.unwrap().get_media_content(&request).await.unwrap().is_none(), "logout wipes the media store");
    });
}

/// Every video within the receive cap fits in the store (the store counts the sealed bytes, a little more than the file).
#[test]
fn a_video_as_large_as_the_receive_cap_is_stored() {
    use matrix_sdk::media::{MediaFormat, MediaRequestParameters, store::IgnoreMediaRetentionPolicy};
    let root = TestRoot::new("media-largest");
    let store = AccountStore::create(&root.0, AccountId::new(281)).unwrap();
    let url = crate::discovery::HomeserverUrl::parse("https://example.invalid").unwrap();
    let request = MediaRequestParameters {
        source: matrix_sdk::ruma::events::room::MediaSource::Plain("mxc://example.invalid/video".into()),
        format: MediaFormat::File,
    };
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let client = store.client(&url, PASSPHRASE, reqwest::Client::new()).await.unwrap();
        let bytes = vec![0xA5; crate::video_file::MAX_VIDEO_BYTES];
        let cached = client.media_store().lock().await.unwrap();
        cached.add_media_content(&request, bytes, IgnoreMediaRetentionPolicy::No).await.unwrap();
        assert_eq!(cached.get_media_content(&request).await.unwrap().map(|b| b.len()), Some(crate::video_file::MAX_VIDEO_BYTES));
    });
}

#[test]
fn avatar_is_never_plain_on_disk_and_old_plain_files_go_at_open() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let root = TestRoot::new("avatar-sealed");
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_fn(16, 16, |x, y| image::Rgb([x as u8 * 16, y as u8 * 16, 7])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let png = png.into_inner();
    let plain = |dir: &std::path::Path| {
        let mut hits = Vec::new();
        files_containing(dir, &png, &mut hits);
        hits
    };
    // What an older version left behind; it is also the positive control of the scan.
    drop(AccountStore::create(&root.0, AccountId::new(9)).unwrap());
    let legacy = root.0.join("account-9-avatars");
    fs::create_dir(&legacy).unwrap();
    fs::write(legacy.join("example.invalid-old"), &png).unwrap();
    assert_eq!(plain(&root.0).len(), 1, "the scan sees a plain picture");
    block(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = crate::discovery::HomeserverUrl::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let body = png.clone();
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") {
                    let Ok(byte) = stream.read_u8().await else { break };
                    headers.push(byte);
                }
                let out = if String::from_utf8_lossy(&headers).contains("/versions") { br#"{"versions":["v1.1"]}"#.to_vec() } else { body.clone() };
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", out.len()).as_bytes()).await;
                let _ = stream.write_all(&out).await;
            }
        });
        let store = AccountStore::open(&root.0, AccountId::new(9)).unwrap();
        assert!(!legacy.exists(), "plain files of older versions are removed at open");
        let client = store.client(&url, PASSPHRASE, reqwest::Client::new()).await.ok().unwrap();
        let mxc = "mxc://example.invalid/face";
        assert_eq!(store.avatars.get(&client, mxc).await.as_deref(), Some(png.as_slice()));
        assert_eq!(plain(&root.0), Vec::<std::path::PathBuf>::new(), "no picture in the clear under the account root");
        assert_eq!(store.avatars.get(&client, mxc).await.as_deref(), Some(png.as_slice()));
        assert_eq!(store.avatars.downloads(), 1, "the second request does not download");
        // Restart with the server gone: only the sealed store can answer.
        server.abort();
        drop(client);
        drop(store);
        let store = AccountStore::open(&root.0, AccountId::new(9)).unwrap();
        let client = store.client(&url, PASSPHRASE, reqwest::Client::new()).await.ok().unwrap();
        assert_eq!(store.avatars.get(&client, mxc).await.as_deref(), Some(png.as_slice()));
        assert_eq!(store.avatars.downloads(), 0);
        assert!(plain(&root.0).is_empty());
    });
}

#[test]
fn an_entry_gone_after_listing_is_skipped_but_links_and_dirs_stay_refused() {
    let root = TestRoot::new("vanished-entry");
    let file = root.0.join("state.sqlite3");
    fs::write(&file, b"x").unwrap();
    // SQLite removes its -wal late: listed by read_dir, gone at stat time.
    assert!(AccountStore::regular_file(&root.0.join("state.sqlite3-wal")).is_ok());
    assert!(AccountStore::regular_file(&file).is_ok());
    let link = root.0.join("link");
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(AccountStore::regular_file(&link).is_err());
    let dir = root.0.join("dir");
    fs::create_dir(&dir).unwrap();
    assert!(AccountStore::regular_file(&dir).is_err());
    fs::hard_link(&file, root.0.join("second-name")).unwrap();
    assert!(AccountStore::regular_file(&file).is_err());
}
