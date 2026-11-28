//! A space never shows fewer children than it has, not even in the first publish for a room just created by this client
//! and not yet synced, and a really emptied space still reports 0. Driver: `PROBE_TEST=space_children_first the room_mgmt_probe script` (CT).
#![cfg(feature = "sdk")]
#![recursion_limit = "512"]
use matrix_domain::AccountId;
use matrix_engine::{
    RoomListDiff, RoomListEvent, bounded,
    room_sync::RoomSync,
    sdk::{Client, reqwest::Certificate, ruma::api::client::room::create_room::v3::{Request as CreateRoom, RoomPreset}, ruma::assign, sliding_sync::VersionBuilder},
    sliding,
};
use std::{num::NonZeroUsize, time::Duration};

async fn login() -> Client {
    let path = std::env::var("FIXTURE_AUTH_CONFIG").unwrap();
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let client = Client::builder()
        .homeserver_url(config["url"].as_str().unwrap())
        .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()])
        .respect_login_well_known(false)
        .request_config(matrix_engine::sdk::config::RequestConfig::new().timeout(Duration::from_secs(120)))
        .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
        .build()
        .await
        .unwrap();
    client.matrix_auth().login_username(config["alice_mxid"].as_str().unwrap(), config["alice_password"].as_str().unwrap()).send().await.unwrap();
    client
}

#[test]
#[ignore = "needs a disposable homeserver (room_mgmt_probe script)"]
fn a_space_keeps_its_children_in_the_first_publish_and_still_empties() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let client = login().await;
        let mut kids = Vec::new();
        for i in 0..3 {
            kids.push(client.create_room(assign!(CreateRoom::new(), { preset: Some(RoomPreset::PrivateChat), name: Some(format!("kid-{i}")) })).await.unwrap());
        }
        let creation = matrix_engine::sdk::ruma::serde::Raw::from_json(serde_json::value::to_raw_value(&serde_json::json!({"type": "m.space"})).unwrap());
        let space = client.create_room(assign!(CreateRoom::new(), { preset: Some(RoomPreset::PrivateChat), name: Some("space".to_owned()), creation_content: Some(creation) })).await.unwrap();
        let server = client.user_id().unwrap().server_name().to_string();
        for kid in &kids {
            space.send_state_event_raw("m.space.child", kid.room_id().as_str(), serde_json::json!({"via": [server]})).await.unwrap();
        }
        let space_id = space.room_id().to_string();

        let mut sync = RoomSync::from_client(AccountId::new(1), client.clone());
        let (mut tx, mut rx) = bounded(NonZeroUsize::new(64).unwrap());
        let run = sliding::run(&mut sync, &mut tx, || {});
        let observe = async {
            let mut counts = Vec::new();
            let mut emptied = false;
            while let Some(event) = rx.recv().await {
                let RoomListEvent::Diff(RoomListDiff::Upsert(s)) = event else { continue };
                if s.scope.room_id.as_str() != space_id {
                    continue;
                }
                counts.push(s.info.children.len());
                if counts.last() == Some(&3) && !emptied {
                    // The first publish is settled; now the space is really emptied.
                    emptied = true;
                    assert!(counts.iter().all(|n| *n == 3), "the space showed fewer children while the graph was not ready: {counts:?}");
                    for kid in &kids {
                        space.send_state_event_raw("m.space.child", kid.room_id().as_str(), serde_json::json!({})).await.unwrap();
                    }
                }
                if emptied && counts.last() == Some(&0) {
                    return counts;
                }
            }
            counts
        };
        let counts = tokio::time::timeout(Duration::from_secs(90), async { tokio::select! { _ = run => unreachable!("the sync ended"), c = observe => c } }).await.expect("timeout");
        assert_eq!(counts.last(), Some(&0), "an emptied space must report 0 children: {counts:?}");
        a_joined_room_whose_create_the_sdk_cannot_read_is_listed().await;
    });
}

/// Run from the test above (the probe script runs one `--exact` test name): a joined room whose create ruma cannot read.
async fn a_joined_room_whose_create_the_sdk_cannot_read_is_listed() {
    {
        let client = login().await;
        let creation = matrix_engine::sdk::ruma::serde::Raw::from_json(serde_json::value::to_raw_value(&serde_json::json!({"m.federate": "no"})).unwrap());
        let room = client.create_room(assign!(CreateRoom::new(), { preset: Some(RoomPreset::PrivateChat), name: Some("odd".to_owned()), creation_content: Some(creation) })).await.unwrap();
        let room_id = room.room_id().to_string();
        let mut sync = RoomSync::from_client(AccountId::new(1), client.clone());
        let (mut tx, mut rx) = bounded(NonZeroUsize::new(64).unwrap());
        let run = sliding::run(&mut sync, &mut tx, || {});
        let seen = async {
            while let Some(event) = rx.recv().await {
                if matches!(event, RoomListEvent::Diff(RoomListDiff::Upsert(s)) if s.scope.room_id.as_str() == room_id) {
                    return true;
                }
            }
            false
        };
        let listed = tokio::time::timeout(Duration::from_secs(20), async { tokio::select! { _ = run => unreachable!("the sync ended"), v = seen => v } }).await;
        assert_eq!(listed, Ok(true), "a joined room with an unreadable create must still be listed");
    }
}
