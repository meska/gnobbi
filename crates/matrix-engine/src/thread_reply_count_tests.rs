/// The reply count under a thread root is right after a restart, with the thread never opened, and follows a new reply.
/// Setup: our own thread receipt creates the SDK's `ThreadInfo` at 0 before the replies are in the store.
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_thread_reply_count_after_restart() {
    std::thread::Builder::new().stack_size(512 << 20).spawn(thread_reply_count_after_restart_body).unwrap().join().unwrap();
}

/// Pages the room back from its newest rows until `root` shows, and returns its reply count.
/// A page is waited for until it arrives (no fixed second per page): a loaded host is slow, not wrong.
#[cfg(unix)]
async fn page_to_root(client: &matrix_sdk::Client, scope: &RoomScope, account: AccountId, root: &str) -> Option<u32> {
    use crate::{ViewRequests, room_sync::Timelines};
    let timelines = Timelines::default();
    let mut next = None;
    let mut seen = Vec::new();
    for _ in 0..16 {
        let (mut out, mut results) = crate::bounded(std::num::NonZeroUsize::new(4).unwrap());
        let mut views = ViewRequests::new();
        let request = crate::history::HistoryRequest { tag: views.start(scope.clone()).unwrap(), before: next.clone(), open: next.is_none(), until: None };
        assert!(crate::room_sync::serve_history(client, &timelines, account, request, &mut out).await);
        // `serve_history` has answered when it returns: what it sent is in the channel, nothing is waited for by the clock.
        // The first emission is the cache one (never the network), the last has the root's count read to its end.
        let (mut got, mut end, mut found) = (false, false, None);
        while let Ok(r) = results.try_recv() {
            match r.page {
                Ok(p) => {
                    got = true;
                    if let Some(e) = p.events.iter().find(|e| e.event_id.as_str() == root) {
                        found = Some(e.thread.as_ref().and_then(|t| t.num_replies));
                        continue;
                    }
                    seen.push(format!("{} rows, next {}", p.events.len(), p.next.is_some()));
                    end = p.next.is_none();
                    next = p.next.or(next);
                }
                Err(e) => seen.push(format!("page error {e:?}")),
            }
        }
        if let Some(n) = found {
            // The page reads the cache alone: a view that shows the root asks for its count.
            let room = client.get_room(&matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).unwrap()).unwrap();
            return crate::threads::count(&timelines, &room, &matrix_domain::EventId::new(root)).await.or(n);
        }
        // A failed page is asked again; the end of the room without the root is the only way out.
        if end && got {
            break;
        }
        if !got {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }
    panic!("root not reached: {seen:?}");
}

