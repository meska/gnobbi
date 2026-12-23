/// The reply count under a thread root is right after a restart, with the thread never opened, and follows a new reply.
/// Setup: our own thread receipt creates the SDK's `ThreadInfo` at 0 before the replies are in the store.
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_thread_reply_count_after_restart() {
    std::thread::Builder::new().stack_size(512 << 20).spawn(thread_reply_count_after_restart_body).unwrap().join().unwrap();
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
        let room_id = matrix_sdk::ruma::RoomId::parse(&room).unwrap();
        let root_id = matrix_sdk::ruma::EventId::parse(&root).unwrap();
        let roots = std::collections::BTreeMap::from([("X", root.clone())]);
        let page_to_root = |client: matrix_sdk::Client| {
            let (scope, roots) = (scope.clone(), roots.clone());
            async move {
                let timelines = Timelines::default();
                let mut next = None;
                for step in 0..8 {
                    let (mut out, mut results) = crate::bounded(std::num::NonZeroUsize::new(4).unwrap());
                    let mut views = ViewRequests::new();
                    let request = crate::history::HistoryRequest { tag: views.start(scope.clone()).unwrap(), before: next.clone(), open: next.is_none(), until: None };
                    assert!(crate::room_sync::serve_history(&client, &timelines, account, request, &mut out).await);
                    while let Ok(Some(r)) = tokio::time::timeout(std::time::Duration::from_secs(if next.is_none() { 8 } else { 1 }), results.recv()).await {
                        if let Ok(p) = r.page {
                            if let Some(e) = p.events.iter().find(|e| e.event_id.as_str() == roots["X"]) {
                                return e.thread.as_ref().and_then(|t| t.num_replies);
                            }
                            if next.is_some() || p.next.is_some() { next = p.next.clone(); }
                        }
                    }
                    if next.is_none() { break; }
                }
                panic!("root not reached");
            }
        };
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
        assert_eq!(page_to_root(client2.clone()).await, Some(3), "known summary: N after the restart, never a false 0");
        // A new reply, live: N+1.
        put("X-r4".into(), "reply X4".into(), Some(root.clone())).await;
        for _ in 0..3 { let _ = again.sliding_round().await; }
        assert_eq!(page_to_root(client2.clone()).await, Some(4), "a new reply counts");
    });
    std::fs::remove_dir_all(&stores).unwrap();
}
