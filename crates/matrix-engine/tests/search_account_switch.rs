//! Message search of an account that was inactive while its encrypted DM kept receiving messages, then
//! became active again (the app's account switch): two synthetic accounts A and B in one process, each
//! with its own profile folder (`account-N` + `account-N-search`) and its own room worker, on a
//! disposable Synapse or Tuwunel. Another client of B writes while B's worker is stopped.
//! Driver: PROBE_TARGET=search_account_switch PROBE_TEST=<test name> PROBE_SERVER=synapse|tuwunel
//! PROBE_FEATURES=sdk python3 tools/timeline_probe.py
#![cfg(all(feature = "sdk", unix))]
#![recursion_limit = "256"]
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{
    Receiver, RoomListEvent, RoomSyncStatus, Sender,
    operations::{MessageSearchState, MoreHits, OperationCommand, OperationResult},
    room_sync::RoomListWorker,
    sdk::{
        Client, Room,
        reqwest::Certificate,
        ruma::{
            OwnedRoomId, OwnedUserId,
            api::client::room::create_room::v3::{Request as CreateRoomRequest, RoomPreset},
            assign,
            events::{InitialStateEvent, room::{encryption::RoomEncryptionEventContent, message::RoomMessageEventContent}},
        },
        sliding_sync::VersionBuilder,
    },
    signin::{Secret, SignInProfile},
};
use std::{path::PathBuf, time::{Duration, Instant}};

const SERVER: &str = "matrix-desktop.test";
const PHRASE: &str = "gnobbi-test-phrase-0123456789";
/// More than the timeline a sliding sync response carries for a room.
const GAP: usize = 60;

fn config() -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").expect("FIXTURE_AUTH_CONFIG required")).unwrap()).unwrap()
}

/// Another client of the account (its own device), no local store.
async fn other_client(config: &serde_json::Value, who: &str) -> Client {
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let client = Client::builder()
        .homeserver_url(config["url"].as_str().unwrap())
        .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()])
        .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
        .build()
        .await
        .unwrap();
    client.matrix_auth().login_username(format!("@{who}:{SERVER}"), config[format!("{who}_password")].as_str().unwrap()).send().await.unwrap();
    client.sync_once(Default::default()).await.unwrap();
    client
}

/// The room worker of one account as the app runs it: own profile folder, saved login restored when there is one.
struct Account {
    root: PathBuf,
    id: AccountId,
    who: &'static str,
    worker: Option<RoomListWorker>,
    ops: Option<Sender<OperationCommand>>,
    results: Option<Receiver<OperationResult>>,
    ready: tokio::sync::watch::Receiver<bool>,
}

impl Account {
    fn new(config: &serde_json::Value, who: &'static str, id: u64) -> Self {
        let root = PathBuf::from(std::env::var("FIXTURE_RUN_ROOT").unwrap()).join(format!("profile-{who}"));
        let mut account = Self { root, id: AccountId::new(id), who, worker: None, ops: None, results: None, ready: tokio::sync::watch::channel(false).1 };
        account.start(config);
        account
    }