#[cfg(unix)]
fn thread_reply_count_after_restart_body() {
    use crate::{ViewRequests, persistence::AccountStore, room_sync::{RoomSync, Timelines}};
    const PASS: &str = "synthetic-passphrase-thread-summary-3";
    let config = fixture();
    let url = config["url"].as_str().unwrap().to_owned();
    let account = AccountId::new(98);
    let stores = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("thread-summary-def");
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&stores).unwrap();
    runtime().block_on(async {
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"invite":["@bob:matrix-desktop.test"]})).await["room_id"].as_str().unwrap().to_owned();
        room_request(&config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
        let put = |txn: String, body: String, thread: Option<String>| {
            let (config, room) = (config.clone(), room.clone());
            async move {
                let mut content = serde_json::json!({"msgtype":"m.text","body":body});
                if let Some(root) = thread {
                    content["m.relates_to"] = serde_json::json!({"rel_type":"m.thread","event_id":root,"is_falling_back":true,"m.in_reply_to":{"event_id":root}});
                }
                room_request(&config, "bob", reqwest::Method::PUT, &format!("rooms/{room}/send/m.room.message/{txn}"), content).await["event_id"].as_str().unwrap().to_owned()
            }
        };
        let root = put("X-root".into(), "root X".into(), None).await;
        let mut last_reply = String::new();
        for n in 1..=3 { last_reply = put(format!("X-r{n}"), format!("reply X{n}"), Some(root.clone())).await; }
        for n in 0..40 { put(format!("xfill{n}"), format!("filler {n}"), None).await; }
        let scope = RoomScope { account_id: account, room_id: RoomId::new(room.clone()) };
        // Run 1: sync only; our own thread receipt (from another device) makes the SDK create the thread record before its replies are known.
        let store = AccountStore::create(&stores, account).unwrap();
        let session = store.password_login_with_http(HomeserverUrl::parse(&url).unwrap(), "@alice:matrix-desktop.test",
            config["alice_password"].as_str().unwrap(), PASS, http(&config)).await.unwrap();
        let client = session.client.clone().unwrap();
        let mut sync = RoomSync::new(session);
        for _ in 0..2 { let _ = sync.sliding_round().await; }
        room_request(&config, "alice", reqwest::Method::POST, &format!("rooms/{room}/receipt/m.read/{last_reply}"), serde_json::json!({"thread_id": root})).await;
        for _ in 0..3 { let _ = sync.sliding_round().await; }
        drop(sync);
        drop(client);
        // Run 2: restart on the kept store, the room is opened and paged back to the root; the thread is never opened.
        let session = AccountStore::open(&stores, account).unwrap().restore_with_http(PASS, http(&config)).await.unwrap();
        let client2 = session.client.clone().unwrap();
        let mut again = RoomSync::new(session);
        for _ in 0..2 { let _ = again.sliding_round().await; }
        assert_eq!(page_to_root(&client2, &scope, account, &root).await, Some(3), "known summary: N after the restart, never a false 0");
        // A new reply, live: N+1.
        put("X-r4".into(), "reply X4".into(), Some(root.clone())).await;
        for _ in 0..3 { let _ = again.sliding_round().await; }
        assert_eq!(page_to_root(&client2, &scope, account, &root).await, Some(4), "a new reply counts");
    });
    std::fs::remove_dir_all(&stores).unwrap();
}

/// Replies that arrive while the client is closed: after the restart the count is the true N, with the thread never opened.
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_thread_reply_count_late_replies() {
    std::thread::Builder::new().stack_size(512 << 20).spawn(|| late_body(3, false)).unwrap().join().unwrap();
}

/// A thread of 110 replies born while the client is closed (more than the 3 pages read at the restart): the server's 110, at any read.
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_thread_reply_count_long_born_closed() {
    std::thread::Builder::new().stack_size(512 << 20).spawn(|| late_body(110, false)).unwrap().join().unwrap();
}

/// A long thread (80 replies) whose count the SDK does not know: the server's 80.
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_thread_reply_count_long_thread() {
    std::thread::Builder::new().stack_size(512 << 20).spawn(|| late_body(80, true)).unwrap().join().unwrap();
}

