//! Back from the background on a real homeserver: the account worker is ended and started again on the same store, as
//! iOS does, and the open room must still show every message it showed, plus the new ones, in server order.
//! Needs a disposable homeserver on loopback with the accounts `alice` and `bob`; `RESUME_FIXTURE` names a JSON file
//! `{"url": "http://127.0.0.1:…/", "alice": "<password>", "bob": "<password>"}`.
#![cfg(unix)]
#![recursion_limit = "512"]
use matrix_desktop::{DemoHistory, HistorySession};
use matrix_domain::{AccountId, RoomId, RoomScope, TimelineId};
use matrix_engine::{
    Receiver, RoomListEvent, RoomSyncStatus, Sender,
    auth::AccountSession,
    discovery::HomeserverUrl,
    history::{HistoryRequest, HistoryResult},
    persistence::AccountStore,
    room_sync::RoomListWorker,
    sdk::{
        Client, Room,
        config::SyncSettings,
        ruma::{
            api::client::room::create_room::v3::{Request as CreateRoom, RoomPreset},
            assign,
            events::{InitialStateEvent, room::encryption::RoomEncryptionEventContent, room::message::RoomMessageEventContent},
        },
    },
};
use std::{path::Path, time::Duration};

const PHRASE: &str = "disposable resume fixture phrase";

struct Worker {
    worker: RoomListWorker,
    events: Receiver<RoomListEvent>,
    requests: Sender<HistoryRequest>,
    results: Receiver<HistoryResult>,
}

/// What the app's frame loop does with the history of the open room.
struct View {
    history: HistorySession,
    messages: DemoHistory,
    pending: Option<HistoryRequest>,
}

impl View {
    fn shown(&self) -> Vec<String> {
        self.messages.events().iter().filter(|e| matches!(e.id.id, TimelineId::Server(_)) && e.text.starts_with("msg ")).map(|e| e.text.clone()).collect()
    }

    fn apply(&mut self, result: HistoryResult) {
        let live = self.history.is_live(&result.tag);
        let events = if live { self.history.apply_live(result) } else { self.history.apply(result) };
        if let Some(events) = events {
            if let Some(saved) = self.history.take_superseded() {
                self.messages.forget_server(&saved);
            }
            if live {
                self.messages.refresh_server(events);
            } else {
                self.messages.prepend_server(events);
            }
        }
    }

    /// Runs until `done` holds and the room has been quiet for two seconds.
    async fn run(&mut self, w: &mut Worker, scope: &RoomScope, done: impl Fn(&Self) -> bool) {
        let end = tokio::time::Instant::now() + Duration::from_secs(120);
        let mut quiet = tokio::time::Instant::now();
        loop {
            if self.pending.is_none() {
                self.pending = self.history.refresh();
            }
            if let Some(request) = self.pending.take() {
                w.requests.send(request).await.unwrap_or_else(|_| panic!("history worker gone"));
                quiet = tokio::time::Instant::now();
            }
            tokio::select! {
                result = w.results.recv() => {
                    self.apply(result.expect("history result"));
                    quiet = tokio::time::Instant::now();
                }
                event = w.events.recv() => match event.expect("room events") {
                    RoomListEvent::TimelineActivity(s) if s == *scope => self.history.activity(scope),
                    _ => {}
                },
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
            if done(self) && quiet.elapsed() > Duration::from_secs(2) {
                return;
            }
            assert!(tokio::time::Instant::now() < end, "timed out, shown: {:?}", self.shown());
        }
    }
}

async fn start(url: &str, password: &str, root: &Path, fresh: bool) -> Worker {
    let (url, password, root) = (url.to_owned(), password.to_owned(), root.to_owned());
    let (mut worker, mut events) = RoomListWorker::spawn(move || async move {
        let id = AccountId::new(1);
        let session: Result<AccountSession, _> = if fresh {
            AccountStore::create(&root, id).unwrap().password_login(HomeserverUrl::parse(&url).unwrap(), "@alice:matrix-desktop.test", &password, PHRASE).await
        } else {
            AccountStore::open(&root, id).unwrap().restore(PHRASE).await
        };
        session
    })
    .unwrap();
    tokio::time::timeout(Duration::from_secs(60), async {
        while !matches!(events.recv().await.expect("room events"), RoomListEvent::Status(RoomSyncStatus::Ready)) {}
    })
    .await
    .expect("ready");
    let (requests, results) = worker.take_history_route().unwrap();
    Worker { worker, events, requests, results }
}

async fn login(url: &str, user: &str, password: &str) -> Client {
    let client = Client::builder().homeserver_url(url).build().await.unwrap();
    client.matrix_auth().login_username(user, password).send().await.unwrap();
    client
}

async fn say(room: &Room, numbers: std::ops::Range<usize>) {
    for n in numbers {
        room.send(RoomMessageEventContent::text_plain(format!("msg {n:03}"))).await.unwrap();
    }
}

fn numbered(numbers: std::ops::Range<usize>) -> Vec<String> {
    numbers.map(|n| format!("msg {n:03}")).collect()
}

/// `missed` messages arrive while the app is away.
async fn back_from_background(encrypted: bool, missed: usize) {
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(std::env::var("RESUME_FIXTURE").expect("RESUME_FIXTURE")).unwrap()).unwrap();
    let url = config["url"].as_str().unwrap();
    let (alice_password, bob_password) = (config["alice"].as_str().unwrap(), config["bob"].as_str().unwrap());
    let dir = tempfile::tempdir().unwrap();
    // The store wants an existing owner-only directory, by its real path.
    let root = dir.path().canonicalize().unwrap().join("profile");
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(&root).unwrap();
    // Signed in before the room exists, so that encrypted messages are shared with the app's device.
    let mut w = start(url, alice_password, &root, true).await;

