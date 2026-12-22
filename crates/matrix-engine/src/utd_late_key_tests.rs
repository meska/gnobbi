// RED tests: a message whose Megolm key reaches the app device LATE must start as «Cifrato · chiavi non disponibili»,
// make the client ask for the key, and turn into text in the open room without a restart.
// Scenario (both servers, synthetic accounts): `bob` is the bridge (a plain SDK client that opens a NEW Megolm session);
// `alice` has an old device (D1, cross-signed) and the app device (D2, the real RoomListWorker) is created AFTER the send.
//   to-device: D1 holds the key (its backup is off); D2 (verified by the recovery key) asks for it; D1 trusts D2 and may forward the key (late to-device).
//   backup:    D1 holds the key later than D2's first read and uploads it to alice's key backup; D2 already has the
//              backup key (recovery key imported). The key reaches D2 late through the backup.
// Per scenario four checks, all printed as one `UTD-LATE` line (A..D) and all asserted at the end:
//   A the row starts as UTD (`utd`, text «Cifrato …»)        B D1 receives an `m.room_key_request` from D2
//   C the worker emits `TimelineActivity` for the room        D the next live read of the open room returns the plain text
// Run one at a time per server (the runner starts a fresh homeserver per contract):
//   tools/ct.sh 'python3 tools/auth_smoke.py --filter disposable_utd_late_key --server synapse|tuwunel'
// Limit: in the backup scenario D1 could also forward the key (trusted D2) once forwarding is on; the line says which of
// the two paths delivered nothing, not which delivered.

/// The SDK only asks for a missing key, and only answers such a request, when `automatic-room-key-forwarding` is
/// built in. No server needed: the flags of a fresh machine are the build's.
#[test]
fn sdk_build_asks_for_missing_room_keys_and_forwards_them() {
    runtime().block_on(async {
        let machine = matrix_sdk_crypto::OlmMachine::new(
            matrix_sdk::ruma::user_id!("@probe:matrix-desktop.test"),
            matrix_sdk::ruma::device_id!("PROBE"),
        )
        .await;
        assert!(machine.are_room_key_requests_enabled(), "outgoing m.room_key_request is off in this build");
        assert!(machine.is_room_key_forwarding_enabled(), "answering m.room_key_request (forwarding) is off in this build");
    });
}

#[test]
#[ignore = "requires disposable homeserver; run through tools/auth_smoke.py"]
fn disposable_utd_late_key_to_device() {
    utd_late_key(false);
}

#[test]
#[ignore = "requires disposable homeserver; run through tools/auth_smoke.py"]
fn disposable_utd_late_key_backup() {
    utd_late_key(true);
}