#[cfg(unix)]
fn late_body(replies: u32, long: bool) {
    use crate::{ViewRequests, persistence::AccountStore, room_sync::RoomSync};
    const PASS: &str = "synthetic-passphrase-thread-count-late";
    let config = fixture();
    let url = config["url"].as_str().unwrap().to_owned();
    let account = AccountId::new(if long { 96 } else if replies > 3 { 97 } else { 95 });
    let stores = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(if long { "thread-count-long" } else if replies > 3 { "thread-count-closed" } else { "thread-count-late" });
    use std::os::unix::fs::DirBuilderExt as _;
    let _ = std::fs::remove_dir_all(&stores);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&stores).unwrap();
    runtime().block_on(async {
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"invite":["@bob:matrix-desktop.test"]})).await["room_id"].as_str().unwrap().to_owned();
        room_request(&config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
        let put = |txn: String, body: String, thread: Option<String>| {
            let (config, room) = (config.clone(), room.clone());
            async move {
                let mut content = serde_json::json!({"msgtype":"m.text","body":body});
                if let Some(root) = thread {
                    content["m.relates_to"] = serde_json::json!({"rel_type":"m.thread","event_id":root,"is_falling_back":true,"m.in_reply_to":{"event_id":root}});
                }
                room_request(&config, "bob", reqwest::Method::PUT, &format!("rooms/{room}/send/m.room.message/{txn}"), content).await["event_id"].as_str().unwrap().to_owned()
            }
        };
        let thread = |root: String, from: u32| {
            let put = &put;
            async move {
                let mut last = String::new();
                for n in from..=replies {
                    last = put(format!("r{n}"), format!("reply {n}"), Some(root.clone())).await;
                }
                last
            }
        };
        let scope = RoomScope { account_id: account, room_id: RoomId::new(room.clone()) };
        put("hello".into(), "hello".into(), None).await;
        // Long: the thread exists before run 1 and our receipt in it comes first (the SDK knows no count). Late: the thread is born while closed.
        let (root, last) = if long {
            let root = put("root".into(), "root".into(), None).await;
            let last = thread(root.clone(), 1).await;
            for n in 0..30 {
                put(format!("fill{n}"), format!("filler {n}"), None).await;
            }
            (Some(root), last)
        } else {
            (None, String::new())
        };
        let store = AccountStore::create(&stores, account).unwrap();
        let session = store.password_login_with_http(HomeserverUrl::parse(&url).unwrap(), "@alice:matrix-desktop.test",
            config["alice_password"].as_str().unwrap(), PASS, http(&config)).await.unwrap();
        let client = session.client.clone().unwrap();
        let mut sync = RoomSync::new(session);
        for _ in 0..2 { let _ = sync.sliding_round().await; }
        // Late: the room is opened once before closing, as a user does. Long: it was never opened, its rows come at the restart.
        let vis = crate::receipts::ReadVisibility { window_focused: true, room_foreground: true, bottom_gap_px: 0.0, public_receipts: false };
        if !long {
            assert!(sync.open_history(ViewRequests::new().start(scope.clone()).unwrap(), vis).await.is_ok());
        }
        if let Some(root) = &root {
            room_request(&config, "alice", reqwest::Method::POST, &format!("rooms/{room}/receipt/m.read/{last}"), serde_json::json!({"thread_id": root})).await;
        }
        for _ in 0..3 { let _ = sync.sliding_round().await; }
        drop(sync);
        drop(client);
        let root = match root {
            Some(root) => root,
            None => {
                let root = put("root".into(), "root".into(), None).await;
                thread(root.clone(), 1).await;
                root
            }
        };
        let session = AccountStore::open(&stores, account).unwrap().restore_with_http(PASS, http(&config)).await.unwrap();
        let client2 = session.client.clone().unwrap();
        let mut again = RoomSync::new(session);
        for round in 0..4 {
            let _ = again.sliding_round().await;
            let n = page_to_root(&client2, &scope, account, &root).await;
            assert_eq!(n, Some(replies), "round {round}: the server's count, replies that came while closed included");
        }
    });
    std::fs::remove_dir_all(&stores).unwrap();
}

/// Scrolling back crosses a thread longer than many pages of hidden replies and reaches the first message:
/// no page fails, and none says "nothing older" before that message.
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_history_crosses_a_long_thread() {
    std::thread::Builder::new().stack_size(512 << 20).spawn(history_crosses_a_long_thread_body).unwrap().join().unwrap();
}

