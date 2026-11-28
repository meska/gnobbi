//! «Chiedi di entrare» against a disposable homeserver (the room_mgmt_probe script with PROBE_TEST=knock_live).
//! Two synthetic accounts: A owns two public `knock` rooms, B asks. The first request is withdrawn, then asked
//! again and accepted (B joins by itself); the second is refused (kick) and B hears about it.
#![recursion_limit = "512"]
#![cfg(feature = "sdk")]
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{
    RoomListDiff, RoomListEvent, bounded,
    knock::{knock, takes_knock, watch},
    operations::{OperationError, OperationResult, leave_room, public_rooms},
    room_sync::RoomSync,
    sdk::{
        Client,
        reqwest::Certificate,
        ruma::{
            api::client::room::{
                Visibility,
                create_room::v3::{CreationContent, Request as CreateRoomRequest},
            },
            assign,
            events::{InitialStateEvent, room::join_rules::{JoinRule, RoomJoinRulesEventContent}},
            serde::Raw,
        },
        sliding_sync::VersionBuilder,
    },
    sliding,
};
use std::{num::NonZeroUsize, time::Duration};

#[test]
#[ignore = "requires the room_mgmt_probe script"]
fn b_asks_withdraws_asks_again_is_accepted_and_is_refused() {
    let path = std::env::var("FIXTURE_AUTH_CONFIG").expect("FIXTURE_AUTH_CONFIG required");
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let login = |who: &'static str| {
            let (url, ca) = (config["url"].as_str().unwrap().to_owned(), ca.clone());
            let user = config[format!("{who}_mxid")].as_str().unwrap().to_owned();
            let pass = config[format!("{who}_password")].as_str().unwrap().to_owned();
            async move {
                let client = Client::builder()
                    .homeserver_url(url)
                    .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()])
                    .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
                    .build()
                    .await
                    .unwrap();
                client.matrix_auth().login_username(&user, &pass).send().await.unwrap();
                client
            }
        };
        let (a, b) = (login("alice").await, login("bob").await);
        let (account, me) = (AccountId::new(2), b.user_id().unwrap().to_owned());
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let publish = |name: String, rule: JoinRule| {
            let a = a.clone();
            async move {
                let mut content = CreationContent::new();
                content.federate = false;
                let rules = InitialStateEvent::with_empty_state_key(RoomJoinRulesEventContent::new(rule));
                a.create_room(assign!(CreateRoomRequest::new(), {
                    name: Some(name),
                    visibility: Visibility::Public,
                    creation_content: Some(Raw::new(&content).unwrap()),
                    initial_state: vec![rules.to_raw_any()],
                }))
                .await
                .unwrap()
            }
        };
        let (first_name, second_name, open_name) = (format!("Gnobbi knock one {nanos}"), format!("Gnobbi knock two {nanos}"), format!("Gnobbi open {nanos}"));
        let (first, second, open) = (publish(first_name.clone(), JoinRule::Knock).await, publish(second_name.clone(), JoinRule::Knock).await, publish(open_name.clone(), JoinRule::Public).await);
        let scope = |id: &str| RoomScope { account_id: account, room_id: RoomId::new(id) };
        let (s1, s2) = (scope(first.room_id().as_str()), scope(second.room_id().as_str()));

        let (mut tx, mut rx) = bounded(NonZeroUsize::new(256).unwrap());
        let mut sync = RoomSync::from_client(account, b.clone());
        let run = sliding::run(&mut sync, &mut tx, || {});
        tokio::pin!(run);
        let steps = async {
            // The directory tells a knock room from an open one.
            let find = |name: String| {
                let b = b.clone();
                async move {
                    for _ in 0..20 {
                        if let Some(hit) = public_rooms(&b, &name, None, None, 20, None).await.unwrap().hits.into_iter().find(|d| d.name == name) {
                            return hit;
                        }
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                    panic!("{name} not in the directory");
                }
            };
            let (hit, open_hit) = (find(first_name.clone()).await, find(open_name.clone()).await);
            assert!(hit.knock() && !open_hit.knock(), "join_rule of the directory: {} / {}", hit.join_rule, open_hit.join_rule);
            // A link or alias goes through the room summary.
            assert_eq!(takes_knock(&b, &s1.room_id.as_str().to_owned(), &[]).await, Ok(true));
            assert_eq!(takes_knock(&b, open.room_id().as_str(), &[]).await, Ok(false));
            assert_eq!(knock(&b, account, "not an alias", &[], None).await, Err(OperationError::InvalidInput));

            // 1. Ask: the room is in the list as a request. Then withdraw: it leaves the list.
            assert_eq!(knock(&b, account, hit.target(), &[hit.origin.clone()], Some("  let me in  ")).await.unwrap(), s1);
            wait_for(&mut rx, |s| s.scope == s1 && s.info.knocked && s.info.pending() && !s.info.invited).await;
            leave_room(&b, account, &s1).await.expect("withdraw");
            loop {
                match rx.recv().await {
                    Some(RoomListEvent::Diff(RoomListDiff::Remove(r))) if r == s1 => break,
                    Some(_) => {}
                    None => panic!("engine stopped"),
                }
            }

            // 2. Ask again; A accepts (an invite): B joins by itself, the row becomes a normal room.
            knock(&b, account, hit.target(), &[hit.origin.clone()], None).await.unwrap();
            let accepted = tokio::spawn(watch(b.get_room(first.room_id()).unwrap(), me.clone(), account));
            wait_for(&mut rx, |s| s.scope == s1 && s.info.knocked).await;
            // A sees the request before answering.
            first.invite_user_by_id(&me).await.unwrap();
            wait_for(&mut rx, |s| s.scope == s1 && !s.info.pending()).await;
            assert!(accepted.await.unwrap().is_none(), "an accepted request has nothing to report");

            // 3. Ask the other room; A refuses (kick): B is told.
            let hit2 = find(second_name.clone()).await;
            knock(&b, account, hit2.target(), &[hit2.origin.clone()], Some("please")).await.unwrap();
            let declined = tokio::spawn(watch(b.get_room(second.room_id()).unwrap(), me.clone(), account));
            wait_for(&mut rx, |s| s.scope == s2 && s.info.knocked).await;
            second.kick_user(&me, Some("no")).await.unwrap();
            let note = tokio::time::timeout(Duration::from_secs(60), declined).await.expect("no answer in 60 s").unwrap();
            let some = note.is_some();
            assert!(matches!(note, Some(OperationResult::KnockDeclined { scope }) if scope == s2), "wrong note: some={some}");
            println!("[knock] withdrawn {} accepted {} refused {}", s1.room_id.as_str(), s1.room_id.as_str(), s2.room_id.as_str());
        };
        tokio::select! {
            _ = &mut run => panic!("engine stopped before the steps ended"),
            r = tokio::time::timeout(Duration::from_secs(180), steps) => r.expect("knock flow not reflected in 180 s"),
        }
    });
}

async fn wait_for(rx: &mut matrix_engine::Receiver<RoomListEvent>, want: impl Fn(&matrix_engine::RoomSummary) -> bool) {
    loop {
        match rx.recv().await {
            Some(RoomListEvent::Diff(RoomListDiff::Upsert(s))) if want(&s) => return,
            Some(_) => {}
            None => panic!("engine stopped"),
        }
    }
}
