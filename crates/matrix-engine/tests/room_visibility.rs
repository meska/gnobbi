//! Public rule and public-directory listing of a space and of a room, and a member without the right, against a disposable
//! homeserver (driven by the room_mgmt_probe script with PROBE_TEST=room_visibility). The listing is checked in `/publicRooms`
//! as another account sees it, not only through the engine's own read.
#![cfg(feature = "sdk")]
use matrix_domain::{AccountId, RoomScope};
use matrix_engine::{
    access::{access, visibility},
    operations::{OperationError, create_room, create_space, public_rooms},
    sdk::{
        Client,
        config::SyncSettings,
        reqwest::Certificate,
        ruma::{OwnedRoomId, api::client::room::Visibility},
    },
};
use std::time::Duration;

const A: AccountId = AccountId::new(1);
const B: AccountId = AccountId::new(2);

async fn login(config: &serde_json::Value, who: &str) -> Client {
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let client = Client::builder()
        .homeserver_url(config["url"].as_str().unwrap())
        .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()])
        .build()
        .await
        .unwrap();
    let user = config[format!("{who}_mxid")].as_str().unwrap();
    let password = config[format!("{who}_password")].as_str().unwrap();
    client.matrix_auth().login_username(user, password).send().await.unwrap();
    client
}

async fn sync(client: &Client) {
    client.sync_once(SyncSettings::default().timeout(Duration::from_millis(500))).await.unwrap();
}

/// Is `scope` (named `name`) in the directory as `viewer` sees it? Retries: listing is not instantaneous on every server.
async fn in_directory(viewer: &Client, name: &str, scope: &RoomScope, expected: bool) -> bool {
    for _ in 0..10 {
        let found = public_rooms(viewer, name, None, None, 20, None).await.unwrap().hits.iter().any(|d| d.room_id == scope.room_id.as_str());
        if found == expected {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    false
}

/// Make `scope` public and list it, then unlist it, as the engine does; `b` is the outside observer.
async fn rule_and_listing(a: &Client, b: &Client, scope: &RoomScope, name: &str, kind: &str) {
    sync(a).await;
    // Private: the rule is invite, listing is refused until the rule is public, nothing in /publicRooms.
    let info = access(a, A, scope, None).await.unwrap();
    assert_eq!((info.current.as_str(), info.can_change), ("invite", true), "{kind}: starts private");
    let v = visibility(a, A, scope, None).await.unwrap();
    assert_eq!((v.listed, v.can_change), (false, false), "{kind}: not listed, no control while not public");
    assert_eq!(visibility(a, A, scope, Some(true)).await, Err(OperationError::InvalidInput), "{kind}: listing a non-public {kind}");
    assert!(in_directory(b, name, scope, false).await, "{kind}: private one is in the directory");

    // 1/3: the rule becomes public (the engine reports what it wrote; the server must agree after a sync).
    assert_eq!(access(a, A, scope, Some("public")).await.unwrap().current, "public", "{kind}: rule");
    sync(a).await;
    assert_eq!(access(a, A, scope, None).await.unwrap().current, "public", "{kind}: rule as synced");
    let v = visibility(a, A, scope, None).await.unwrap();
    assert_eq!((v.listed, v.can_change), (false, true), "{kind}: public but not yet listed, control enabled");

    // 2/3: published, listed in /publicRooms for another account; then withdrawn.
    assert_eq!(visibility(a, A, scope, Some(true)).await.unwrap().listed, true, "{kind}: publish");
    assert!(in_directory(b, name, scope, true).await, "{kind}: not in /publicRooms after publishing");
    assert_eq!(visibility(a, A, scope, None).await.unwrap().listed, true, "{kind}: read back from the server");
    assert_eq!(visibility(a, A, scope, Some(false)).await.unwrap().listed, false, "{kind}: withdraw");
    assert!(in_directory(b, name, scope, false).await, "{kind}: still in /publicRooms after withdrawing");
}

#[test]
#[ignore = "requires the room_mgmt_probe script"]
fn a_space_and_a_room_go_public_and_listed_and_a_member_without_the_right_is_refused() {
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").expect("FIXTURE_AUTH_CONFIG")).unwrap()).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let (a, b) = (login(&config, "alice").await, login(&config, "bob").await);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let (space_name, room_name) = (format!("Gnobbi vis space {nanos}"), format!("Gnobbi vis room {nanos}"));
        let space = create_space(&a, A, &space_name, None, false, None).await.unwrap().scope;
        let room = create_room(&a, A, &room_name, None, false).await.unwrap();
        println!("[probe] private space and room created");

        rule_and_listing(&a, &b, &space, &space_name, "space").await;
        println!("[probe] space: public rule, published, in /publicRooms, withdrawn");
        rule_and_listing(&a, &b, &room, &room_name, "room").await;
        println!("[probe] room: public rule, published, in /publicRooms, withdrawn");

        // 4: bob joins the (now public) room with power level 0.
        let id = OwnedRoomId::try_from(room.room_id.as_str()).unwrap();
        b.join_room_by_id(&id).await.unwrap();
        sync(&b).await;
        let mine = RoomScope { account_id: B, room_id: room.room_id.clone() };
        let info = access(&b, B, &mine, None).await.unwrap();
        assert_eq!((info.current.as_str(), info.can_change), ("public", false), "bob: access control disabled");
        assert_eq!(access(&b, B, &mine, Some("invite")).await, Err(OperationError::Forbidden), "bob: engine refuses the rule");
        let v = visibility(&b, B, &mine, None).await.unwrap();
        assert!(!v.can_change, "bob: listing control disabled");
        assert_eq!(visibility(&b, B, &mine, Some(true)).await, Err(OperationError::Forbidden), "bob: engine refuses listing");
        // Past the engine's own check: the server must refuse as well, with 403.
        let room_b = b.get_room(&id).unwrap();
        let settings = room_b.privacy_settings();
        let status = |e: &matrix_engine::sdk::Error| e.as_client_api_error().map(|e| e.status_code.as_u16());
        let listing = settings.update_room_visibility(Visibility::Public).await.expect_err("server accepted bob's listing");
        println!("[probe] server on bob's listing: {:?}", status(&listing));
        assert_eq!(status(&listing), Some(403), "bob: listing refused by the server");
        let rule = settings.update_join_rule(matrix_engine::sdk::ruma::events::room::join_rules::JoinRule::Invite).await.expect_err("server accepted bob's rule");
        println!("[probe] server on bob's rule: {:?}", status(&rule));
        assert_eq!(status(&rule), Some(403), "bob: rule refused by the server");
        // And nothing changed.
        sync(&a).await;
        assert_eq!(access(&a, A, &room, None).await.unwrap().current, "public", "refused change left the rule alone");
        println!("[probe] bob: controls disabled, engine and server both refuse (403)");
    });
}