    /// First call: sign in. Later calls: restore the saved login, like an app start (or a switch back to the account).
    fn start(&mut self, config: &serde_json::Value) {
        let (root, id, who) = (self.root.clone(), self.id, self.who);
        let (url, user, password) = (config["url"].as_str().unwrap().to_owned(), format!("@{who}:{SERVER}"), config[format!("{who}_password")].as_str().unwrap().to_owned());
        let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
        let (mut worker, mut events) = RoomListWorker::spawn(move || async move {
            let mut profile = SignInProfile::open_as(root, id).map_err(|_| matrix_engine::auth::AuthError::Storage)?;
            let phrase = Secret::new(PHRASE.into()).unwrap();
            match profile.active_account() {
                Some(_) => profile.unlock(phrase, Some(ca)).await,
                None => profile.password_login(url, user, Secret::new(password).unwrap(), phrase, Some(ca)).await,
            }
            .map_err(|_| matrix_engine::auth::AuthError::Storage)
        })
        .unwrap();
        let (ops, results) = worker.take_operation_route().unwrap();
        let (ready_tx, ready) = tokio::sync::watch::channel(false);
        // The room-list route is bounded: keep draining it.
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if matches!(event, RoomListEvent::Status(RoomSyncStatus::Ready)) {
                    let _ = ready_tx.send(true);
                }
            }
        });
        (self.worker, self.ops, self.results, self.ready) = (Some(worker), Some(ops), Some(results), ready);
    }

    async fn ready(&mut self) {
        tokio::time::timeout(Duration::from_secs(60), self.ready.wait_for(|r| *r)).await.expect("worker never ready").unwrap();
    }

    fn stop(&mut self) {
        (self.ops, self.results) = (None, None);
        self.worker.take().unwrap().shutdown().unwrap();
    }

    fn scope(&self, room: &OwnedRoomId) -> RoomScope {
        RoomScope { account_id: self.id, room_id: RoomId::new(room.as_str()) }
    }

    /// Opens the search of the room, the way the chat's lens does, and pages through every hit; the search is
    /// closed and opened again every 5 s until `done` likes the hits or `secs` pass. Returns the last excerpts.
    async fn search(&mut self, room: &OwnedRoomId, term: &str, secs: u64, done: impl Fn(&[String]) -> bool) -> Vec<String> {
        let scope = self.scope(room);
        let (ops, results) = (self.ops.as_mut().unwrap(), self.results.as_mut().unwrap());
        let end = Instant::now() + Duration::from_secs(secs);
        let mut last = Vec::new();
        while Instant::now() < end {
            ops.send(OperationCommand::SearchMessages { scope: scope.clone(), term: term.to_owned() }).await.ok().unwrap();
            let mut hits: Vec<String> = Vec::new();
            let reopen = Instant::now() + Duration::from_secs(5);
            while Instant::now() < reopen {
                let Ok(Some(result)) = tokio::time::timeout(Duration::from_millis(500), results.recv()).await else { continue };
                let OperationResult::MessageSearch { state, .. } = result else { continue };
                match state {
                    MessageSearchState::Results { hits: shown, more, .. } => {
                        hits = shown.into_iter().map(|h| h.excerpt).collect();
                        if more == MoreHits::Available {
                            ops.send(OperationCommand::MoreMessages).await.ok().unwrap();
                        }
                    }
                    MessageSearchState::NoResults { .. } => hits.clear(),
                    _ => {}
                }
                if done(&hits) {
                    return hits;
                }
            }
            last = hits;
            ops.send(OperationCommand::SearchMessages { scope: scope.clone(), term: String::new() }).await.ok().unwrap();
        }
        last
    }

    /// What the account's index keeps on disk (names of the room directories and the marker file), no content.
    fn index_state(&self) -> String {
        let dir = self.root.join(format!("account-{}-search", self.id.as_u64()));
        let rooms = std::fs::read_dir(&dir).map(|d| d.filter_map(|e| Some(e.ok()?.file_name().to_string_lossy().into_owned())).collect::<Vec<_>>()).unwrap_or_default();
        format!("index dir {rooms:?} markers {:?}", std::fs::read_to_string(dir.join("rooms.txt")).unwrap_or_default())
    }
}

/// A send on the loaded CT sometimes times out: try again (the same body, a new transaction) before failing.
async fn say(room: &Room, body: &str) {
    let mut attempt = 1;
    while let Err(error) = room.send(RoomMessageEventContent::text_plain(body)).await {
        assert!(attempt < 4, "send of {body:?} failed {attempt} times: {error}");
        attempt += 1;
    }
}

/// An encrypted DM of alice and bob, both joined with their other clients; returns them and the room.
async fn encrypted_dm(config: &serde_json::Value) -> (Client, Client, OwnedRoomId) {
    let (alice, bob) = (other_client(config, "alice").await, other_client(config, "bob").await);
    let bob_id: OwnedUserId = format!("@bob:{SERVER}").try_into().unwrap();
    let request = assign!(CreateRoomRequest::new(), {
        is_direct: true,
        invite: vec![bob_id],
        preset: Some(RoomPreset::TrustedPrivateChat),
        initial_state: vec![InitialStateEvent::with_empty_state_key(RoomEncryptionEventContent::with_recommended_defaults()).to_raw_any()],
    });
    let id = alice.create_room(request).await.unwrap().room_id().to_owned();
    let start = Instant::now();
    while bob.get_room(&id).is_none() {
        assert!(start.elapsed() < Duration::from_secs(30), "bob never got the invite");
        bob.sync_once(Default::default()).await.ok();
    }
    bob.join_room_by_id(&id).await.unwrap();
    (alice, bob, id)
}