#[cfg(unix)]
fn history_crosses_a_long_thread_body() {
    use crate::{ViewRequests, room_sync::Timelines};
    /// More than the 10 pages one request reads at most.
    const REPLIES: u32 = 300;
    let config = fixture();
    let url = config["url"].as_str().unwrap().to_owned();
    let account = AccountId::new(94);
    runtime().block_on(async {
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"invite":["@bob:matrix-desktop.test"]})).await["room_id"].as_str().unwrap().to_owned();
        room_request(&config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
        let put = |txn: String, content: serde_json::Value| {
            let (config, room) = (config.clone(), room.clone());
            async move {
                room_request(&config, "bob", reqwest::Method::PUT, &format!("rooms/{room}/send/m.room.message/{txn}"), content).await["event_id"].as_str().unwrap().to_owned()
            }
        };
        let text = |body: String| serde_json::json!({"msgtype":"m.text","body":body});
        let hello = put("hello".into(), text("hello".into())).await;
        let root = put("root".into(), text("root".into())).await;
        for n in 1..=REPLIES {
            let mut content = text(format!("reply {n}"));
            content["m.relates_to"] = serde_json::json!({"rel_type":"m.thread","event_id":root,"is_falling_back":true,"m.in_reply_to":{"event_id":root}});
            put(format!("r{n}"), content).await;
        }
        for n in 0..30 {
            put(format!("fill{n}"), text(format!("filler {n}"))).await;
        }
        let scope = RoomScope { account_id: account, room_id: RoomId::new(room.clone()) };
        // Each round is a new device with nothing saved. A plain SDK client, not the app's: that one also pages rooms
        // in the background and, on a fast disk, loads the whole room before the first request.
        for round in 0..3 {
            let client = matrix_sdk::Client::builder().homeserver_url(&url).http_client(http(&config))
                .with_threading_support(matrix_sdk::ThreadingSupport::Enabled { with_subscriptions: true })
                .build().await.unwrap();
            client.matrix_auth().login_username("@alice:matrix-desktop.test", config["alice_password"].as_str().unwrap()).send().await.unwrap();
            client.sync_once(Default::default()).await.unwrap();
            let timelines = Timelines::default();
            // Kept alive: a dropped one cancels its requests.
            let mut views = ViewRequests::new();
            let (mut next, mut seen, mut found) = (None::<String>, Vec::new(), false);
            for _ in 0..16 {
                let (mut out, mut results) = crate::bounded(std::num::NonZeroUsize::new(4).unwrap());
                let request = crate::history::HistoryRequest { tag: views.start(scope.clone()).unwrap(), before: next.clone(), open: false, until: None };
                assert!(crate::room_sync::serve_history(&client, &timelines, account, request, &mut out).await);
                let mut end = false;
                while let Ok(r) = results.try_recv() {
                    let page = r.page.unwrap_or_else(|e| panic!("round {round}: page error {e:?} after {seen:?}"));
                    seen.push(format!("{} rows, next {}", page.events.len(), page.next.is_some()));
                    found |= page.events.iter().any(|e| e.event_id.as_str() == hello);
                    end = page.next.is_none();
                    next = page.next.or(next);
                }
                if end { break; }
            }
            assert!(found, "round {round}: the first message is not reached: {seen:?}");
        }
    });
}

fn count_key() -> (matrix_sdk::ruma::OwnedRoomId, matrix_sdk::ruma::OwnedEventId) {
    (matrix_sdk::ruma::RoomId::parse("!r:fixture.invalid").unwrap(), matrix_sdk::ruma::EventId::parse("$root:fixture.invalid").unwrap())
}

/// One request per root: none while in flight or while the answer is fresh, one more after a new reply or 10 minutes.
#[test]
fn thread_count_is_asked_once_until_it_changes() {
    let (counts, key, sig, now) = (crate::thread_counts::ThreadCounts::default(), count_key(), (0, None), std::time::Instant::now());
    let after = |secs| now + std::time::Duration::from_secs(secs);
    assert!(counts.claim(&key, &sig, now));
    assert!(!counts.claim(&key, &sig, now), "one request in flight");
    assert!(!counts.claim(&key, &(1, None), now), "one request in flight, whatever arrived meanwhile");
    assert_eq!(counts.cached(&key, &sig, now), None);
    counts.store(&key, Ok(Some(110)), now);
    assert_eq!(counts.cached(&key, &sig, after(599)), Some(110));
    assert!(!counts.claim(&key, &sig, after(599)));
    assert_eq!(counts.cached(&key, &(1, None), now), None, "a new reply drops the old number");
    assert_eq!(counts.cached(&key, &sig, after(600)), None);
    assert!(counts.claim(&key, &sig, after(600)));
    counts.store(&key, Ok(Some(111)), after(600));
    assert!(counts.claim(&key, &(1, None), after(601)));
}

/// A failing server is tried three times with a growing wait; an answer without a count is final. A new reply starts over.
#[test]
fn thread_count_failures_stop() {
    let (counts, key, sig, now) = (crate::thread_counts::ThreadCounts::default(), count_key(), (0, None), std::time::Instant::now());
    let after = |secs| now + std::time::Duration::from_secs(secs);
    for (at, wait) in [(0, 30), (30, 120), (150, 600)] {
        assert!(counts.claim(&key, &sig, after(at)), "at {at}");
        counts.store(&key, Err(()), after(at));
        assert!(!counts.claim(&key, &sig, after(at + wait - 1)), "too early after {at}");
    }
    assert!(!counts.claim(&key, &sig, after(100_000)), "three tries, then stop");
    for (replies, answer) in [(1, None), (2, Some(0))] {
        let sig = (replies, None);
        assert!(counts.claim(&key, &sig, now), "a new reply starts over");
        counts.store(&key, Ok(answer), now);
        assert!(!counts.claim(&key, &sig, after(100_000)), "no summary: not asked again");
        assert_eq!(counts.cached(&key, &sig, now), None);
    }
}

