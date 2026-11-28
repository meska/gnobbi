//! «Upgrade room version» on a disposable Synapse (default room version 12) answered slowly, like a loaded server:
//! the client's default request timeout (10 s in the app, 2 s here) must not turn an upgrade the server completes into a failure,
//! and the old room must be replaced (tombstone) in the client within a sync.
#![cfg(all(feature = "sdk", unix))]
#![recursion_limit = "256"]
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{
    operations::{recommended_room_version, upgrade_room},
    sdk::{
        Client,
        reqwest::Certificate,
        ruma::api::client::room::create_room::v3::{Request as CreateRoomRequest, RoomPreset},
        ruma::RoomVersionId,
        sliding_sync::VersionBuilder,
    },
};
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}};

const SERVER: &str = "matrix-desktop.test";

fn config() -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").expect("FIXTURE_AUTH_CONFIG required")).unwrap()).unwrap()
}

async fn login(config: &serde_json::Value, who: &str) -> Client {
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let client = Client::builder().homeserver_url(config["url"].as_str().unwrap()).add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()]).build().await.unwrap();
    client.matrix_auth().login_username(format!("@{who}:{SERVER}"), config[format!("{who}_password")].as_str().unwrap()).send().await.unwrap();
    client
}

async fn plain(config: &serde_json::Value, who: &str, url: &str) -> Client {
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let client = Client::builder()
        .homeserver_url(url)
        .request_config(matrix_engine::sdk::config::RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(2)))
        .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()])
        .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
        .build()
        .await
        .unwrap();
    // Not `login_username`: the login answer carries the server's own base URL (well-known), which would replace the relay.
    let direct = login(config, who).await.matrix_auth().session().unwrap();
    client.matrix_auth().restore_session(direct, matrix_engine::sdk::store::RoomLoadSettings::default()).await.unwrap();
    client
}

/// A TCP relay to the server that holds every answer back by `delay` while `slow` is set (TLS passes through untouched).
async fn slow_relay(target: String, slow: Arc<AtomicBool>, delay: Duration) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut client, _) = listener.accept().await.unwrap();
            let (target, slow) = (target.clone(), slow.clone());
            tokio::spawn(async move {
                let Ok(mut server) = TcpStream::connect(target).await else { return };
                let (mut cr, mut cw) = client.split();
                let (mut sr, mut sw) = server.split();
                let up = tokio::io::copy(&mut cr, &mut sw);
                let down = async {
                    let mut buf = vec![0; 16384];
                    loop {
                        let n = sr.read(&mut buf).await?;
                        if n == 0 { return std::io::Result::Ok(()) }
                        if slow.load(Ordering::Relaxed) { tokio::time::sleep(delay).await }
                        cw.write_all(&buf[..n]).await?;
                    }
                };
                let _ = tokio::join!(up, down);
            });
        }
    });
    port
}

#[test]
#[ignore = "requires the timeline_probe script (PROBE_TARGET=room_upgrade_live)"]
fn slow_upgrade_answers_success_and_replaces_the_room() {
    let config = config();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let direct = config["url"].as_str().unwrap().to_owned();
        let target = direct.trim_start_matches("https://").trim_end_matches('/').to_owned();
        let slow = Arc::new(AtomicBool::new(false));
        let port = slow_relay(target, slow.clone(), Duration::from_secs(3)).await;
        let alice = plain(&config, "alice", &format!("https://localhost:{port}/")).await;
        recommended_room_version(&alice).await.expect("capabilities"); // cached from here on
        for round in 1..=5 {
            slow.store(false, Ordering::Relaxed);
            let room = alice
                .create_room(matrix_engine::sdk::ruma::assign!(CreateRoomRequest::new(), { preset: Some(RoomPreset::PublicChat), room_version: Some(RoomVersionId::V9) }))
                .await
                .unwrap();
            let start = Instant::now();
            while alice.get_room(room.room_id()).is_none_or(|r| r.state() != matrix_engine::sdk::RoomState::Joined || r.clone_info().room_version().is_none()) {
                assert!(start.elapsed() < Duration::from_secs(20), "room not synced");
                alice.sync_once(Default::default()).await.ok();
            }
            let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(room.room_id().as_str()) };
            slow.store(true, Ordering::Relaxed);
            let at = Instant::now();
            let result = upgrade_room(&alice, AccountId::new(1), &scope).await;
            slow.store(false, Ordering::Relaxed);
            println!("[round {round}] {result:?} in {:.1} s", at.elapsed().as_secs_f32());
            let new = result.expect("an upgrade the server completes must be a success");
            assert_ne!(new.room_id, scope.room_id);
            let start = Instant::now();
            while !alice.get_room(room.room_id()).is_some_and(|r| r.is_tombstoned()) {
                assert!(start.elapsed() < Duration::from_secs(20), "tombstone not seen by the client");
                alice.sync_once(Default::default()).await.ok();
            }
        }
    });
}
