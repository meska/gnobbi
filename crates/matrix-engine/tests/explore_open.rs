//! «Esplora stanze pubbliche» on open, against a disposable homeserver (the room_mgmt_probe script with
//! PROBE_TEST=explore_open). The dialog asks `("", None = home server, Rooms)` with no typed term and no
//! other step (the request `explore::Explore::request` builds, run by the same `Search` the room worker owns
//! with minimum length 0). Order matters: the directory is empty first («Nessun risultato»), then alice
//! publishes a room, then the same open lists it; an unreachable server answers an error (the error row).
#![recursion_limit = "512"]
#![cfg(feature = "sdk")]
use matrix_engine::{
    operations::{DirectoryKind, DirectoryRoom, public_rooms},
    sdk::{
        Client,
        reqwest::Certificate,
        ruma::api::client::room::{Visibility, create_room::v3::Request as CreateRoomRequest},
        sliding_sync::VersionBuilder,
    },
    search::{PAGE, Search, SearchState},
    signin::server_of_id,
};
use std::time::Duration;

type Rooms = Search<(Option<String>, Option<DirectoryKind>), DirectoryRoom>;

async fn settled(rx: &mut tokio::sync::watch::Receiver<SearchState<DirectoryRoom>>) -> SearchState<DirectoryRoom> {
    tokio::time::timeout(Duration::from_secs(30), rx.wait_for(|s| !matches!(s, SearchState::Idle | SearchState::Searching { .. })))
        .await
        .expect("the open search did not settle")
        .unwrap()
        .clone()
}

#[test]
#[ignore = "requires the room_mgmt_probe script"]
fn explore_opens_on_the_home_server_and_lists_the_published_room_with_no_other_step() {
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").expect("FIXTURE_AUTH_CONFIG required")).unwrap()).unwrap();
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let login = |who: &'static str| {
            let (url, ca) = (config["url"].as_str().unwrap().to_owned(), ca.clone());
            let (user, pass) = (config[format!("{who}_mxid")].as_str().unwrap().to_owned(), config[format!("{who}_password")].as_str().unwrap().to_owned());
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
        let (alice, bob) = (login("alice").await, login("bob").await);
        // Bob's account opens the dialog: the home server shown is the one in his MXID, and the request names none.
        let home = server_of_id(bob.user_id().unwrap().as_str()).expect("server of the MXID");
        assert_eq!(home, "matrix-desktop.test");

        let open = |client: &Client| -> Rooms {
            let client = client.clone();
            Search::new((None, None), move |term: String, (server, kind), since| {
                let client = client.clone();
                async move { public_rooms(&client, &term, server.as_deref(), since, PAGE, kind).await }
            })
        };
        // What the room worker does for the dialog's request: an empty term with a kind asks at once (minimum length 0).
        let ask = |search: &mut Rooms, server: Option<String>| search.set_query_from("", (server, Some(DirectoryKind::Rooms)), 0);

        // 1. Empty directory: «Nessun risultato», not a spinner for ever and not an error.
        let mut search = open(&bob);
        let mut rx = search.subscribe();
        ask(&mut search, None);
        assert!(matches!(settled(&mut rx).await, SearchState::NoResults { .. }), "empty directory");
        println!("CHECK empty: NoResults");

        // 2. A published room appears on the next open, with nothing typed and no server picked.
        let name = format!("Gnobbi explore open {}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
        let mut req = CreateRoomRequest::new();
        req.name = Some(name.clone());
        req.visibility = Visibility::Public;
        req.preset = Some(matrix_engine::sdk::ruma::api::client::room::create_room::v3::RoomPreset::PublicChat);
        let room = alice.create_room(req).await.expect("alice publishes a room");
        let mut search = open(&bob);
        let mut rx = search.subscribe();
        ask(&mut search, None);
        let state = settled(&mut rx).await;
        let SearchState::Results { hits, .. } = &state else { panic!("expected the room, got {state:?}") };
        let hit = hits.iter().find(|h| h.room_id == room.room_id().as_str()).unwrap_or_else(|| panic!("{name} missing in {hits:?}"));
        assert_eq!((hit.name.as_str(), hit.origin.as_str(), hit.join_rule.as_str()), (name.as_str(), home.as_str(), "public"));
        println!("CHECK listed: {} hit(s), origin {}", hits.len(), hit.origin);

        // 3. A server that cannot be reached: the error state (the dialog's error row), never an empty list.
        let mut search = open(&bob);
        let mut rx = search.subscribe();
        ask(&mut search, Some("127.0.0.1:1".into()));
        let state = settled(&mut rx).await;
        assert!(matches!(state, SearchState::Error { .. }), "unreachable server: {state:?}");
        println!("CHECK unreachable: {state:?}");
    });
}
