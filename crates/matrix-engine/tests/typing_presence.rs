//! «Is typing» and presence between two accounts through the real room worker, on a disposable Synapse
//! (alice and bob in a DM). Driver: PROBE_TARGET=typing_presence PROBE_TEST=<test name> PROBE_SERVER=synapse
//! python3 the timeline_probe script; `presence_off_on_the_server` needs DISPOSABLE_NO_PRESENCE=1 (and PROBE_TEST of
//! its own name), the other one the default server (presence on).
#![cfg(all(feature = "sdk", unix))]
#![recursion_limit = "256"]
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{
    RoomListEvent, Receiver, Sender,
    operations::{OperationCommand, OperationResult},
    presence::Presence,
    room_sync::RoomListWorker,
    sdk::{
        Client,
        reqwest::Certificate,
        ruma::{
            api::client::room::create_room::v3::{Request as CreateRoomRequest, RoomPreset},
            assign, presence::PresenceState, OwnedUserId, RoomId as SdkRoomId,
        },
        sliding_sync::VersionBuilder,
    },
    signin::{Secret, SignInProfile},
};
use std::{os::unix::fs::DirBuilderExt, path::PathBuf, time::{Duration, Instant}};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

const SERVER: &str = "matrix-desktop.test";

struct Peer {
    _worker: RoomListWorker,
    typing: UnboundedReceiver<(RoomScope, Vec<String>)>,
    ops: Sender<OperationCommand>,
    results: Receiver<OperationResult>,
}

fn config() -> serde_json::Value {
    let path = std::env::var("FIXTURE_AUTH_CONFIG").expect("FIXTURE_AUTH_CONFIG required");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Plain SDK client (no sync): only to create the room and join it.
async fn plain(config: &serde_json::Value, who: &str) -> Client {
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let client = Client::builder()
        .homeserver_url(config["url"].as_str().unwrap())
        .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()])
        .sliding_sync_version_builder(VersionBuilder::DiscoverNative)
        .build()
        .await
        .unwrap();
    client.matrix_auth().login_username(format!("@{who}:{SERVER}"), config[format!("{who}_password")].as_str().unwrap()).send().await.unwrap();
    client
}

/// The engine worker of `who`, logged in like the app does (own profile folder), plus its routes.
fn peer(config: &serde_json::Value, who: &str, id: u64) -> Peer {
    let root = PathBuf::from(std::env::var("FIXTURE_RUN_ROOT").unwrap()).join(format!("profile-{who}"));
    std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let (url, user, password) = (config["url"].as_str().unwrap().to_owned(), format!("@{who}:{SERVER}"), config[format!("{who}_password")].as_str().unwrap().to_owned());
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let (mut worker, mut events) = RoomListWorker::spawn(move || async move {
        let mut profile = SignInProfile::open(root).unwrap();
        profile
            .password_login(url, user, Secret::new(password).unwrap(), Secret::new("gnobbi-test-phrase-0123456789".into()).unwrap(), Some(ca))
            .await
            .map_err(|_| matrix_engine::auth::AuthError::Storage)
    })
    .unwrap();
    let (ops, results) = worker.take_operation_route().unwrap();
    let (tx, typing) = unbounded_channel();
    // The room-list route is bounded: keep draining it, keep only the typing lines.
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if let RoomListEvent::Typing(scope, names) = event {
                let _ = tx.send((scope, names));
            }
        }
    });
    let _ = id;
    Peer { _worker: worker, typing, ops, results }
}

impl Peer {
    async fn ask(&mut self, command: OperationCommand, mut wanted: impl FnMut(&OperationResult) -> bool) -> OperationResult {
        self.ops.send(command).await.ok().expect("operation route closed");
        let start = Instant::now();
        loop {
            let left = Duration::from_secs(20).saturating_sub(start.elapsed());
            let result = tokio::time::timeout(left, self.results.recv()).await.expect("no answer in 20 s").expect("results closed");
            if wanted(&result) {
                return result;
            }
        }
    }

    /// The worker's own room list may not hold the room yet: the first notices can be refused, so retry for a while.
    async fn typing(&mut self, scope: &RoomScope, on: bool) {
        let start = Instant::now();
        loop {
            let r = self.ask(OperationCommand::Typing { scope: scope.clone(), typing: on }, |r| matches!(r, OperationResult::Typed { .. })).await;
            if matches!(r, OperationResult::Typed { result: Ok(()), .. }) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "typing notice refused for 30 s");
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    async fn presence_of(&mut self, user: &str) -> Option<Presence> {
        let want = user.to_owned();
        match self.ask(OperationCommand::ReadPresence { user: user.to_owned() }, move |r| matches!(r, OperationResult::PresenceRead { user, .. } if *user == want)).await {
            OperationResult::PresenceRead { presence, .. } => presence,
            _ => unreachable!(),
        }
    }

    async fn publish(&mut self, share_online: bool) {
        self.ask(OperationCommand::PublishPresence { state: if share_online { PresenceState::Online } else { PresenceState::Offline } }, |r| matches!(r, OperationResult::PresencePublished)).await;
    }

    /// Next typing line for `scope` within `secs`; None = none came.
    async fn next_typing(&mut self, scope: &RoomScope, secs: f32) -> Option<Vec<String>> {
        let end = Instant::now() + Duration::from_secs_f32(secs);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, self.typing.recv()).await {
                Ok(Some((s, names))) if s == *scope => return Some(names),
                Ok(Some(_)) => {}
                _ => return None,
            }
        }
    }
}

