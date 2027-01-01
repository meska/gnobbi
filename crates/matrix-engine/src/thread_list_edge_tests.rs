/// Edge cases of the open room's thread list on a disposable Synapse with thread subscriptions: a root far
/// older than the loaded messages, a long preview, an attachment, a mention, then a deleted root and reply.
/// Run as `disposable_thread_replies_count_in_the_room_badge`, with `PROBE_TEST=auth::auth_tests::disposable_thread_list_edge_cases`.
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_thread_list_edge_cases() {
    std::thread::Builder::new().stack_size(256 << 20).spawn(thread_list_edge_cases).unwrap().join().unwrap();
}

#[cfg(unix)]
fn thread_list_edge_cases() {
    use crate::{operations::OperationResult, persistence::AccountStore, room_sync::RoomSync, thread_watch::ThreadList};
    use std::os::unix::fs::DirBuilderExt as _;
    const PASS: &str = "synthetic-passphrase-thread-list-1";
    const ALICE: &str = "@alice:matrix-desktop.test";

    type Lists = tokio::sync::mpsc::UnboundedReceiver<OperationResult>;
    /// Syncs until the watch publishes a list that satisfies `ok`, or gives up and returns the last one.
    async fn until(sync: &mut RoomSync, lists: &mut Lists, last: &mut ThreadList, ok: impl Fn(&ThreadList) -> bool) -> bool {
        for _ in 0..30 {
            let _ = sync.sliding_round().await;
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            while let Ok(OperationResult::ThreadList { list, .. }) = lists.try_recv() {
                *last = list;
            }
            if ok(last) {
                return true;
            }
        }
        false
    }

    let config = fixture();
    let url = config["url"].as_str().unwrap().to_owned();
    let account = AccountId::new(97);
    let stores = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("thread-list-edges");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&stores).unwrap();
    runtime().block_on(async {
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
            serde_json::json!({"invite":["@bob:matrix-desktop.test"], "preset":"private_chat"})).await["room_id"]
            .as_str().unwrap().to_owned();
        room_request(&config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
        let room_id = room.as_str();
        let put = async |actor: &str, kind: &str, txn: &str, content: serde_json::Value| {
            matrix_domain::EventId::new(room_request(&config, actor, reqwest::Method::PUT,
                &format!("rooms/{room_id}/{kind}/{txn}"), content).await["event_id"].as_str().unwrap().to_owned())
        };
        let text = async |txn: &str, body: &str, root: Option<&matrix_domain::EventId>| {
            let mut content = serde_json::json!({"msgtype":"m.text","body":body});
            if let Some(root) = root {
                content["m.relates_to"] = serde_json::json!({"rel_type":"m.thread","event_id":root.as_str(),
                    "is_falling_back":true,"m.in_reply_to":{"event_id":root.as_str()}});
            }
            put("bob", "send/m.room.message", txn, content).await
        };

        let store = AccountStore::create(&stores, account).unwrap();
        let session = store
            .password_login_with_http(HomeserverUrl::parse(&url).unwrap(), ALICE,
                config["alice_password"].as_str().unwrap(), PASS, http(&config))
            .await
            .expect("SETUP: login");
        let client = session.client.clone().unwrap();
        let mut sync = RoomSync::new(session);
        let scope = RoomScope { account_id: account, room_id: RoomId::new(room.clone()) };

        let old = text("old-root", "old-root", None).await;
        let gone = text("gone-root", "secret-root", None).await;
        let file = text("file-root", "file-root", None).await;
        for _ in 0..3 {
            let _ = sync.sliding_round().await;
        }
        for root in [&old, &gone, &file] {
            assert_eq!(crate::threads::follow(&client, account, &scope, root, Some(true)).await, Some(true), "SETUP: subscription");
        }
        for i in 0..80 {
            text(&format!("filler-{i}"), "filler", None).await;
        }
        for _ in 0..2 {
            let _ = sync.sliding_round().await;
        }

        let (out, mut lists) = tokio::sync::mpsc::unbounded_channel();
        let _watch = crate::thread_watch::follow(sync.live_handles_for_test().0, account, scope.clone(), out);
        let mut list = ThreadList::default();
        assert!(until(&mut sync, &mut lists, &mut list, |l| !l.failed && l.unread == 0).await, "no threads yet: {list:?}");
        assert!(list.threads.is_empty(), "no threads: {list:?}");

        let long = "lungo ".repeat(700);
        // Replies in a row, no sync in between: the room list skips all but one per delivery.
        let first = text("o1", "o1", Some(&old)).await;
        let second = text("o2", "o2", Some(&old)).await;
        let third = text("o3", &long, Some(&old)).await;
        let secret = text("g1", "secret-reply", Some(&gone)).await;
        put("bob", "send/m.room.message", "f1", serde_json::json!({"msgtype":"m.image","body":"vacanze.jpg",
            "url":"mxc://matrix-desktop.test/none","m.mentions":{"user_ids":[ALICE]},
            "m.relates_to":{"rel_type":"m.thread","event_id":file.as_str(),"is_falling_back":true,"m.in_reply_to":{"event_id":file.as_str()}}})).await;
        assert!(until(&mut sync, &mut lists, &mut list, |l| (l.unread, l.mentioned) == (3, 1) && l.threads.len() == 3).await, "three unread, one mention: {list:?}");
        let row = |l: &ThreadList, root: &matrix_domain::EventId| l.threads.iter().find(|t| t.root == *root).cloned().expect("listed");
        assert_eq!(list.threads[0].root, file, "newest activity first");
        assert_eq!((row(&list, &file).latest_body.as_deref(), row(&list, &file).mention), (Some("vacanze.jpg"), true));
        assert_eq!(row(&list, &old).root_body.as_deref(), Some("old-root"), "a root far back is still shown");
        assert_eq!(row(&list, &old).latest_body.as_deref(), Some(long.as_str()));

        let page = sync.open_thread(&scope, &old, 25).await.expect("SETUP: thread page");
        let held: Vec<_> = page.replies.iter().map(|r| r.event_id.clone()).collect();
        eprintln!("OLD root={} replies={held:?} first_unread={:?}", page.root.is_some(), page.first_unread);
        assert!(page.root.is_some(), "the panel has the old root");
        assert!(held.contains(&second) && held.contains(&third));
        assert_eq!(page.first_unread.as_ref(), Some(&first), "opens on the oldest unread reply");

        // The sender deletes the root and the only reply of one thread.
        for (txn, id) in [("redact-root", &gone), ("redact-reply", &secret)] {
            put("bob", &format!("redact/{}", id.as_str()), txn, serde_json::json!({})).await;
        }
        let shown = |l: &ThreadList| l.threads.iter().any(|t| t.root_body.as_deref() == Some("secret-root") || t.latest_body.as_deref() == Some("secret-reply"));
        let cleared = until(&mut sync, &mut lists, &mut list, |l| !shown(l)).await;
        eprintln!("REDACTED cleared={cleared} unread={} row={:?}", list.unread, list.threads.iter().find(|t| t.root == gone));
        assert!(cleared, "deleted text is still in the list: {:?}", list.threads.iter().find(|t| t.root == gone));

        // The counter and the rows must agree once settled: a counted thread the list does not show is unreachable.
        let _ = until(&mut sync, &mut lists, &mut list, |_| false).await;
        let rows = list.threads.iter().filter(|t| t.unread).count() as u32;
        eprintln!("AFTER-REDACT badge={} unread_rows={rows} gone_listed={}", list.unread, list.threads.iter().any(|t| t.root == gone));
        let room_threads = sync.thread_index.unread(&client.get_room(&matrix_sdk::ruma::RoomId::parse(room_id).unwrap()).unwrap(), false).await.0;
        eprintln!("ROOM-BADGE threads={room_threads}");
        // One reply each in the two threads left with something unread, three in the old one.
        let phantom = list.unread != rows || room_threads != 4;

        // Same in a thread already read: no counter moves with this deletion.
        room_request(&config, "alice", reqwest::Method::POST, &format!("rooms/{room_id}/receipt/m.read/{}", third.as_str()),
            serde_json::json!({"thread_id": old.as_str()})).await;
        let before = list.unread;
        assert!(until(&mut sync, &mut lists, &mut list, |l| l.unread == before - 1).await, "read thread leaves the count: {list:?}");
        put("bob", &format!("redact/{}", third.as_str()), "redact-read", serde_json::json!({})).await;
        let cleared = until(&mut sync, &mut lists, &mut list, |l| !l.threads.iter().any(|t| t.latest_body.as_deref() == Some(long.as_str()))).await;
        eprintln!("REDACTED-READ cleared={cleared}");
        assert!(cleared, "a deleted reply is still the preview of a read thread");
        assert!(!phantom, "the badge counts a thread the list does not show");
    });
    std::fs::remove_dir_all(&stores).unwrap();
}
