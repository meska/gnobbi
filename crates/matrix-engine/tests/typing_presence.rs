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
    presence::{Event, Machine, Presence},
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
    worker: Option<RoomListWorker>,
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
        .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
        .build()
        .await
        .unwrap();
    client.matrix_auth().login_username(format!("@{who}:{SERVER}"), config[format!("{who}_password")].as_str().unwrap()).send().await.unwrap();
    client
}

/// The engine worker of `who`, logged in like the app does (own profile folder), plus its routes.
fn peer(config: &serde_json::Value, who: &str, id: u64) -> Peer {
    peer_in(config, who, who)
}

/// Same account, own profile folder: a second `profile` of `who` is a second device (the Mac and the iPhone).
fn peer_in(config: &serde_json::Value, who: &str, profile: &str) -> Peer {
    let root = PathBuf::from(std::env::var("FIXTURE_RUN_ROOT").unwrap()).join(format!("profile-{profile}"));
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
    Peer { worker: Some(worker), typing, ops, results }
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
        self.publish_state(if share_online { PresenceState::Online } else { PresenceState::Offline }).await;
    }

    async fn publish_state(&mut self, state: PresenceState) {
        self.ask(OperationCommand::PublishPresence { state }, |r| matches!(r, OperationResult::PresencePublished)).await;
    }

    /// What the shell does with the machine's answer: publish it when there is one.
    async fn feed(&mut self, out: Option<PresenceState>) -> bool {
        match out {
            Some(state) => { self.publish_state(state).await; true }
            None => false,
        }
    }

    /// Poll `user`'s presence from this peer until `want` accepts it; panics after 15 s with the last value.
    async fn until(&mut self, user: &str, what: &str, want: impl Fn(&Option<Presence>) -> bool) -> Option<Presence> {
        let start = Instant::now();
        loop {
            let p = self.presence_of(user).await;
            if want(&p) {
                return p;
            }
            assert!(start.elapsed() < Duration::from_secs(15), "{what}: last seen {p:?} after 15 s");
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    async fn status_of(&mut self, user: &str) -> Option<String> {
        let want = user.to_owned();
        match self.ask(OperationCommand::ReadPresence { user: user.to_owned() }, move |r| matches!(r, OperationResult::PresenceRead { user, .. } if *user == want)).await {
            OperationResult::PresenceRead { status, .. } => status,
            _ => unreachable!(),
        }
    }

    async fn set_status(&mut self, text: &str) {
        let r = self.ask(OperationCommand::SetStatus { status: text.to_owned() }, |r| matches!(r, OperationResult::StatusSet { .. })).await;
        assert!(matches!(r, OperationResult::StatusSet { ok: true, .. }), "status refused");
    }

    async fn presence_supported(&mut self) -> bool {
        match self.ask(OperationCommand::PresenceSupport, |r| matches!(r, OperationResult::PresenceSupport { .. })).await {
            OperationResult::PresenceSupport { supported } => supported,
            _ => unreachable!(),
        }
    }

    /// `user`'s phrase must become `want` within 15 s, then stay so for `secs`.
    async fn status_is(&mut self, user: &str, what: &str, want: Option<&str>, secs: f32) {
        let start = Instant::now();
        while self.status_of(user).await.as_deref() != want {
            assert!(start.elapsed() < Duration::from_secs(15), "{what}: status never became {want:?}: {:?}", self.status_of(user).await);
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let end = Instant::now() + Duration::from_secs_f32(secs);
        while Instant::now() < end {
            assert_eq!(self.status_of(user).await.as_deref(), want, "{what}: status changed");
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }

    /// Everything `user` shows for `secs`: all values, polled every 200 ms.
    async fn watch(&mut self, user: &str, secs: f32) -> Vec<Option<Presence>> {
        let end = Instant::now() + Duration::from_secs_f32(secs);
        let mut seen = vec![];
        while Instant::now() < end {
            seen.push(self.presence_of(user).await);
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        seen
    }

    /// Close like the app: the worker publishes the explicit offline (1 s cap) before it ends.
    fn close(&mut self) {
        self.worker.take().expect("already closed").shutdown().ok();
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
        assert!(!a.presence_supported().await, "the UI must be able to hide the phrase");
        assert_eq!(b.status_of(&format!("@alice:{SERVER}")).await, None);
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

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

const S: fn(u64) -> Duration = Duration::from_secs;

/// Needs DISPOSABLE_NO_PRESENCE_LIMIT=1: Synapse drops a second update of one user within 10 s (rc_presence.per_user).
#[test]
#[ignore = "requires the timeline_probe script with DISPOSABLE_NO_PRESENCE_LIMIT=1"]
fn presence_lifecycle_with_injected_clock() {
    let config = config();
    runtime().block_on(async {
        let _scope = dm(&config).await;
        let (mut a, mut b) = (peer(&config, "alice", 1), peer(&config, "bob", 2));
        let alice = format!("@alice:{SERVER}");
        let mut m = Machine::new(true, S(0));

        // A online -> B online.
        assert!(a.feed(m.event(Event::Active, S(1))).await);
        assert_eq!(b.until(&alice, "online", |p| *p == Some(Presence::Online)).await, Some(Presence::Online));
        // Repeated input and ticks below the threshold: no transition, B keeps seeing online.
        for t in 2..50 {
            assert!(!a.feed(m.event(Event::Active, S(t))).await && !a.feed(m.tick(S(t))).await);
        }
        assert!(!a.feed(m.tick(S(300))).await, "299 s idle is not idle yet (last input at 49 s)");

        // A idle (injected clock, no real wait) -> B unavailable, with a sensible last activity.
        assert!(a.feed(m.tick(S(49 + 300))).await);
        let Some(Presence::Unavailable(last)) = b.until(&alice, "unavailable", |p| matches!(p, Some(Presence::Unavailable(_)))).await else { unreachable!() };
        println!("[presence] unavailable, last activity {} ms ago", now_ms().saturating_sub(last.expect("server gave no last_active_ago")));
        assert!(now_ms().abs_diff(last.unwrap()) < 60_000);
        // A's own sync (its worker keeps syncing) never brings it back online; repeated ticks publish nothing.
        assert!(!a.feed(m.tick(S(1000))).await);
        let seen = b.watch(&alice, 6.0).await;
        assert!(seen.iter().all(|p| matches!(p, Some(Presence::Unavailable(_)))), "sync flipped A: {seen:?}");

        // First input wakes it up at once.
        assert!(a.feed(m.event(Event::Active, S(1001))).await);
        b.until(&alice, "back online", |p| *p == Some(Presence::Online)).await;

        // Hidden window: unavailable after five minutes, first input online again.
        assert!(!a.feed(m.event(Event::Hidden, S(1010))).await);
        assert!(a.feed(m.tick(S(1010 + 300))).await);
        b.until(&alice, "hidden -> unavailable", |p| matches!(p, Some(Presence::Unavailable(_)))).await;
        assert!(a.feed(m.event(Event::Active, S(1400))).await);
        b.until(&alice, "online after hidden", |p| *p == Some(Presence::Online)).await;

        // Explicit close -> offline with a last seen time close to now; a second close publishes nothing.
        assert!(a.feed(m.event(Event::Closed, S(1500))).await);
        let seen = b.until(&alice, "offline", |p| matches!(p, Some(Presence::LastSeen(_)))).await;
        let Some(Presence::LastSeen(at)) = seen else { unreachable!() };
        assert!(now_ms().abs_diff(at) < 60_000, "last seen {} ms off", now_ms().abs_diff(at));
        assert!(!a.feed(m.event(Event::Closed, S(1501))).await);
        // Back from the dead.
        assert!(a.feed(m.event(Event::Active, S(1600))).await);
        b.until(&alice, "reopened", |p| *p == Some(Presence::Online)).await;

        // Rapid flapping (50 transitions, last write wins): B ends on the machine's last state.
        for i in 0..25u64 {
            assert!(a.feed(m.event(Event::Closed, S(2000 + 2 * i))).await);
            assert!(a.feed(m.event(Event::Active, S(2001 + 2 * i))).await);
        }
        assert!(a.feed(m.event(Event::Closed, S(3000))).await);
        b.until(&alice, "after flapping", |p| matches!(p, Some(Presence::LastSeen(_)))).await;

        // Closing the worker (app exit, with the 1 s cap) while online: B sees offline.
        assert!(a.feed(m.event(Event::Active, S(3001))).await);
        b.until(&alice, "online before exit", |p| *p == Some(Presence::Online)).await;
        a.close();
        b.until(&alice, "offline after worker exit", |p| matches!(p, Some(Presence::LastSeen(_)))).await;
    });
}

/// The server's default `rc_presence` (no DISPOSABLE_NO_PRESENCE_LIMIT): a second update of one user within 10 s gets a 429
/// and is dropped. Every transition below comes right after the previous one, so each has to be sent again by the engine.
#[test]
#[ignore = "requires the timeline_probe script (default rate limit, no DISPOSABLE_NO_PRESENCE_LIMIT)"]
fn presence_transitions_under_the_standard_rate_limit() {
    let config = config();
    runtime().block_on(async {
        let _scope = dm(&config).await;
        // The limit itself, seen on the wire with a plain SDK client (bob, who publishes nothing else here).
        let bob_plain = plain(&config, "bob").await;
        let user: OwnedUserId = format!("@bob:{SERVER}").try_into().unwrap();
        // No SDK retry: the 429 itself (the SDK would wait the 10 s and hide it).
        let put = |state| bob_plain.send(matrix_engine::sdk::ruma::api::client::presence::set_presence::v3::Request::new(user.clone(), state)).with_request_config(matrix_sdk::config::RequestConfig::new().disable_retry());
        put(PresenceState::Online).await.expect("the first update passes");
        let refused = put(PresenceState::Unavailable).await.expect_err("the second one is limited");
        let Some(matrix_sdk::ruma::api::error::ErrorKind::LimitExceeded(limit)) = refused.client_api_error_kind() else { panic!("{refused:?}") };
        assert!(limit.retry_after.is_some(), "{limit:?}");
        println!("[presence] second update within 10 s: 429, {limit:?}");

        let (mut a, mut b) = (peer(&config, "alice", 1), peer(&config, "bob", 2));
        let alice = format!("@alice:{SERVER}");
        let mut m = Machine::new(true, S(0));
        let started = Instant::now();
        // A phrase set right after another update is refused at first and sent again.
        a.publish(true).await;
        a.set_status("subito").await;
        b.status_is(&alice, "phrase under the rate limit", Some("subito"), 0.0).await;
        // Online, idle, online again, one after the other with no wait: B follows each one (the deferred ones arrive within ~11 s).
        assert!(a.feed(m.event(Event::Active, S(1))).await);
        b.until(&alice, "online", |p| *p == Some(Presence::Online)).await;
        assert!(a.feed(m.tick(S(1 + 300))).await);
        b.until(&alice, "unavailable", |p| matches!(p, Some(Presence::Unavailable(_)))).await;
        assert!(a.feed(m.event(Event::Active, S(400))).await);
        b.until(&alice, "back online", |p| *p == Some(Presence::Online)).await;
        // Order: a burst ends on the LAST value, never on an older deferred one (online, idle, online, closed).
        assert!(a.feed(m.tick(S(400 + 300))).await);
        assert!(a.feed(m.event(Event::Active, S(800))).await);
        assert!(a.feed(m.event(Event::Closed, S(801))).await);
        b.until(&alice, "closed", |p| matches!(p, Some(Presence::LastSeen(_)))).await;
        let after = b.watch(&alice, 12.0).await;
        assert!(after.iter().all(|p| matches!(p, Some(Presence::LastSeen(_)))), "an older update overtook the close: {after:?}");
        // Privacy off right after an online: B ends offline and stays so.
        assert!(a.feed(m.event(Event::Active, S(900))).await);
        assert!(a.feed(m.set_share_online(false, S(901))).await);
        b.until(&alice, "privacy off", |p| matches!(p, None | Some(Presence::LastSeen(_)))).await;
        let after = b.watch(&alice, 12.0).await;
        assert!(after.iter().all(|p| matches!(p, None | Some(Presence::LastSeen(_)))), "online after privacy off: {after:?}");
        println!("[presence] standard rate limit: all transitions followed in {:.0} s", started.elapsed().as_secs_f32());
    });
}

/// Privacy off: B never sees A online, not even for an instant at start (polled from before A's login, through its first sync).
#[test]
#[ignore = "requires the timeline_probe script with DISPOSABLE_NO_PRESENCE_LIMIT=1"]
fn presence_privacy_off_is_always_offline() {
    let config = config();
    runtime().block_on(async {
        let _scope = dm(&config).await;
        let mut b = peer(&config, "bob", 2);
        let alice = format!("@alice:{SERVER}");
        let before = b.watch(&alice, 2.0).await;
        let mut a = peer(&config, "alice", 1);
        let mut seen = before;
        // Login and first sync happen inside this window; the ask proves A's worker is up.
        seen.extend(b.watch(&alice, 8.0).await);
        a.presence_of(&format!("@bob:{SERVER}")).await;
        let mut m = Machine::new(false, S(0));
        assert!(a.feed(m.event(Event::Active, S(1))).await, "one explicit offline at start");
        seen.extend(b.watch(&alice, 3.0).await);
        // Input, idle, hidden and close change nothing, nothing is published, B keeps seeing offline.
        for out in [m.event(Event::Active, S(2)), m.tick(S(900)), m.event(Event::Hidden, S(901)), m.event(Event::Closed, S(902))] {
            assert!(!a.feed(out).await);
        }
        seen.extend(b.watch(&alice, 3.0).await);
        println!("[presence] privacy off, {} samples, distinct: {:?}", seen.len(), seen.iter().map(|p| format!("{p:?}").chars().take(9).collect::<String>()).collect::<std::collections::BTreeSet<_>>());
        assert!(seen.iter().all(|p| matches!(p, None | Some(Presence::LastSeen(_)))), "B saw A online/unavailable: {:?}", seen.iter().filter(|p| matches!(p, Some(Presence::Online | Presence::Unavailable(_)))).collect::<Vec<_>>());
        // Turning the option on shows it, off again hides it.
        a.feed(m.event(Event::Active, S(903))).await; // the user comes back with the option still off
        assert!(a.feed(m.set_share_online(true, S(904))).await);
        b.until(&alice, "option on", |p| matches!(p, Some(Presence::Online | Presence::Unavailable(_)))).await;
        assert!(a.feed(m.set_share_online(false, S(905))).await);
        b.until(&alice, "option off", |p| matches!(p, None | Some(Presence::LastSeen(_)))).await;
    });
}

/// How the server combines two sessions of one account (the Mac and the iPhone). Synapse 1.163 keeps one state per
/// device and shows the most active one (online > unavailable > offline), not the last write; the test asserts that
/// on Synapse and only prints on any other server (Tuwunel), so the difference is documented, not hidden.
#[test]
#[ignore = "requires the timeline_probe script with DISPOSABLE_NO_PRESENCE_LIMIT=1"]
fn presence_two_sessions_of_one_account() {
    let config = config();
    runtime().block_on(async {
        let strict = config["kind"] == "synapse";
        let _scope = dm(&config).await;
        let (mut mac, mut phone, mut b) = (peer_in(&config, "alice", "mac"), peer_in(&config, "alice", "phone"), peer(&config, "bob", 2));
        let alice = format!("@alice:{SERVER}");
        let (mut m_mac, mut m_phone) = (Machine::new(true, S(0)), Machine::new(true, S(0)));
        let kind = |p: &Option<Presence>| match p { Some(Presence::Online) => "online", Some(Presence::Unavailable(_)) => "unavailable", Some(Presence::LastSeen(_)) => "offline", None => "nothing" };
        // (what happened, what Synapse must show); B is watched 3 s after each step.
        let mut steps: Vec<(&str, &str, Vec<&str>)> = vec![];
        mac.feed(m_mac.event(Event::Active, S(1))).await;
        mac.feed(m_mac.tick(S(301))).await;
        b.until(&alice, "mac idle", |p| matches!(p, Some(Presence::Unavailable(_)))).await;
        steps.push(("mac idle, phone not started", "unavailable", b.watch(&alice, 2.0).await.iter().map(kind).collect()));
        phone.feed(m_phone.event(Event::Active, S(302))).await;
        b.until(&alice, "phone active", |p| *p == Some(Presence::Online)).await;
        steps.push(("mac idle, phone active", "online", b.watch(&alice, 3.0).await.iter().map(kind).collect()));
        // The mac goes online and idle again AFTER the phone: last write would say unavailable, the combination online.
        mac.feed(m_mac.event(Event::Active, S(303))).await;
        mac.feed(m_mac.tick(S(603))).await;
        steps.push(("phone active, mac idle written last", "online", b.watch(&alice, 3.0).await.iter().map(kind).collect()));
        phone.feed(m_phone.event(Event::Closed, S(700))).await;
        steps.push(("phone closed, mac idle", "unavailable", b.watch(&alice, 3.0).await.iter().map(kind).collect()));
        mac.feed(m_mac.event(Event::Active, S(701))).await;
        steps.push(("phone closed, mac active", "online", b.watch(&alice, 3.0).await.iter().map(kind).collect()));
        mac.feed(m_mac.event(Event::Closed, S(800))).await;
        steps.push(("both closed", "offline", b.watch(&alice, 3.0).await.iter().map(kind).collect()));
        let mut bad = vec![];
        for (what, want, seen) in &steps {
            let distinct: std::collections::BTreeSet<_> = seen.iter().collect();
            println!("[2 sessions] {what}: B sees {distinct:?} (expected on Synapse: {want})");
            if distinct != std::collections::BTreeSet::from([want]) {
                bad.push(*what);
            }
        }
        assert!(!strict || bad.is_empty(), "differs from the most-active-device rule: {bad:?}");
    });
}

/// An account nobody ever saw online, with the online option off and no phrase: the server still has presence.
#[test]
#[ignore = "requires the timeline_probe script"]
fn never_seen_account_with_online_off_has_presence() {
    let config = config();
    runtime().block_on(async {
        let mut a = peer(&config, "alice", 1);
        a.publish(false).await;
        assert!(a.presence_supported().await, "the field must show");
        assert_eq!(a.status_of(&format!("@alice:{SERVER}")).await, None, "and it is empty");
    });
}

const PHRASE: &str = "in ferie 🌴👨‍👩‍👧";

/// The phrase survives every presence change, the syncs after it, going to the background and closing the app.
#[test]
#[ignore = "requires the timeline_probe script with DISPOSABLE_NO_PRESENCE_LIMIT=1"]
fn status_persists_across_states_and_close() {
    let config = config();
    runtime().block_on(async {
        let _scope = dm(&config).await;
        let (mut a, mut b) = (peer(&config, "alice", 1), peer(&config, "bob", 2));
        let alice = format!("@alice:{SERVER}");
        let mut m = Machine::new(true, S(0));
        a.feed(m.event(Event::Active, S(1))).await;
        assert!(a.presence_supported().await);
        a.set_status(PHRASE).await;
        b.status_is(&alice, "set", Some(PHRASE), 3.0).await;
        a.feed(m.tick(S(400))).await;
        b.status_is(&alice, "idle", Some(PHRASE), 3.0).await;
        a.feed(m.event(Event::Active, S(401))).await;
        a.feed(m.event(Event::Hidden, S(402))).await;
        a.feed(m.tick(S(900))).await;
        b.status_is(&alice, "background", Some(PHRASE), 3.0).await;
        a.feed(m.event(Event::Closed, S(901))).await;
        b.status_is(&alice, "offline", Some(PHRASE), 3.0).await;
        a.feed(m.event(Event::Active, S(902))).await;
        b.status_is(&alice, "online again", Some(PHRASE), 3.0).await;
        // Its own too (to prefill the field).
        a.status_is(&alice, "own", Some(PHRASE), 0.0).await;
        a.close();
        b.status_is(&alice, "app closed, no sync", Some(PHRASE), 40.0).await;
        println!("[status] kept through online, idle, background, offline, close and 40 s without sync");
    });
}

/// A device that never set a phrase keeps the one set elsewhere; an explicit clear removes it and nothing brings it back.
#[test]
#[ignore = "requires the timeline_probe script with DISPOSABLE_NO_PRESENCE_LIMIT=1"]
fn status_two_devices() {
    let config = config();
    runtime().block_on(async {
        let _scope = dm(&config).await;
        let (mut mac, mut phone, mut b) = (peer_in(&config, "alice", "mac"), peer_in(&config, "alice", "phone"), peer(&config, "bob", 2));
        let alice = format!("@alice:{SERVER}");
        let (mut m_mac, mut m_phone) = (Machine::new(true, S(0)), Machine::new(true, S(0)));
        mac.feed(m_mac.event(Event::Active, S(1))).await;
        phone.feed(m_phone.event(Event::Active, S(1))).await;
        phone.set_status("al mare").await;
        b.status_is(&alice, "set on the phone", Some("al mare"), 2.0).await;
        mac.feed(m_mac.tick(S(400))).await;
        mac.feed(m_mac.event(Event::Active, S(401))).await;
        mac.feed(m_mac.event(Event::Closed, S(402))).await;
        b.status_is(&alice, "mac states", Some("al mare"), 3.0).await;
        mac.set_status("").await;
        b.status_is(&alice, "cleared on the mac", None, 2.0).await;
        phone.feed(m_phone.tick(S(400))).await;
        phone.feed(m_phone.event(Event::Active, S(401))).await;
        b.status_is(&alice, "phone states after the clear", None, 3.0).await;
        println!("[status] two devices: kept and cleared");
    });
}

/// Whatever another client wrote arrives as one short line without control or direction characters.
#[test]
#[ignore = "requires the timeline_probe script with DISPOSABLE_NO_PRESENCE_LIMIT=1"]
fn status_of_others_is_cleaned() {
    let config = config();
    runtime().block_on(async {
        let _scope = dm(&config).await;
        let bob = plain(&config, "bob").await;
        let mut a = peer(&config, "alice", 1);
        let user: OwnedUserId = format!("@bob:{SERVER}").try_into().unwrap();
        let mut request = matrix_engine::sdk::ruma::api::client::presence::set_presence::v3::Request::new(user.clone(), PresenceState::Online);
        request.status_msg = Some(format!("uno\ndue\u{202e}\u{0} {}", "x".repeat(2000)));
        bob.send(request).await.unwrap();
        let start = Instant::now();
        let seen = loop {
            if let Some(seen) = a.status_of(user.as_str()).await { break seen; }
            assert!(start.elapsed() < Duration::from_secs(15), "no status");
            tokio::time::sleep(Duration::from_millis(250)).await;
        };
        assert!(seen.starts_with("uno due x"), "{seen:?}");
        assert_eq!(seen.chars().count(), matrix_engine::presence::STATUS_MAX, "{seen:?}");
    });
}