/// Alice and bob in one DM, both joined; returns the scope the workers use.
async fn dm(config: &serde_json::Value) -> RoomScope {
    let (alice, bob) = (plain(config, "alice").await, plain(config, "bob").await);
    let bob_id: OwnedUserId = format!("@bob:{SERVER}").try_into().unwrap();
    let request = assign!(CreateRoomRequest::new(), { is_direct: true, invite: vec![bob_id], preset: Some(RoomPreset::TrustedPrivateChat) });
    let id = alice.create_room(request).await.unwrap().room_id().to_owned();
    let start = Instant::now();
    while bob.get_room(&id).is_none() {
        assert!(start.elapsed() < Duration::from_secs(30), "bob never got the invite");
        bob.sync_once(Default::default()).await.ok();
    }
    bob.join_room_by_id(<&SdkRoomId>::from(id.as_ref())).await.unwrap();
    RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id.as_str()) }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

#[test]
#[ignore = "requires the timeline_probe script"]
fn typing_and_presence_between_two_accounts() {
    let config = config();
    runtime().block_on(async {
        let scope = dm(&config).await;
        let (mut a, mut b) = (peer(&config, "alice", 1), peer(&config, "bob", 2));
        let alice = format!("@alice:{SERVER}");

        // Scenario 1: B sees A typing (the watch starts when B lists the room, so A renews every 3.5 s until it shows)…
        let mut sent = Instant::now();
        let mut names = None;
        for _ in 0..10 {
            a.typing(&scope, true).await;
            sent = Instant::now();
            if let Some(n) = b.next_typing(&scope, 3.5).await {
                names = Some(n);
                break;
            }
        }
        let names = names.expect("bob never saw alice typing");
        assert_eq!(names.len(), 1, "{names:?}");
        println!("[typing] B sees: {names:?}");
        // …and with no renewal the server forgets after ~4 s (the SDK sends timeout 4 s).
        let off = b.next_typing(&scope, 20.0).await.expect("typing never stopped");
        let idle = sent.elapsed().as_secs_f32();
        assert!(off.is_empty(), "{off:?}");
        // Synapse keeps a notice a little longer than the 4 s asked; the app itself sends the stop at 4 s (Sender, unit tested).
        assert!((3.0..=20.0).contains(&idle), "stop after {idle:.1} s from the last notice");
        println!("[typing] stop on idle after {idle:.1} s from the last notice");
        // The explicit stop (message sent / draft emptied) is immediate.
        a.typing(&scope, true).await;
        assert_eq!(b.next_typing(&scope, 5.0).await.map(|n| n.len()), Some(1));
        let at = Instant::now();
        a.typing(&scope, false).await;
        assert_eq!(b.next_typing(&scope, 5.0).await, Some(vec![]));
        println!("[typing] explicit stop after {:.2} s", at.elapsed().as_secs_f32());
        assert!(at.elapsed() < Duration::from_secs(3));

        // Scenario 2: online, then offline with a last seen time.
        a.publish(true).await;
        let online = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(p) = b.presence_of(&alice).await {
                    return p;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
        .await
        .expect("bob never saw alice online");
        assert_eq!(online, Presence::Online);
        // Synapse silently ignores a second presence update of the same user within 10 s (rc_presence.per_user).
        tokio::time::sleep(Duration::from_secs(11)).await;
        a.publish(false).await;
        let start = Instant::now();
        let seen = loop {
            let p = b.presence_of(&alice).await;
            println!("[presence] {:.1} s after offline: {p:?}", start.elapsed().as_secs_f32());
            if !matches!(p, Some(Presence::Online)) || start.elapsed() > Duration::from_secs(20) {
                break p;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        match seen {
            Some(Presence::LastSeen(at)) => assert!(now.abs_diff(at) < 120_000, "last seen {} ms off", now.abs_diff(at)),
            other => panic!("after offline bob sees {other:?}"),
        }
    });
}

#[test]
#[ignore = "requires the timeline_probe script with DISPOSABLE_NO_PRESENCE=1"]
fn presence_off_on_the_server() {
    let config = config();
    runtime().block_on(async {
        let scope = dm(&config).await;
        let (mut a, mut b) = (peer(&config, "alice", 1), peer(&config, "bob", 2));
        // Publishing and reading never fail; the answer is «nothing to show».
        a.publish(true).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(b.presence_of(&format!("@alice:{SERVER}")).await, None);
        // Typing is not presence: it keeps working.
        let mut seen = None;
        for _ in 0..10 {
            a.typing(&scope, true).await;
            if let Some(n) = b.next_typing(&scope, 3.5).await {
                seen = Some(n);
                break;
            }
        }
        assert_eq!(seen.map(|n| n.len()), Some(1));
    });
}