/// Asks the count as a view does, frame after frame, and checks that nothing goes on the wire.
#[cfg(unix)]
async fn assert_count_from_memory(relay: &CountingRelay, timelines: &crate::room_sync::Timelines, room: &matrix_sdk::Room, root: &matrix_domain::EventId, want: Option<u32>) {
    // What the SDK started on its own (after a sync) ends first.
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    let before = relay.total();
    for frame in 0..200 {
        assert_eq!(crate::threads::count(timelines, room, root).await, want, "frame {frame}");
    }
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert_eq!(relay.total() - before, 0, "bytes exchanged with the server while only drawing");
}

/// The count is asked to the server once: redrawing sends nothing, a live reply makes it one more.
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; run with tools/auth_smoke.py"]
fn disposable_thread_reply_count_live_without_new_requests() {
    std::thread::Builder::new().stack_size(512 << 20).spawn(|| count_requests_body(30)).unwrap().join().unwrap();
}

/// A root the server bundles no summary for: no number (never 0), and the server is not asked again.
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; run with tools/auth_smoke.py"]
fn disposable_thread_reply_count_without_summary() {
    std::thread::Builder::new().stack_size(512 << 20).spawn(|| count_requests_body(0)).unwrap().join().unwrap();
}

#[cfg(unix)]
fn count_requests_body(replies: u32) {
    use crate::{persistence::AccountStore, room_sync::RoomSync};
    const PASS: &str = "synthetic-passphrase-thread-count-requests";
    let config = fixture();
    let account = AccountId::new(93);
    let stores = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(format!("thread-count-requests-{replies}"));
    use std::os::unix::fs::DirBuilderExt as _;
    let _ = std::fs::remove_dir_all(&stores);
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&stores).unwrap();
    runtime().block_on(async {
        let relay = CountingRelay::start(config["url"].as_str().unwrap()).await;
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"invite":["@bob:matrix-desktop.test"]})).await["room_id"].as_str().unwrap().to_owned();
        room_request(&config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
        let put = |txn: String, thread: Option<String>| {
            let (config, room) = (config.clone(), room.clone());
            async move {
                let mut content = serde_json::json!({"msgtype":"m.text","body":txn});
                if let Some(root) = thread {
                    content["m.relates_to"] = serde_json::json!({"rel_type":"m.thread","event_id":root,"is_falling_back":true,"m.in_reply_to":{"event_id":root}});
                }
                room_request(&config, "bob", reqwest::Method::PUT, &format!("rooms/{room}/send/m.room.message/{txn}"), content).await["event_id"].as_str().unwrap().to_owned()
            }
        };
        let root = put("root".into(), None).await;
        for n in 1..=replies { put(format!("r{n}"), Some(root.clone())).await; }
        for n in 0..30 { put(format!("fill{n}"), None).await; }
        let store = AccountStore::create(&stores, account).unwrap();
        let session = store.password_login_with_http(HomeserverUrl::parse(&relay.url()).unwrap(), "@alice:matrix-desktop.test",
            config["alice_password"].as_str().unwrap(), PASS, http(&config)).await.unwrap();
        let mut sync = RoomSync::new(session);
        for _ in 0..3 { let _ = sync.sliding_round().await; }
        let (client, timelines) = sync.live_handles_for_test();
        let joined = client.get_room(&matrix_sdk::ruma::RoomId::parse(room.as_str()).unwrap()).unwrap();
        let id = matrix_domain::EventId::new(root.as_str());
        let want = (replies > 0).then_some(replies);
        let before = relay.total();
        assert_eq!(crate::threads::count(&timelines, &joined, &id).await, want);
        assert!(relay.total() > before, "control: the first ask reaches the server through the counted relay");
        assert_count_from_memory(&relay, &timelines, &joined, &id, want).await;
        if replies > 0 {
            put("live".into(), Some(root.clone())).await;
            for _ in 0..3 { let _ = sync.sliding_round().await; }
            assert_eq!(crate::threads::count(&timelines, &joined, &id).await, Some(replies + 1), "a live reply counts");
            assert_count_from_memory(&relay, &timelines, &joined, &id, Some(replies + 1)).await;
        }
    });
    std::fs::remove_dir_all(&stores).unwrap();
}
