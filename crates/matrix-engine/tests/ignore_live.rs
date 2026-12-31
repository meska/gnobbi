//! Ignoring a user hides what they wrote at once (history, quotes, reactions, room list, search, invites), also when
//! the list changes on another device, and unignoring brings it back. Real room worker on a disposable homeserver:
//! PROBE_TARGET=ignore_live PROBE_TEST=ignored_users_vanish_and_come_back python3 tools/timeline_probe.py
#![cfg(all(feature = "sdk", unix))]
#![recursion_limit = "512"]
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{
    Receiver, RoomListDiff, RoomListEvent, RoomSummary, Sender, ViewRequests,
    history::{HistoryEvent, HistoryRequest, HistoryResult, ReplyState},
    operations::{MessageSearchState, OperationCommand, OperationResult},
    room_sync::RoomListWorker,
    sdk::{
        Client, Room,
        reqwest::Certificate,
        ruma::{
            api::client::room::create_room::v3::{Request as CreateRoomRequest, RoomPreset},
            assign,
            events::{
                reaction::ReactionEventContent,
                relation::{Annotation, InReplyTo, Reply, Thread},
                room::message::{Relation, RoomMessageEventContent},
            },
            OwnedEventId, OwnedUserId,
        },
        sliding_sync::VersionBuilder,
    },
    signin::{Secret, SignInProfile},
};
use std::{collections::BTreeMap, os::unix::fs::DirBuilderExt, path::PathBuf, time::{Duration, Instant}};

const SERVER: &str = "matrix-desktop.test";
const WAIT: Duration = Duration::from_secs(30);

fn config() -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(std::env::var("FIXTURE_AUTH_CONFIG").expect("FIXTURE_AUTH_CONFIG required")).unwrap()).unwrap()
}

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

/// The engine worker of bob, logged in like the app does.
struct App {
    _worker: RoomListWorker,
    events: Receiver<RoomListEvent>,
    ops: Sender<OperationCommand>,
    results: Receiver<OperationResult>,
    history: Sender<HistoryRequest>,
    pages: Receiver<HistoryResult>,
    views: ViewRequests,
    /// `IgnoreListChanged` events seen.
    changes: usize,
    /// Who the notifying messages were from.
    alerts: Vec<String>,
    rooms: BTreeMap<String, RoomSummary>,
}

fn app(config: &serde_json::Value) -> App {
    let root = PathBuf::from(std::env::var("FIXTURE_RUN_ROOT").unwrap()).join("profile-bob");
    std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let (url, password) = (config["url"].as_str().unwrap().to_owned(), config["bob_password"].as_str().unwrap().to_owned());
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let (mut worker, events) = RoomListWorker::spawn(move || async move {
        let mut profile = SignInProfile::open(root).unwrap();
        profile
            .password_login(url, format!("@bob:{SERVER}"), Secret::new(password).unwrap(), Secret::new("gnobbi-test-phrase-0123456789".into()).unwrap(), Some(ca))
            .await
            .map_err(|_| matrix_engine::auth::AuthError::Storage)
    })
    .unwrap();
    let (ops, results) = worker.take_operation_route().unwrap();
    let (history, pages) = worker.take_history_route().unwrap();
    App { _worker: worker, events, ops, results, history, pages, views: ViewRequests::new(), changes: 0, alerts: Vec::new(), rooms: BTreeMap::new() }
}

impl App {
    /// Takes what the worker published (the route is bounded), for at least `time`.
    async fn pump(&mut self, time: Duration) {
        let end = tokio::time::Instant::now() + time;
        while let Ok(Some(event)) = tokio::time::timeout_at(end, self.events.recv()).await {
            match event {
                RoomListEvent::Diff(RoomListDiff::Upsert(room)) => {
                    self.rooms.insert(room.scope.room_id.as_str().to_owned(), *room);
                }
                RoomListEvent::Diff(RoomListDiff::Remove(scope)) => {
                    self.rooms.remove(scope.room_id.as_str());
                }
                RoomListEvent::IgnoreListChanged => self.changes += 1,
                RoomListEvent::Alert(_, message) => self.alerts.extend(message.and_then(|m| m.sender)),
                _ => {}
            }
        }
    }

    /// The newest page of the room, as the app reads it.
    async fn page(&mut self, scope: &RoomScope) -> Vec<HistoryEvent> {
        let tag = self.views.start(scope.clone()).unwrap();
        self.history.send(HistoryRequest { tag, before: None, open: false }).await.ok().expect("history route closed");
        let start = Instant::now();
        loop {
            if let Ok(page) = tokio::time::timeout(Duration::from_millis(100), self.pages.recv()).await {
                return page.expect("pages closed").page.map(|p| p.events).unwrap_or_default();
            }
            assert!(start.elapsed() < WAIT, "no history page");
            self.pump(Duration::from_millis(50)).await;
        }
    }