/// Both clients know the other's devices and the room, so their encrypted messages reach every device of the DM.
async fn settle(alice: &Client, bob: &Client, id: &OwnedRoomId) -> (Room, Room) {
    for _ in 0..2 {
        alice.sync_once(Default::default()).await.unwrap();
        bob.sync_once(Default::default()).await.unwrap();
    }
    (alice.get_room(id).expect("alice room"), bob.get_room(id).expect("bob room"))
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

/// B's account was signed in and synced once (its device exists, the room is in its cache), then stopped (`park_b`).
/// A stays on. Returns A, B, the room and the other clients of alice and bob.
async fn prepare(config: &serde_json::Value, park_b: bool) -> (Account, Account, OwnedRoomId, Client, Client) {
    let (alice, bob, room) = encrypted_dm(config).await;
    let mut a = Account::new(config, "alice", 1);
    let mut b = Account::new(config, "bob", 2);
    a.ready().await;
    b.ready().await;
    // Let B's worker receive the room before it is parked.
    tokio::time::sleep(Duration::from_secs(3)).await;
    if park_b {
        b.stop();
    }
    (a, b, room, alice, bob)
}

/// One whole word of some hit (`gap1` is not `gap10`).
fn has(hits: &[String], word: &str) -> bool {
    hits.iter().any(|h| h.split_whitespace().any(|w| w == word))
}

/// Control: B never stops, so what it finds says whether the test's own encrypted DM is readable by B's device.
#[test]
#[ignore = "requires the timeline_probe script"]
fn search_finds_the_dm_of_an_account_that_stayed_on() {
    let config = config();
    runtime().block_on(async {
        let (_a, mut b, room, alice, bob) = prepare(&config, false).await;
        let (ra, rb) = settle(&alice, &bob, &room).await;
        say(&ra, "gnu-1").await;
        bob.sync_once(Default::default()).await.unwrap();
        say(&rb, "gnu-2").await;
        let found = b.search(&room, "gnu", 120, |h| has(h, "gnu-1") && has(h, "gnu-2")).await;
        assert!(has(&found, "gnu-1") && has(&found, "gnu-2"), "the account that stayed on lacks a message: {found:?} ({})", b.index_state());
    });
}

#[test]
#[ignore = "requires the timeline_probe script"]
fn search_finds_what_came_while_the_account_was_inactive() {
    let config = config();
    runtime().block_on(async {
        let (mut a, mut b, room, alice, bob) = prepare(&config, true).await;
        let (ra, rb) = settle(&alice, &bob, &room).await;
        say(&ra, "gnu-1").await;
        bob.sync_once(Default::default()).await.unwrap();
        say(&rb, "gnu-2").await;

        // The control: the account that stayed on finds both.
        let on = a.search(&room, "gnu", 40, |h| has(h, "gnu-1") && has(h, "gnu-2")).await;
        assert!(has(&on, "gnu-1") && has(&on, "gnu-2"), "the active account does not find its own DM: {on:?}");

        // Switch to B.
        b.start(&config);
        b.ready().await;
        let found = b.search(&room, "gnu", 120, |h| has(h, "gnu-1") && has(h, "gnu-2")).await;
        println!("[B] hits {found:?} ({})", b.index_state());
        assert!(has(&found, "gnu-1") && has(&found, "gnu-2"), "B's search lacks a message of the DM: {found:?} ({})", b.index_state());
    });
}

#[test]
#[ignore = "requires the timeline_probe script"]
fn search_finds_the_gap_of_an_inactive_account() {
    let config = config();
    runtime().block_on(async {
        let (_a, mut b, room, alice, bob) = prepare(&config, true).await;
        let (ra, rb) = settle(&alice, &bob, &room).await;
        say(&ra, "gnu-1").await;
        bob.sync_once(Default::default()).await.unwrap();
        for i in 0..GAP {
            say(if i % 2 == 0 { &ra } else { &rb }, &format!("gnu gap{i}")).await;
        }

        b.start(&config);
        b.ready().await;
        let want = |h: &[String]| has(h, "gnu-1") && (0..GAP).all(|i| has(h, &format!("gap{i}")));
        let found = b.search(&room, "gnu", 60, want).await;
        let missing: Vec<_> = (0..GAP).filter(|i| !has(&found, &format!("gap{i}"))).collect();
        println!("[B] hits {} of {}, missing gap indexes {missing:?} ({})", found.len(), GAP + 1, b.index_state());
        assert!(want(&found), "B's search lacks {} of {} messages of the gap, first-message={} ({})", missing.len(), GAP, has(&found, "gnu-1"), b.index_state());
    });
}
