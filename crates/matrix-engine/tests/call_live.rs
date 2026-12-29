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

    // The row of this ring as «Status», once it says `want`.
    let row = async |room: &matrix_sdk::Room, timeline: &Arc<Timeline>, want: &str| {
        let mut last = String::new();
        for _ in 0..150 {
            let rows = rows_for_test(room, timeline).await;
            last = rows.iter().find(|r| r.event_id.as_str() == ring.as_str()).map_or_else(|| "no row".into(), |r| format!("{:?}", r.status_row.as_ref().map(|s| &s.status)));
            if last.contains(want) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("want {want}, got {last}");
    };
    row(&bob_room, &timeline, "Call { mine: false, live: true }").await;
    call.leave().await;
    drain.await.unwrap();
    row(&bob_room, &timeline, "Call { mine: false, live: false }").await;

    bob_sync.stop().await;
    let session = bob.matrix_auth().session().unwrap();
    drop((timeline, bob_room, bob_sync, bob));
    let again = build(Some(store.clone())).await.unwrap();
    again.set_sliding_sync_version(Version::Unstable);
    again.restore_session(session).await.unwrap();
    let (again_sync, room) = synced(&again).await;
    let timeline = Arc::new(room.timeline().await.unwrap());
    row(&room, &timeline, "Call { mine: false, live: false }").await;
    again_sync.stop().await;
    alice_sync.stop().await;
    let _ = std::fs::remove_dir_all(store);
}
