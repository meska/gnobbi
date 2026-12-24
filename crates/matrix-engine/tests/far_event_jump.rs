//! Jump to a message far back in a room (a search hit, a link, a pin) on a disposable homeserver.
//! Driver: PROBE_TARGET=far_event_jump PROBE_TEST=<test name> PROBE_FEATURES=sdk python3 tools/timeline_probe.py
//! Two synthetic accounts only; no secrets here (fixture config via env).
#![cfg(feature = "sdk")]
#![recursion_limit = "256"]
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{
    ViewRequests,
    receipts::ReadVisibility,
    room_sync::RoomSync,
    sdk::{
        Client,
        reqwest::Certificate,
        ruma::{
            OwnedEventId,
            api::client::room::create_room::v3::{
                CreationContent, Request as CreateRoomRequest, RoomPreset,
            },
            assign,
            events::{
                room::message::RoomMessageEventContent,
            },
            serde::Raw,
        },
        sliding_sync::VersionBuilder,
    },
    sdk_ui::sync_service::SyncService,
};
use std::time::{Duration, Instant};

/// Messages after the target: more than any sync window or page.
/// `FAR=1500` is the deep case (a pin from weeks ago): same limit.
fn far() -> usize {
    std::env::var("FAR").ok().and_then(|n| n.parse().ok()).unwrap_or(160)
}
const JUMP_LIMIT: Duration = Duration::from_secs(20);

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} required"))
}

#[test]
#[ignore = "requires the timeline_probe script"]
fn a_message_far_back_is_reached_by_the_pages_the_app_asks_for() {
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(env("FIXTURE_AUTH_CONFIG")).unwrap()).unwrap();
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let url = config["url"].as_str().unwrap().to_owned();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let build = || {
            let (url, ca) = (url.clone(), ca.clone());
            async move {
                Client::builder()
                    .homeserver_url(url)
                    .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()])
                    .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
                    .build()
                    .await
                    .unwrap()
            }
        };
        let (a, b) = (build().await, build().await);
        for (c, who) in [(&a, "alice"), (&b, "bob")] {
            c.matrix_auth()
                .login_username(config[format!("{who}_mxid")].as_str().unwrap(), config[format!("{who}_password")].as_str().unwrap())
                .send()
                .await
                .unwrap();
        }
        let mut creation = CreationContent::new();
        creation.federate = false;
        let room_id = a
            .create_room(assign!(CreateRoomRequest::new(), {
                preset: Some(RoomPreset::PrivateChat),
                invite: vec![b.user_id().unwrap().to_owned()],
                creation_content: Some(Raw::new(&creation).unwrap()),
            }))
            .await
            .unwrap()
            .room_id()
            .to_owned();
        b.join_room_by_id(&room_id).await.unwrap();
        let (sa, sb) = (SyncService::builder(a.clone()).build().await.unwrap(), SyncService::builder(b.clone()).build().await.unwrap());
        sa.start().await;
        let started = Instant::now();
        let ra = loop {
            if let Some(r) = a.get_room(&room_id) {
                break r;
            }
            assert!(started.elapsed() < Duration::from_secs(40), "alice room");
            tokio::time::sleep(Duration::from_millis(300)).await;
        };
        // The target, then FAR more messages after it than one page (and than the sync's own window).
        let target = ra.send(RoomMessageEventContent::text_plain("targetvecchio")).await.unwrap().response.event_id;
        for i in 0..far() {
            ra.send(RoomMessageEventContent::text_plain(format!("riempitivo {i}"))).await.unwrap();
        }
        // Two readers that start syncing only now, as an app started after the messages came: the room
        // arrives with its newest part and a gap. Bob's device 1 is the active account, device 2 the one
        // the account switch brings up with nothing saved.
        let b2 = build().await;
        b2.matrix_auth().login_username(config["bob_mxid"].as_str().unwrap(), config["bob_password"].as_str().unwrap()).send().await.unwrap();
        let sb2 = SyncService::builder(b2.clone()).build().await.unwrap();
        sb.start().await;
        sb2.start().await;
        for (client, account) in [(&b, 2), (&b2, 3)] {
            let (jumped, rows) = jump_to(client, AccountId::new(account), &room_id, &target).await;
            println!("[probe] account {account}: target in one request, {rows} rows, {jumped:?}");
        }
        let _ = (sa.stop().await, sb.stop().await, sb2.stop().await);
        let _ = a.matrix_auth().logout().await;
        let _ = b.matrix_auth().logout().await;
        let _ = b2.matrix_auth().logout().await;
    });
}

/// The jump as the app asks for it: the room opens at its end, then ONE request goes back to the target.
async fn jump_to(client: &Client, account: AccountId, room_id: &matrix_sdk::ruma::OwnedRoomId, target: &OwnedEventId) -> (Duration, usize) {
    let started = Instant::now();
    while client.get_room(room_id).is_none() {
        assert!(started.elapsed() < Duration::from_secs(40), "room of account {account:?}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let sync = RoomSync::from_client(account, client.clone());
    let scope = RoomScope { account_id: account, room_id: RoomId::new(room_id.as_str()) };
    let mut views = ViewRequests::default();
    let hidden = ReadVisibility { window_focused: false, room_foreground: false, bottom_gap_px: 0.0, public_receipts: true };
    let opened = loop {
        let (page, _) = sync.open_history(views.start(scope.clone()).unwrap(), hidden).await.unwrap();
        if page.events.last().is_some_and(|e| e.body == format!("riempitivo {}", far() - 1)) {
            break page;
        }
        assert!(started.elapsed() < Duration::from_secs(40), "rows of account {account:?}");
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    let before = opened.next.clone().expect("the room has more than the opened page");
    let asked = Instant::now();
    let page = tokio::time::timeout(JUMP_LIMIT, sync.history_until(views.start(scope.clone()).unwrap(), before.clone(), matrix_domain::EventId::new(target.as_str())))
        .await
        .unwrap_or_else(|_| panic!("the jump of account {account:?} took more than {JUMP_LIMIT:?}"))
        .unwrap();
    assert!(page.events.iter().any(|e| e.event_id.as_str() == target.as_str()), "the page holds the target");
    // Older page, then the opened one: the messages are all there, once, in the order they were sent.
    let bodies: Vec<&str> = page.events.iter().chain(opened.events.iter()).filter(|e| !e.status).map(|e| e.body.as_str()).collect();
    let sent: Vec<String> = std::iter::once("targetvecchio".to_owned()).chain((0..far()).map(|i| format!("riempitivo {i}"))).collect();
    assert_eq!(bodies, sent.iter().map(String::as_str).collect::<Vec<_>>(), "no message missing, doubled or out of order");
    let ids: std::collections::BTreeSet<_> = opened.events.iter().chain(page.events.iter()).map(|e| e.event_id.as_str()).collect();
    assert_eq!(ids.len(), opened.events.len() + page.events.len(), "the jump's rows continue the opened page, no overlap");
    let took = asked.elapsed();
    // An event that is not there: the answer ends the jump (start of the history), which the app says in one line.
    let missing = tokio::time::timeout(JUMP_LIMIT, sync.history_until(views.start(scope).unwrap(), before, matrix_domain::EventId::new("$missing:t.invalid")))
        .await
        .expect("a miss is answered")
        .unwrap();
    assert!(missing.next.is_none() && missing.events.iter().all(|e| e.event_id.as_str() != "$missing:t.invalid"), "the miss says there is nothing older");
    (took, page.events.len())
}
