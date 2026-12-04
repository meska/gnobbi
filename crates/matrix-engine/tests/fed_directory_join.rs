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
    let client = Client::builder()
        .homeserver_url(&fake.url)
        .http_client(fixture_http().build().unwrap())
        .sliding_sync_version_builder(VersionBuilder::None)
        .build().await.unwrap();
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

#[tokio::test(start_paused = true)]
async fn homeserver_rate_limit_stops_directory_join_without_another_post() {
    let fake = fake_homeserver::Fake::start().await;
    fake.rate_limit_join();
    let client = Client::builder()
        .homeserver_url(&fake.url)
        .http_client(fixture_http().build().unwrap())
        .sliding_sync_version_builder(VersionBuilder::None)
        .build().await.unwrap();
    client.matrix_auth().login_username("a", "x").send().await.unwrap();
    let via = ["first.test".into(), "second.test".into()];
    let start = tokio::time::Instant::now();
    let mut updates = Vec::new();
    let phase = join_tracked(&client, AccountId::new(1), "!room:first.test", &via, true,
        |phase| updates.push(phase)).await;
    let sent = fake.log().into_iter().map(|(_, line)| line)
        .filter(|line| line.starts_with("POST join ")).collect::<Vec<_>>();
    assert_eq!(sent, ["POST join -> 429 via=first.test"]);
    assert!(updates.is_empty(), "rate limit is not an unconfirmed join: {updates:?}");
    assert_eq!(phase, JoinPhase::Refused(OperationError::Transport));
    assert!(start.elapsed() < Duration::from_secs(30));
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

fn fixture_http() -> matrix_engine::sdk::reqwest::ClientBuilder {
    use matrix_engine::sdk::reqwest::{Client, redirect};
    Client::builder().no_proxy().redirect(redirect::Policy::none())
}

#[tokio::test]
async fn fixture_transport_does_not_follow_redirects() {
    let fake = fake_homeserver::Fake::start().await;
    let response = fixture_http().build().unwrap()
        .post(format!("{}/redirect", fake.url)).send().await.unwrap();
    assert_eq!(response.status().as_u16(), 307);
    assert_eq!(fake.count("GET versions") + fake.count("POST versions"), 0);
}

fn fixture_url(config: &serde_json::Value) -> Option<&'static str> {
    const DOCKER: &str = "http://127.0.0.1:18448";
    const LOOPBACK_NAMESPACE: &str = "https://127.0.0.1:18448";
    let identities = ["bob_mxid", "room_server", "directory"].map(|key| config[key].as_str());
    match config["url"].as_str()? {
        DOCKER if identities == [Some("@bob:a.test"), Some("b.test"), Some("c.test")]
            && config["ca"].is_null() => Some(DOCKER),
        LOOPBACK_NAMESPACE if identities == [Some("@bob:127.0.0.1:18448"), Some("127.0.0.2:8448"), Some("127.0.0.3:8448")]
            && config["ca"].is_string() => Some(LOOPBACK_NAMESPACE),
        _ => None,
    }
}

#[test]
fn foreign_fixture_config_is_rejected_offline() {
    let fixture = serde_json::json!({
        "url": "http://127.0.0.1:18448", "bob_mxid": "@bob:a.test",
        "directory": "c.test", "room_server": "b.test"
    });
    assert_eq!(fixture_url(&fixture), Some("http://127.0.0.1:18448"));
    for (field, foreign) in [
        ("url", "https://foreign.invalid"),
        ("url", "http://127.0.0.1:18449"),
        ("url", "http://127.0.0.1:18448@foreign.invalid"),
        ("bob_mxid", "@bob:foreign.invalid"),
        ("room_server", "foreign.invalid"),
        ("directory", "foreign.invalid"),
    ] {
        let mut config = fixture.clone();
        config[field] = foreign.into();
        assert_eq!(fixture_url(&config), None, "accepted foreign {field}");
    }
}

fn with_env(test: impl AsyncFnOnce(Env)) {
    let path = std::env::var("FED_JOIN_CONFIG").expect("FED_JOIN_CONFIG required (scripts/fed-directory-e2e/run.sh test)");
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let url = fixture_url(&config).expect("unexpected federation test fixture");
    let mut http = fixture_http();
    if let Some(ca) = config["ca"].as_str() {
        let cert = matrix_engine::sdk::reqwest::Certificate::from_pem(&std::fs::read(ca).unwrap()).unwrap();
        http = http.add_root_certificate(cert);
    }
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let bob = config["bob_mxid"].as_str().unwrap();
        let password = config["bob_password"].as_str().expect("missing fixture password");
        let client = Client::builder()
            .homeserver_url(url)
            .respect_login_well_known(false)
            .http_client(http.build().unwrap())
            .sliding_sync_version_builder(VersionBuilder::None)
            .build().await.unwrap();
        client.matrix_auth().login_username(bob, password).send().await.unwrap();
        assert_eq!(client.user_id().map(|id| id.as_str()), Some(bob));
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