    let bob = login(url, "bob", bob_password).await;
    let alice = login(url, "alice", alice_password).await;
    let initial_state = if encrypted {
        vec![InitialStateEvent::with_empty_state_key(RoomEncryptionEventContent::with_recommended_defaults()).to_raw_any()]
    } else {
        Vec::new()
    };
    let room = bob
        .create_room(assign!(CreateRoom::new(), {
            preset: Some(RoomPreset::PrivateChat),
            invite: vec![alice.user_id().unwrap().to_owned()],
            initial_state,
        }))
        .await
        .unwrap();
    alice.join_room_by_id(room.room_id()).await.unwrap();
    bob.sync_once(SyncSettings::default().timeout(Duration::ZERO)).await.unwrap();
    say(&room, 0..60).await;

    // The app on screen: the room open and scrolled back several pages.
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(room.room_id().as_str()) };
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut history = HistorySession::new();
    let pending = history.select(Some(scope.clone()));
    let mut view = View { history, messages: DemoHistory::new(scope.clone(), 0), pending };
    view.run(&mut w, &scope, |v| v.shown().last().is_some_and(|t| t == "msg 059")).await;
    while view.shown().len() < 40 {
        let count = view.shown().len();
        view.pending = view.history.load_older();
        assert!(view.pending.is_some(), "older page before the background: {:?}", view.shown());
        view.run(&mut w, &scope, |v| v.shown().len() > count).await;
    }
    let before = view.shown();
    let first: usize = before[0][4..].parse().unwrap();
    assert_eq!(before, numbered(first..60), "on screen before the background");

    // Background: iOS ends the worker (client, store and lock dropped); messages keep coming.
    w.worker.shutdown().unwrap();
    say(&room, 60..60 + missed).await;

    // Foreground: a new worker on the same store; the window keeps its rows.
    let mut w = start(url, alice_password, &root, false).await;
    view.pending = view.history.reconnect(Some(scope.clone()));
    // The reader scrolls up as soon as the first read is back: the older page must answer, not fail.
    for _ in 0..2 {
        if let Some(request) = view.pending.take() {
            w.requests.send(request).await.unwrap_or_else(|_| panic!("history worker gone"));
            let result = w.results.recv().await.expect("history result");
            // Checked here: the next `load_older` turns a failed page back into a loading one.
            assert!(result.page.is_ok(), "right after the return: {:?}", result.page.as_ref().err());
            view.apply(result);
        }
        view.pending = view.history.load_older();
    }
    assert!(!view.history.older_failed(), "older page right after the return");
    let last = format!("msg {:03}", 59 + missed);
    view.run(&mut w, &scope, |v| v.shown().contains(&last)).await;
    // The older page asked right after the return may have added rows above `first`.
    let top: usize = view.shown()[0][4..].parse().unwrap();
    assert!(top <= first, "after the return: {:?}", view.shown());
    assert_eq!(view.shown(), numbered(top..60 + missed), "after the return");

    // Older history still loads, unless the first message is already on screen (Tuwunel may answer with all of them).
    if view.shown()[0] == "msg 000" {
        w.worker.shutdown().unwrap();
        return;
    }
    let count = view.shown().len();
    view.pending = view.history.load_older();
    assert!(view.pending.is_some(), "older page asked");
    view.run(&mut w, &scope, |v| v.shown().len() > count || v.history.older_failed()).await;
    assert!(!view.history.older_failed(), "older page after the return");
    let shown = view.shown();
    let older: usize = shown[0][4..].parse().unwrap();
    assert_eq!(shown, numbered(older..60 + missed), "after paging back");
    w.worker.shutdown().unwrap();
}

fn run(encrypted: bool, missed: usize) {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(back_from_background(encrypted, missed));
}

#[test]
#[ignore = "requires a disposable homeserver (RESUME_FIXTURE)"]
fn plain_room_few_messages_missed() {
    run(false, 3);
}

#[test]
#[ignore = "requires a disposable homeserver (RESUME_FIXTURE)"]
fn plain_room_limited_sync() {
    run(false, 70);
}

#[test]
#[ignore = "requires a disposable homeserver (RESUME_FIXTURE)"]
fn encrypted_room_few_messages_missed() {
    run(true, 3);
}

#[test]
#[ignore = "requires a disposable homeserver (RESUME_FIXTURE)"]
fn encrypted_room_limited_sync() {
    run(true, 70);
}
