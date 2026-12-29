//! Call signalling against a disposable MatrixRTC server: sign in, sync like the app, join the
//! call and print what the media layer would get (never a token or a key).
//!
//! CALL_CREDS=<creds.json> CALL_USER=alice CALL_SECONDS=60 [CALL_SFU=1] [CALL_PLAIN=1] \
//!   cargo test -p matrix-engine --features sdk --test call_live -- --ignored --nocapture

#![recursion_limit = "512"]
use std::{sync::Arc, time::Duration};

use matrix_engine::room_sync::rows_for_test;
use matrix_engine::sdk::{self as matrix_sdk, Client, ruma::RoomId, sliding_sync::Version};
use matrix_engine::sdk_ui::sync_service::SyncService;
use matrix_engine::sdk_ui::timeline::{RoomExt, Timeline};

#[tokio::test]
#[ignore = "needs a MatrixRTC server"]
async fn call_live() {
    tracing_subscriber::fmt()
        .with_env_filter("matrix_engine=info,matrix_sdk_base::sticky=debug")
        .init();
    let env = |name: &str| std::env::var(name).ok();
    let creds = std::fs::read_to_string(env("CALL_CREDS").expect("CALL_CREDS")).unwrap();
    let creds: serde_json::Value = serde_json::from_str(&creds).unwrap();
    let user = env("CALL_USER").unwrap_or_else(|| "alice".into());
    let seconds: u64 = env("CALL_SECONDS")
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);

    let client = Client::builder()
        .homeserver_url(creds["homeserver_url"].as_str().unwrap())
        .disable_well_known_lookup(true)
        .build()
        .await
        .unwrap();
    client.set_sliding_sync_version(Version::Unstable);
    let password = creds["users"][&user]["password"].as_str().unwrap();
    client
        .matrix_auth()
        .login_username(&user, password)
        .send()
        .await
        .unwrap();
    println!(
        "signed in as {} device {}",
        client.user_id().unwrap(),
        client.device_id().unwrap()
    );

    let sync = SyncService::builder(client.clone()).build().await.unwrap();
    sync.start().await;
    let room_id = RoomId::parse(creds["room_id"].as_str().unwrap()).unwrap();
    let room = loop {
        if let Some(room) = client.get_room(&room_id)
            && room
                .latest_encryption_state()
                .await
                .is_ok_and(|s| s.is_encrypted())
        {
            break room;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    println!("sync running, room loaded");
    if env("CALL_PLAIN").is_some() {
        println!(
            "join: {:?}",
            matrix_engine::call::join(room).await.map(|_| ())
        );
        return;
    }

    let (call, mut commands) = matrix_engine::call::join(room).await.expect("join");
    let started = std::time::Instant::now();
    let printer = tokio::spawn(async move {
        while let Some(command) = commands.recv().await {
            println!("[{:>3}s] command {command:?}", started.elapsed().as_secs());
        }
    });
    if env("CALL_SFU").is_some() {
        call.sfu_connected().await;
    }
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    println!("leaving");
    call.leave().await;
    printer.await.unwrap();
    sync.stop().await;
}

/// The call row on the other side, encrypted room: there while the caller is in the call, still there (over) after it left and
/// after a restart. CALL_CREDS=<creds.json> cargo test -p matrix-engine --features sdk --test call_live rows -- --ignored
#[tokio::test]
#[ignore = "needs a MatrixRTC server"]
async fn call_rows_live() {
    let creds = std::fs::read_to_string(std::env::var("CALL_CREDS").expect("CALL_CREDS")).unwrap();
    let creds: serde_json::Value = serde_json::from_str(&creds).unwrap();
    let store = std::env::temp_dir().join(format!("gnobbi-call-rows-{}", std::process::id()));
    let room_id = RoomId::parse(creds["room_id"].as_str().unwrap()).unwrap();
    let build = |dir: Option<std::path::PathBuf>| {
        let mut builder = Client::builder().homeserver_url(creds["homeserver_url"].as_str().unwrap()).disable_well_known_lookup(true);
        if let Some(dir) = dir {
            builder = builder.sqlite_store(dir, None);
        }
        builder.build()
    };
    let login = async |client: &Client, user: &str| {
        client.set_sliding_sync_version(Version::Unstable);
        client.matrix_auth().login_username(user, creds["users"][user]["password"].as_str().unwrap()).send().await.unwrap();
    };
    let synced = async |client: &Client| {
        let sync = SyncService::builder(client.clone()).build().await.unwrap();
        sync.start().await;
        let room = loop {
            if let Some(room) = client.get_room(&room_id)
                && room.latest_encryption_state().await.is_ok_and(|s| s.is_encrypted())
            {
                break room;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        (sync, room)
    };
    let alice = build(None).await.unwrap();
    login(&alice, "alice").await;
    let bob = build(Some(store.clone())).await.unwrap();
    login(&bob, "bob").await;
    let (alice_sync, alice_room) = synced(&alice).await;
    let (bob_sync, bob_room) = synced(&bob).await;
    let timeline = Arc::new(bob_room.timeline().await.unwrap());

    let (call, mut commands) = matrix_engine::call::join(alice_room.clone()).await.expect("join");
    let drain = tokio::spawn(async move { while commands.recv().await.is_some() {} });
    call.sfu_connected().await;
    let ring = matrix_engine::call::ringing::ring(&alice_room).await.expect("rung");

    // The row of `ring` as «Status», once it says `want`.
    let row = async |room: &matrix_sdk::Room, timeline: &Arc<Timeline>, ring: &matrix_sdk::ruma::EventId, want: &str| {
        let mut last = String::new();
        println!("waiting: {ring} {want}");
        for turn in 0..150 {
            // After a restart or a gap in the sync the row may be older than what is loaded.
            if turn % 10 == 9 && last == "no row" {
                let _ = timeline.paginate_backwards(50).await;
            }
            let rows = rows_for_test(room, timeline).await;
            last = rows.iter().find(|r| r.event_id.as_str() == ring.as_str()).map_or_else(|| "no row".into(), |r| format!("{:?}", r.status_row.as_ref().map(|s| &s.status)));
            if last.contains(want) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("want {want}, got {last}");
    };
    row(&bob_room, &timeline, &ring, "Call { mine: false, live: true,").await;
    call.leave().await;
    drain.await.unwrap();
    row(&bob_room, &timeline, &ring, "live: false, end: Unanswered }").await;

    // Rung again and refused.
    let (call, mut commands) = matrix_engine::call::join(alice_room.clone()).await.expect("join");
    let drain = tokio::spawn(async move { while commands.recv().await.is_some() {} });
    call.sfu_connected().await;
    let refused = matrix_engine::call::ringing::ring(&alice_room).await.expect("rung");
    row(&bob_room, &timeline, &refused, "live: true,").await;
    assert!(matrix_engine::call::ringing::decline(&bob_room, &refused).await);
    call.leave().await;
    drain.await.unwrap();
    row(&bob_room, &timeline, &refused, "live: false, end: Declined }").await;

    // Rung a third time, answered and hung up after a few seconds.
    let (call, mut commands) = matrix_engine::call::join(alice_room.clone()).await.expect("join");
    let drain = tokio::spawn(async move { while commands.recv().await.is_some() {} });
    call.sfu_connected().await;
    let answered = matrix_engine::call::ringing::ring(&alice_room).await.expect("rung");
    let (answer, mut commands) = matrix_engine::call::join(bob_room.clone()).await.expect("answer");
    let drain_bob = tokio::spawn(async move { while commands.recv().await.is_some() {} });
    answer.sfu_connected().await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    answer.leave().await;
    drain_bob.await.unwrap();
    call.leave().await;
    drain.await.unwrap();
    row(&bob_room, &timeline, &answered, "live: false, end: Lasted(").await;
    row(&alice_room, &Arc::new(alice_room.timeline().await.unwrap()), &answered, "Call { mine: true, live: false, end: Lasted(").await;
    row(&bob_room, &timeline, &ring, "end: Unanswered }").await;

    // Answered, but the media of one side never connects (as with an unreachable SFU): no duration.
    let mut failed = Vec::new();
    for (alice_media, bob_media) in [(true, false), (false, true)] {
        let (call, mut commands) = matrix_engine::call::join(alice_room.clone()).await.expect("join");
        let drain = tokio::spawn(async move { while commands.recv().await.is_some() {} });
        if alice_media {
            call.sfu_connected().await;
        }
        let ring = matrix_engine::call::ringing::ring(&alice_room).await.expect("rung");
        let (answer, mut commands) = matrix_engine::call::join(bob_room.clone()).await.expect("answer");
        let drain_bob = tokio::spawn(async move { while commands.recv().await.is_some() {} });
        if bob_media {
            answer.sfu_connected().await;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        // The side without media gives up first, as the app does.
        let (first, second) = if bob_media { (call, answer) } else { (answer, call) };
        first.leave().await;
        second.leave().await;
        drain.await.unwrap();
        drain_bob.await.unwrap();
        row(&bob_room, &timeline, &ring, "live: false, end: Unanswered }").await;
        failed.push(ring);
    }
    // One row per ring: five attempts, five rows, also the two made within the same minute.
    let rows = rows_for_test(&bob_room, &timeline).await;
    let calls = rows.iter().filter(|r| matches!(r.status_row.as_ref().map(|s| &s.status), Some(matrix_engine::status_line::Status::Call { .. }))).count();
    assert_eq!(calls, 5, "one row per attempt");

    bob_sync.stop().await;
    let session = bob.matrix_auth().session().unwrap();
    drop((timeline, bob_room, bob_sync, bob));
    let again = build(Some(store.clone())).await.unwrap();
    again.set_sliding_sync_version(Version::Unstable);
    again.restore_session(session).await.unwrap();
    let (again_sync, room) = synced(&again).await;
    let timeline = Arc::new(room.timeline().await.unwrap());
    row(&room, &timeline, &ring, "end: Unanswered }").await;
    row(&room, &timeline, &refused, "end: Declined }").await;
    row(&room, &timeline, &answered, "end: Lasted(").await;
    for ring in &failed {
        row(&room, &timeline, ring, "end: Unanswered }").await;
    }
    again_sync.stop().await;
    alice_sync.stop().await;
    let _ = std::fs::remove_dir_all(store);
}