    /// Senders of the hits of the search of all rooms.
    async fn search(&mut self, term: &str) -> Vec<String> {
        for t in ["", term] {
            self.ops.send(OperationCommand::SearchAllMessages { term: t.into() }).await.ok().unwrap();
        }
        let start = Instant::now();
        loop {
            match tokio::time::timeout(Duration::from_millis(100), self.results.recv()).await {
                Ok(result) => match result.expect("results closed") {
                    OperationResult::AllMessageSearch { state: MessageSearchState::Results { term: t, hits, .. } } if t == term => return hits.into_iter().map(|h| h.sender).collect(),
                    OperationResult::AllMessageSearch { state: MessageSearchState::NoResults { term: t, .. } } if t == term => return Vec::new(),
                    _ => {}
                },
                Err(_) => self.pump(Duration::from_millis(50)).await,
            }
            assert!(start.elapsed() < WAIT, "no search answer");
        }
    }

    async fn ignore(&mut self, user: &str, ignore: bool) {
        self.ops.send(OperationCommand::Ignore { user_id: user.into(), ignore }).await.ok().unwrap();
        loop {
            if let OperationResult::Ignored { result, .. } = tokio::time::timeout(WAIT, self.results.recv()).await.unwrap().unwrap() {
                result.unwrap();
                return;
            }
        }
    }

    /// The «Ignored users» list: ids, and the names that arrive for them.
    async fn ignored(&mut self) -> Vec<(String, String)> {
        self.ops.send(OperationCommand::IgnoredUsers).await.ok().unwrap();
        let mut ids: Option<Vec<String>> = None;
        let mut names = BTreeMap::new();
        loop {
            match tokio::time::timeout(WAIT, self.results.recv()).await.unwrap().unwrap() {
                OperationResult::IgnoredUsers { result } => ids = Some(result.unwrap()),
                OperationResult::Profile { user_id, result: Ok(p) } => {
                    names.insert(user_id, p.name);
                }
                _ => {}
            }
            if let Some(ids) = &ids
                && ids.iter().all(|id| names.contains_key(id))
            {
                return ids.iter().map(|id| (id.clone(), names[id].clone())).collect();
            }
        }
    }

    /// What of alice is (still) visible; empty = hidden everywhere.
    async fn visible(&mut self, room: &RoomScope, invite: &str, alice: &str) -> Vec<&'static str> {
        let rows = self.page(room).await;
        let mut seen = Vec::new();
        if rows.iter().any(|r| r.sender.id == alice && !r.status) {
            seen.push("timeline");
        }
        if rows.iter().filter_map(|r| r.reply_to.as_ref()).any(|q| q.state == ReplyState::Resolved) {
            seen.push("quote");
        }
        if rows.iter().flat_map(|r| &r.reactions).flat_map(|r| &r.senders).any(|s| s.user_id == alice) {
            seen.push("reaction");
        }
        if rows.iter().filter_map(|r| r.thread.as_ref()).any(|t| t.num_replies.is_some_and(|n| n > 0)) {
            seen.push("thread");
        }
        if let Some(summary) = self.rooms.get(room.room_id.as_str()) {
            if summary.info.preview.as_deref().is_some_and(|p| p.contains("zebra alice")) {
                seen.push("preview");
            }
            // One unread is carol's: more than that is alice's.
            if summary.unread > 1 {
                seen.push("unread");
            }
        }
        if self.rooms.contains_key(invite) {
            seen.push("invite");
        }
        if self.search("zebra").await.iter().any(|s| s == alice) {
            seen.push("search");
        }
        seen
    }

    /// Reads until `want` holds or `WAIT` is over; returns what is visible then.
    async fn until(&mut self, room: &RoomScope, invite: &str, alice: &str, want: impl Fn(&[&str]) -> bool) -> Vec<&'static str> {
        let start = Instant::now();
        loop {
            self.pump(Duration::from_secs(1)).await;
            let seen = self.visible(room, invite, alice).await;
            if want(&seen) || start.elapsed() > WAIT {
                return seen;
            }
        }
    }
}

async fn joined(client: &Client, room: &Room) -> Room {
    while client.get_room(room.room_id()).is_none() {
        client.sync_once(Default::default()).await.unwrap();
    }
    client.join_room_by_id(room.room_id()).await.unwrap()
}

