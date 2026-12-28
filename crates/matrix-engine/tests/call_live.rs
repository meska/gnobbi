//! Call signalling against a disposable MatrixRTC server: sign in, sync like the app, join the
//! call and print what the media layer would get (never a token or a key).
//!
//! CALL_CREDS=<creds.json> CALL_USER=alice CALL_SECONDS=60 [CALL_SFU=1] [CALL_PLAIN=1] \
//!   cargo test -p matrix-engine --features sdk --test call_live -- --ignored --nocapture

use std::time::Duration;

use matrix_engine::sdk::{Client, ruma::RoomId, sliding_sync::Version};
use matrix_engine::sdk_ui::sync_service::SyncService;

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
