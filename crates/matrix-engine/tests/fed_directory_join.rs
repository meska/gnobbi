//! «Entra» from a result of a directory server (like matrixrooms.info / MRS) that is NOT in the room.
//! Driven by scripts/fed-directory-e2e/run.sh (FED_JOIN_CONFIG): home server A (the user, bob), server B hosting the
//! rooms (alice), directory C (fake: lists B's rooms over federation, answers make_join with 403). Never a real server.
//! Spec: the join of a directory hit uses the server of the room (ID or alias, after the colon), never only the
//! directory's; when a candidate fails the next one is tried. C logs every request: that is the proof of who was asked.
#![recursion_limit = "512"]
#![cfg(feature = "sdk")]
use matrix_domain::AccountId;
use matrix_engine::{
    join::{JoinPhase, join_tracked},
    operations::{DirectoryRoom, OperationError, public_rooms},
    sdk::{Client, RoomState, sliding_sync::VersionBuilder},
};
use std::time::Duration;

#[path = "support/fake_homeserver.rs"]
mod fake_homeserver;

#[tokio::test]
async fn federation_failure_is_reported_without_replaying_the_join() {
    let fake = fake_homeserver::Fake::start().await;
    let client = Client::builder().homeserver_url(&fake.url)
        .sliding_sync_version_builder(VersionBuilder::None).build().await.unwrap();
    client.matrix_auth().login_username("a", "x").send().await.unwrap();
    let via = ["first.test".into(), "second.test".into()];
    let phase = tokio::time::timeout(
        Duration::from_secs(5),
        join_tracked(&client, AccountId::new(1), "!room:first.test", &via, true,
            |phase| panic!("a definitive error must not emit {phase:?}")),
    ).await.expect("explicit federation failure did not finish promptly");
    assert_eq!(phase, JoinPhase::Refused(OperationError::Transport));
    let sent = fake.log().into_iter().map(|(_, line)| line)
        .filter(|line| line.starts_with("POST join ")).collect::<Vec<_>>();
    assert_eq!(sent, ["POST join -> 502 via=first.test", "POST join -> 502 via=second.test"]);
}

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
    async fn joined(&self, hit: &DirectoryRoom, known: &[String]) {
        let via = hit.join_via(known);
        let target = &hit.room_id;
        let phase = tokio::time::timeout(Duration::from_secs(60), join_tracked(&self.client, AccountId::new(1), target, &via, true, |_| {}))
            .await.expect("join did not answer in 60 s");
        let JoinPhase::Joined(scope) = phase else { panic!("join of {target} via {via:?} failed: {phase:?}") };
        assert_eq!(scope.room_id.as_str(), target);
        assert_eq!(self.client.get_room(<&matrix_engine::sdk::ruma::RoomId>::try_from(target.as_str()).unwrap()).unwrap().state(), RoomState::Joined);
    }
}

fn with_env(test: impl AsyncFnOnce(Env)) {
    let path = std::env::var("FED_JOIN_CONFIG").expect("FED_JOIN_CONFIG required (scripts/fed-directory-e2e/run.sh test)");
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut builder = Client::builder()
            .homeserver_url(config["url"].as_str().unwrap())
            .sliding_sync_version_builder(VersionBuilder::None);
        if let Some(ca) = config["ca"].as_str() {
            let cert = matrix_engine::sdk::reqwest::Certificate::from_pem(&std::fs::read(ca).unwrap()).unwrap();
            builder = builder.add_root_certificates(vec![cert]);
        }
        let client = builder.build().await.unwrap();
        client.matrix_auth().login_username(config["bob_mxid"].as_str().unwrap(), config["bob_password"].as_str().unwrap()).send().await.unwrap();
        test(Env { client, config }).await
    });
}

#[test]
#[ignore = "requires scripts/fed-directory-e2e/run.sh"]
fn join_from_directory_goes_through_the_room_server() {
    with_env(async |env| {
        let hit = env.hit("fedjoin-first").await;
        assert!(hit.alias.is_none());
        env.joined(&hit, &[]).await;
        assert_eq!(env.joins_asked_to_c(&hit.room_id), 0);
    });
}

#[test]
#[ignore = "requires scripts/fed-directory-e2e/run.sh"]
fn first_candidate_fails_and_the_second_joins() {
    with_env(async |env| {
        let hit = env.hit("fedjoin-fallback").await;
        // Its opaque ID has no server. C is eligible as the alias server and answers make_join
        // with 403; B (a known via) has the room. Keep the ID as the target, not the alias.
        assert_eq!(hit.alias.as_deref(), Some(format!("#fedjoin-fallback:{}", env.s("directory")).as_str()));
        env.joined(&hit, &[env.s("room_server")]).await;
        assert!(env.joins_asked_to_c(&hit.room_id) >= 1, "C was never tried first: the fallback was not exercised");
    });
}

#[test]
#[ignore = "requires scripts/fed-directory-e2e/run.sh"]
fn no_join_request_goes_to_a_directory_that_is_not_the_room_server() {
    with_env(async |env| {
        let hit = env.hit("fedjoin-nodir").await;
        env.joined(&hit, &[env.s("directory")]).await;
        assert_eq!(env.joins_asked_to_c(&hit.room_id), 0, "a join request was sent to the directory server");
    });
}

#[test]
#[ignore = "requires scripts/fed-directory-e2e/run.sh"]
fn room_id_without_server_joins_through_the_alias_server() {
    with_env(async |env| {
        let hit = env.hit("fedjoin-v12").await;
        assert!(!hit.room_id.contains(':'), "v12 room ID has no server part: {}", hit.room_id);
        assert_eq!(hit.alias.as_deref(), Some(format!("#fedjoin-v12:{}", env.s("room_server")).as_str()));
        env.joined(&hit, &[]).await;
        assert_eq!(env.joins_asked_to_c(&hit.room_id), 0);
    });
}