fn utd_late_key(via_backup: bool) {
    use crate::{
        RoomListEvent, RoomSyncStatus, ViewRequests,
        history::{HistoryEvent, HistoryRequest},
        room_sync::RoomListWorker,
    };
    use matrix_domain::{RoomId, RoomScope};
    use matrix_sdk::{
        config::SyncSettings,
        deserialized_responses::TimelineEventKind,
        ruma::events::{
            room::message::RoomMessageEventContent,
            room_key_request::{Action, ToDeviceRoomKeyRequestEvent},
        },
    };
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use std::time::Duration;

    const BODY: &str = "late key città 🦀";
    let config = fixture();
    let server = config["server"].as_str().unwrap_or("?").to_owned();
    let case = if via_backup { "backup" } else { "to-device" };
    let rt = runtime();
    let mut fails: Vec<String> = Vec::new();
    let mut seen: [String; 4] = std::array::from_fn(|_| "?".to_string());

    let (bridge, old, room, m1, recovery_key) = rt.block_on(async {
        let bridge = login(&config, "bob", 91).await.client.unwrap();
        let old = login(&config, "alice", 90).await.client.unwrap();
        for client in [&bridge, &old] {
            client.encryption().wait_for_e2ee_initialization_tasks().await;
        }
        old.encryption().bootstrap_cross_signing_if_needed(None).await.expect("D1 cross-signing");
        // D2 must be verified to ask for a key (the SDK asks only if some own device is verified for it): both cases hand it
        // the recovery key. The to-device case switches the backup off, so the key can only come from D1.
        let recovery_key = old.encryption().recovery().enable().wait_for_backups_to_upload().await.expect("D1 recovery and backup");
        if !via_backup {
            old.encryption().backups().disable().await.expect("D1 switches the backup off");
        }
        let room = room_request(&config, "bob", reqwest::Method::POST, "createRoom", serde_json::json!({
            "visibility": "private", "preset": "private_chat", "invite": ["@alice:matrix-desktop.test"],
            "initial_state": [{"type": "m.room.encryption", "state_key": "",
                "content": {"algorithm": "m.megolm.v1.aes-sha2"}}]})).await["room_id"].as_str().unwrap().to_owned();
        room_request(&config, "alice", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
        let room_id = matrix_sdk::ruma::RoomId::parse(&room).unwrap();
        // The bridge syncs only now and never again: it must not learn the app device D2 (created below).
        for _ in 0..2 {
            bridge.sync_once(SyncSettings::default()).await.unwrap();
            old.sync_once(SyncSettings::default()).await.unwrap();
        }
        // D1 offline while the bridge sends (backup case): the key waits in the server queue until D1 syncs again.
        let bridge_room = bridge.get_room(&room_id).expect("bridge room");
        let members = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if bridge_room.joined_user_ids().await.map(|m| m.len()).unwrap_or(0) == 2 { break; }
                bridge.sync_once(SyncSettings::default()).await.unwrap();
            }
        }).await;
        assert!(members.is_ok(), "bridge sees alice joined");
        let m1 = bridge_room.send(RoomMessageEventContent::text_plain(BODY)).await.unwrap().response.event_id;
        (bridge, old, room, m1, recovery_key)
    });
    let room_id = matrix_sdk::ruma::RoomId::parse(&room).unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = requests.clone();
    old.add_event_handler(move |event: ToDeviceRoomKeyRequestEvent| {
        let counter = counter.clone();
        async move {
            if matches!(event.content.action, Action::Request) {
                counter.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    // The two cases differ in when D1 receives the key: before D2 exists (to-device) or after D2's first read (backup).
    let spawn_sync = |client: &matrix_sdk::Client| {
        let client = client.clone();
        rt.spawn(async move { let _ = client.sync(SyncSettings::default()).await; })
    };
    let mut old_sync = (!via_backup).then(|| spawn_sync(&old));
    if !via_backup {
        rt.block_on(async {
            let old_room = old.get_room(&room_id).expect("D1 room");
            let ok = tokio::time::timeout(Duration::from_secs(40), async {
                loop {
                    if matches!(old_room.event(&m1, None).await, Ok(e) if !matches!(e.kind, TimelineEventKind::UnableToDecrypt { .. })) { break; }
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            }).await;
            assert!(ok.is_ok(), "D1 holds the key of the new session before D2 exists");
        });
    }

    // D2: the real worker of the app, logged in AFTER the send.
    let login_config = config.clone();
    let trusting = (!via_backup).then(|| old.clone());
    let (mut worker, mut events) = RoomListWorker::spawn(move || async move {
        let session = login(&login_config, "alice", 92).await;
        let client = session.client.as_ref().unwrap();
        client.encryption().wait_for_e2ee_initialization_tasks().await;
        client.encryption().recovery().recover(&recovery_key).await.expect("D2 imports the recovery key");
        // D1 must know and trust D2 before D2 asks: the SDK drops a request from an unknown device and never re-sends it.
        if let Some(old) = trusting {
            // One sync without rooms: it publishes D2's device keys, no event is decrypted yet.
            let mut filter = matrix_sdk::ruma::api::client::filter::FilterDefinition::default();
            filter.room.rooms = Some(Vec::new());
            client.sync_once(SyncSettings::default().filter(filter.into())).await.expect("D2 publishes its device keys");
            let device = tokio::time::timeout(Duration::from_secs(40), async {
                loop {
                    let _ = old.encryption().request_user_identity(old.user_id().unwrap()).await;
                    let devices = old.encryption().get_user_devices(old.user_id().unwrap()).await.unwrap();
                    if let Some(d) = devices.devices().find(|d| Some(d.device_id()) != old.device_id()) { break d; }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }).await.expect("D1 sees the app device D2");
            device.verify().await.expect("D1 cross-signs D2");
        }
        Ok(session)
    }).unwrap();
    let (mut commands, mut history) = worker.take_history_route().unwrap();
    let scope = RoomScope { account_id: AccountId::new(92), room_id: RoomId::new(&room) };
    rt.block_on(async {
        let mut views = ViewRequests::new();
        let mut read = async |open: bool| -> Option<HistoryEvent> {
            let tag = views.start(scope.clone()).unwrap();
            commands.send(HistoryRequest { tag, before: None, open, until: None }).await.ok()?;
            let result = tokio::time::timeout(Duration::from_secs(15), history.recv()).await.ok()??;
            let page = result.page.ok()?;
            page.events.into_iter().find(|e| e.event_id.as_str() == m1.as_str())
        };
        tokio::time::timeout(Duration::from_secs(40), async {
            while !matches!(events.recv().await, Some(RoomListEvent::Status(RoomSyncStatus::Ready))) {}
        }).await.expect("D2 worker ready");
        // To-device: the key follows D2's first read at once, so the noise of the first sync is dropped before it.
        while !via_backup && let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(500), events.recv()).await {}
        // Wait until the room is known to D2 and the row exists: the row is the unreadable one.
        let first = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(row) = read(true).await { break row; }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }).await.expect("the encrypted event is listed on D2");
        seen[0] = format!("utd={} body={:?}", first.utd, first.body);
        if !(first.utd && first.body.starts_with("Cifrato")) {
            fails.push(format!("A: the row must start as UTD «Cifrato …», got {}", seen[0]));
        }

        // Late key.
        while via_backup && let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(500), events.recv()).await {}
        if via_backup {
            old_sync = Some(spawn_sync(&old));
        } else {
            // The key travels by to-device only: nothing to do here but wait for it (D1 answers the request).
        }
        let activity = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Some(RoomListEvent::TimelineActivity(actual)) = events.recv().await && actual == scope { break; }
            }
        }).await.is_ok();
        seen[2] = format!("{activity}");
        if !activity {
            fails.push("C: no TimelineActivity for the room after the key arrived (the open view is never told to re-read)".into());
        }
        tokio::time::sleep(Duration::from_secs(if activity { 0 } else { 5 })).await;
        let sent_requests = requests.load(Ordering::SeqCst);
        seen[1] = format!("{sent_requests} m.room_key_request(s) seen by D1");
        if sent_requests == 0 {
            fails.push("B: D1 never received an m.room_key_request from D2 (no key request started)".into());
        }
        // D: re-read until readable (the app re-reads on activity), at most 20 s.
        let started = std::time::Instant::now();
        let last = loop {
            let row = read(false).await;
            if row.as_ref().is_some_and(|r| !r.utd) || started.elapsed() > Duration::from_secs(20) { break row; }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        seen[3] = format!("{:?} after {:.1}s", last.as_ref().map(|r| (r.utd, r.body.clone())), started.elapsed().as_secs_f32());
        if !last.as_ref().is_some_and(|r| !r.utd && r.body == BODY) {
            fails.push(format!("D: the row must become the plain text without a restart, got {}", seen[3]));
        }
    });
    eprintln!("UTD-LATE {server} {case} | A {} | B {} | C activity={} | D {}", seen[0], seen[1], seen[2], seen[3]);
    if let Some(task) = old_sync { task.abort(); }
    let _ = worker.shutdown();
    drop(bridge);
    assert!(fails.is_empty(), "UTD late key {server}/{case} RED: {fails:#?}");
}
