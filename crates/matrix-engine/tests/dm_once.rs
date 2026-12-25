//! Rapid DM requests to the same person (queued StartDm, run one after the other as the engine does) must end in one room.
//! Disposable homeserver, driven by the room_mgmt_probe script with PROBE_TEST=dm_once.
#![cfg(feature = "sdk")]
use matrix_domain::AccountId;
use matrix_engine::{
    operations::start_dm,
    sdk::{Client, reqwest::Certificate, sliding_sync::VersionBuilder},
    sdk_ui::sync_service::SyncService,
};
use std::time::{Duration, Instant};

async fn until(what: &str, mut cond: impl FnMut() -> bool) {
    let start = Instant::now();
    while !cond() {
        assert!(start.elapsed() < Duration::from_secs(40), "timeout: {what}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[test]
#[ignore = "requires the room_mgmt_probe script"]
fn rapid_requests_for_one_person_make_one_dm() {
    let path = std::env::var("FIXTURE_AUTH_CONFIG").expect("FIXTURE_AUTH_CONFIG required");
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let login = |who: &'static str| {
            let (url, ca) = (config["url"].as_str().unwrap().to_owned(), ca.clone());
            let (user, pass) = (
                config[format!("{who}_mxid")].as_str().unwrap().to_owned(),
                config[format!("{who}_password")]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
            async move {
                let client = Client::builder()
                    .homeserver_url(url)
                    .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()])
                    .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
                    .build()
                    .await
                    .unwrap();
                client
                    .matrix_auth()
                    .login_username(&user, &pass)
                    .send()
                    .await
                    .unwrap();
                let service = SyncService::builder(client.clone()).build().await.unwrap();
                service.start().await;
                (client, service)
            }
        };
        let (a, _sa) = login("alice").await;
        let (b, _sb) = login("bob").await;
        let account = AccountId::new(1);
        let bob = b.user_id().unwrap().to_string();

        // Five requests back to back, before sync has brought m.direct back for the first room.
        let mut rooms = std::collections::HashSet::new();
        for _ in 0..5 {
            rooms.insert(start_dm(&a, account, &bob).await.unwrap().room_id);
        }
        assert_eq!(rooms.len(), 1, "one room for one person, got {rooms:?}");

        until("A sees exactly one DM with B", || {
            a.get_dm_rooms(b.user_id().unwrap()).count() == 1
        })
        .await;
        // An existing chat is opened again, not duplicated.
        let again = start_dm(&a, account, &bob).await.unwrap();
        assert!(rooms.contains(&again.room_id));
        assert_eq!(a.get_dm_rooms(b.user_id().unwrap()).count(), 1);
    });
}