#[test]
#[ignore = "requires the timeline_probe script"]
fn ignored_users_vanish_and_come_back() {
    let config = config();
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let (alice, bob, carol) = (plain(&config, "alice").await, plain(&config, "bob").await, plain(&config, "carol").await);
        let carol_id: OwnedUserId = format!("@carol:{SERVER}").try_into().unwrap();
        let alice_id: OwnedUserId = format!("@alice:{SERVER}").try_into().unwrap();
        let bob_id: OwnedUserId = format!("@bob:{SERVER}").try_into().unwrap();
        let request = |name: &str| assign!(CreateRoomRequest::new(), { name: Some(name.into()), invite: vec![bob_id.clone()], preset: Some(RoomPreset::PrivateChat) });
        let room = alice.create_room(request("chat")).await.unwrap();
        let bob_room = joined(&bob, &room).await;
        room.invite_user_by_id(&carol_id).await.unwrap();
        let carol_room = joined(&carol, &room).await;
        let mine: OwnedEventId = bob_room.send(RoomMessageEventContent::text_plain("zebra bob")).await.unwrap().response.event_id;
        let theirs = room.send(RoomMessageEventContent::text_plain("zebra alice one")).await.unwrap().response.event_id;
        room.send(ReactionEventContent::new(Annotation::new(mine.clone(), "👍".into()))).await.unwrap();
        let mut thread = RoomMessageEventContent::text_plain("zebra alice thread");
        thread.relates_to = Some(Relation::Thread(Thread::plain(mine.clone(), mine.clone())));
        room.send(thread).await.unwrap();
        bob.sync_once(Default::default()).await.unwrap();
        let mut reply = RoomMessageEventContent::text_plain("zebra bob reply");
        reply.relates_to = Some(Relation::Reply(Reply::new(InReplyTo::new(theirs))));
        bob_room.send(reply).await.unwrap();
        carol_room.send(RoomMessageEventContent::text_plain("zebra carol")).await.unwrap();
        room.send(RoomMessageEventContent::text_plain("zebra alice two")).await.unwrap();
        // A room alice is not in: its preview must survive the change.
        let solo = bob.create_room(assign!(CreateRoomRequest::new(), { name: Some("solo".into()) })).await.unwrap();
        solo.send(RoomMessageEventContent::text_plain("zebra solo")).await.unwrap();
        let solo = solo.room_id().to_string();
        let invite = alice.create_room(request("invito")).await.unwrap().room_id().to_string();

        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(room.room_id().as_str()) };
        alice.account().set_display_name(Some("Alice Rossi")).await.unwrap();
        let listed = [(alice_id.to_string(), "Alice Rossi".to_owned())];
        let mut app = app(&config);
        let all = ["timeline", "quote", "reaction", "thread", "preview", "unread", "invite", "search"];
        let complete = |seen: &[&str]| all.iter().all(|a| seen.contains(a));
        let before = app.until(&scope, &invite, alice_id.as_str(), complete).await;
        println!("[prima] {before:?}");
        assert!(complete(&before), "fixture incomplete: {before:?}");

        let preview = |app: &App, id: &str| app.rooms.get(id).and_then(|r| r.info.preview.clone());
        // 1. Ignored from another device.
        bob.account().ignore_user(&alice_id).await.unwrap();
        let other = app.until(&scope, &invite, alice_id.as_str(), |s| s.is_empty()).await;
        println!("[ignorata da un altro dispositivo] ancora visibile: {other:?}");
        app.pump(Duration::from_secs(8)).await;
        let others = (preview(&app, room.room_id().as_str()), preview(&app, &solo), app.page(&scope).await.iter().any(|r| r.body == "zebra carol"));
        println!("[resta degli altri] anteprima stanza, anteprima solo, messaggio di carol: {others:?}; non letti {:?}", app.rooms.get(room.room_id().as_str()).map(|r| r.unread));
        assert!(app.changes > 0, "no IgnoreListChanged");
        let unread = app.rooms.get(room.room_id().as_str()).map(|r| r.unread);

        assert_eq!(app.ignored().await, listed, "list after ignore from another device");

        // 2. Unignored: everything comes back. The other device reads its list back first (the SDK edits the synced one).
        bob.sync_once(Default::default()).await.unwrap();
        bob.account().unignore_user(&alice_id).await.unwrap();
        let back = app.until(&scope, &invite, alice_id.as_str(), complete).await;
        println!("[sbloccata] visibile: {back:?}");
        assert_eq!(app.ignored().await, [], "list after unignore from another device");

        // 3. Ignored from this app.
        app.ignore(alice_id.as_str(), true).await;
        let own = app.until(&scope, &invite, alice_id.as_str(), |s| s.is_empty()).await;
        println!("[ignorata da qui] ancora visibile: {own:?}");
        assert_eq!(app.ignored().await, listed, "list after own ignore");
        app.alerts.clear();
        carol_room.send(RoomMessageEventContent::text_plain("zebra carol ancora")).await.unwrap();
        room.send(RoomMessageEventContent::text_plain("zebra alice muta")).await.unwrap();
        app.pump(Duration::from_secs(8)).await;
        let alerts = app.alerts.clone();
        println!("[notifiche mentre ignorata] {alerts:?}");
        app.ignore(alice_id.as_str(), false).await;
        let again = app.until(&scope, &invite, alice_id.as_str(), complete).await;
        println!("[sbloccata da qui] visibile: {again:?}");
        assert_eq!(app.ignored().await, [], "list after own unignore");

        assert!(other.is_empty(), "other device: still visible {other:?}");
        assert_eq!(others, (Some("zebra carol".to_owned()), Some("zebra solo".to_owned()), true), "what others wrote must stay");
        assert!(complete(&back), "after unignore only {back:?}");
        assert!(own.is_empty(), "own ignore: still visible {own:?}");
        assert!(!alerts.is_empty() && alerts.iter().all(|a| a.starts_with("carol")), "alerts while ignored: {alerts:?}");
        assert_eq!(unread, Some(1), "carol's message stays unread");
        assert!(complete(&again), "after own unignore only {again:?}");
    });
}
