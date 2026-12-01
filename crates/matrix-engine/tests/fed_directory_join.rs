//! «Entra» from a result of a directory server (like matrixrooms.info / MRS) that is NOT in the room.
//! Driven by scripts/fed-directory-e2e/run.sh (FED_JOIN_CONFIG): home server A (the user, bob), server B hosting the
//! rooms (alice), directory C (fake: lists B's rooms over federation, answers make_join with 403). Never a real server.
//! Spec: the join of a directory hit uses the server of the room (ID or alias, after the colon), never only the
//! directory's; when a candidate fails the next one is tried. C logs every request: that is the proof of who was asked.
#![recursion_limit = "512"]
#![cfg(feature = "sdk")]
use matrix_domain::AccountId;
use matrix_engine::{
    operations::{DirectoryRoom, join_room, public_rooms},
    sdk::{Client, RoomState, sliding_sync::VersionBuilder},
};
use std::time::Duration;

struct Env {
    client: Client,
    config: serde_json::Value,
}

impl Env {
    fn s(&self, k: &str) -> String {
        self.config[k].as_str().unwrap().to_owned()
    }
    /// The hit of room `name` in C's directory, as the user's home server relays it (origin = C).
    async fn hit(&self, name: &str) -> DirectoryRoom {
        let page = public_rooms(&self.client, "", Some(&self.s("directory")), None, 20, None).await.expect("directory C answers through A");
        let hit = page.hits.into_iter().find(|h| h.name == name).unwrap_or_else(|| panic!("{name} not in C's directory"));
        assert_eq!(hit.origin, self.s("directory"), "origin of a directory hit is the directory");
        assert_eq!(hit.room_id, self.config["rooms"][name].as_str().unwrap());
        hit
    }
    /// Requests of C about this room's join (make_join / send_join / knock): what C was asked to do.
    fn joins_asked_to_c(&self, room_id: &str) -> usize {
        let key = &room_id[1..12]; // random URL-safe characters of the ID: the path carries it percent-encoded
        std::fs::read_to_string(self.s("c_log"))
            .unwrap()
            .lines()
            .filter(|l| l.contains(key) && (l.contains("/make_join/") || l.contains("/send_join/")))
            .count()
    }
    async fn joined(&self, target: &str, via: &[String], room_id: &str) {
        let res = tokio::time::timeout(Duration::from_secs(60), join_room(&self.client, AccountId::new(1), target, via)).await;
        let scope = res.expect("join did not answer in 60 s").unwrap_or_else(|e| panic!("join of {target} via {via:?} failed: {e:?}"));
        assert_eq!(scope.room_id.as_str(), room_id);
        assert_eq!(self.client.get_room(<&matrix_engine::sdk::ruma::RoomId>::try_from(room_id).unwrap()).unwrap().state(), RoomState::Joined);
    }
}

/// What «Entra» sends for a directory hit: (target, via). KEEP IN SYNC with Session::join_public
/// (crates/matrix-desktop/src/bin/gnobbi/session.rs); the fix replaces this body with the production function
/// (DirectoryRoom::join_via, t_258ab09f) so the tests run the real choice of servers.
fn join_args(hit: &DirectoryRoom) -> (String, Vec<String>) {
    (hit.room_id.clone(), vec![hit.origin.clone()])
}

fn with_env(test: impl AsyncFnOnce(Env)) {
    let path = std::env::var("FED_JOIN_CONFIG").expect("FED_JOIN_CONFIG required (scripts/fed-directory-e2e/run.sh test)");
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let client = Client::builder()
            .homeserver_url(config["url"].as_str().unwrap())
            .sliding_sync_version_builder(VersionBuilder::DiscoverNative)
            .build()
            .await
            .unwrap();
        client.matrix_auth().login_username(config["bob_mxid"].as_str().unwrap(), config["bob_password"].as_str().unwrap()).send().await.unwrap();
        test(Env { client, config }).await
    });
}

#[test]
#[ignore = "requires scripts/fed-directory-e2e/run.sh"]
fn join_from_directory_goes_through_the_room_server() {
    with_env(async |env| {
        let hit = env.hit("fedjoin-first").await;
        let (target, via) = join_args(&hit);
        env.joined(&target, &via, &hit.room_id).await;
    });
}

#[test]
#[ignore = "requires scripts/fed-directory-e2e/run.sh"]
fn first_candidate_fails_and_the_second_joins() {
    with_env(async |env| {
        let hit = env.hit("fedjoin-fallback").await;
        // C first (it answers make_join with 403), B second: the join must go on to B.
        let via = vec![env.s("directory"), env.s("room_server")];
        env.joined(&hit.room_id, &via, &hit.room_id).await;
        assert!(env.joins_asked_to_c(&hit.room_id) >= 1, "C was never tried first: the fallback was not exercised");
    });
}

#[test]
#[ignore = "requires scripts/fed-directory-e2e/run.sh"]
fn no_join_request_goes_to_a_directory_that_is_not_the_room_server() {
    with_env(async |env| {
        let hit = env.hit("fedjoin-nodir").await;
        let (target, via) = join_args(&hit);
        let joined = tokio::time::timeout(Duration::from_secs(60), join_room(&env.client, AccountId::new(1), &target, &via)).await;
        // Asserted on the log first: it names the culprit even when the join itself also failed.
        assert_eq!(env.joins_asked_to_c(&hit.room_id), 0, "a join request was sent to the directory server");
        joined.expect("join did not answer in 60 s").expect("join failed");
    });
}

#[test]
#[ignore = "requires scripts/fed-directory-e2e/run.sh"]
fn room_id_without_server_joins_through_the_alias_server() {
    // Room version 12: the ID has no `:server`; the only hint is the alias of the hit (`#name:b.test`).
    with_env(async |env| {
        let hit = env.hit("fedjoin-v12").await;
        assert!(!hit.room_id.contains(':'), "v12 room ID has no server part: {}", hit.room_id);
        assert_eq!(hit.alias.as_deref(), Some("#fedjoin-v12:b.test"));
        let (target, via) = join_args(&hit);
        env.joined(&target, &via, &hit.room_id).await;
    });
}
