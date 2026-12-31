/// Room-list badge `(unread, mentions)` with threads: unread replies and mentions of followed threads count,
/// reading `main` leaves them, reading a thread clears only that thread, nothing counts twice, a muted room
/// stays at zero, an unfollowed thread does not count, and a restart on the same store keeps the numbers.
/// Synthetic accounts on a disposable Synapse with thread subscriptions (MSC4306) enabled.
/// Run: `PROBE_CARGO='-p matrix-engine --features sdk --lib' PROBE_PASSENV=DISPOSABLE_THREAD_SUBS
/// DISPOSABLE_THREAD_SUBS=1 PROBE_TIMEOUT=600
/// PROBE_TEST=auth::auth_tests::disposable_thread_replies_count_in_the_room_badge python3 the timeline_probe script`
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_thread_replies_count_in_the_room_badge() {
    // The app's backend thread has this stack; a test thread's 2 MiB overflows in the thread's `Timeline`.
    std::thread::Builder::new().stack_size(256 << 20).spawn(thread_replies_count_in_the_room_badge).unwrap().join().unwrap();
}

#[cfg(unix)]
fn thread_replies_count_in_the_room_badge() {
    use crate::{RoomListDiff, persistence::AccountStore, room_sync::RoomSync};
    use std::collections::HashMap;
    use std::os::unix::fs::DirBuilderExt as _;
    const PASS: &str = "synthetic-passphrase-thread-badge-1";
    const ALICE: &str = "@alice:matrix-desktop.test";

    type Badges = HashMap<String, (u64, u64)>;
    /// At least two sync rounds (a number that is already right may still change), then up to 6 until `want`.
    async fn settle(sync: &mut RoomSync, seen: &mut Badges, room: &str, want: (u64, u64)) -> (u64, u64) {
        for round in 0..6 {
            for diff in sync.sliding_round().await.expect("SETUP: sync round") {
                if let RoomListDiff::Upsert(r) = diff {
                    seen.insert(r.scope.room_id.as_str().to_owned(), (r.unread, r.info.mentions));
                }
            }
            if round > 0 && seen.get(room) == Some(&want) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        *seen.get(room).expect("SETUP: the room is in the list")
    }

    let config = fixture();
    let url = config["url"].as_str().unwrap().to_owned();
    let account = AccountId::new(96);
    let stores = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("thread-badge");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&stores).unwrap();
    runtime().block_on(async {
        let new_room = async || {
            let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
                serde_json::json!({"invite":["@bob:matrix-desktop.test"], "preset":"private_chat"})).await["room_id"]
                .as_str().unwrap().to_owned();
            room_request(&config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
            room
        };
        let (room, muted) = (new_room().await, new_room().await);
        // `root`: thread root (none = main timeline); `mention`: names alice.
        let send = async |actor: &str, room: &str, body: &str, root: Option<&matrix_domain::EventId>, mention: bool| {
            let mut content = serde_json::json!({"msgtype":"m.text","body":body});
            if let Some(root) = root {
                content["m.relates_to"] = serde_json::json!({"rel_type":"m.thread","event_id":root.as_str(),
                    "is_falling_back":true,"m.in_reply_to":{"event_id":root.as_str()}});
            }
            if mention {
                content["m.mentions"] = serde_json::json!({"user_ids":[ALICE]});
            }
            matrix_domain::EventId::new(room_request(&config, actor, reqwest::Method::PUT,
                &format!("rooms/{room}/send/m.room.message/{body}"), content).await["event_id"].as_str().unwrap().to_owned())
        };

        let store = AccountStore::create(&stores, account).unwrap();
        let session = store
            .password_login_with_http(HomeserverUrl::parse(&url).unwrap(), ALICE,
                config["alice_password"].as_str().unwrap(), PASS, http(&config))
            .await
            .expect("SETUP: login");
        let client = session.client.clone().unwrap();
        assert!(client.enabled_thread_subscriptions().await.unwrap(),
            "SETUP: the server has no thread subscriptions (run with DISPOSABLE_THREAD_SUBS=1)");
        let mut sync = RoomSync::new(session);
        let mut seen = Badges::new();
        let mut steps: Vec<(&str, (u64, u64), (u64, u64))> = Vec::new();
        macro_rules! step {
            ($name:literal, $room:expr, $want:expr) => {{
                let got = settle(&mut sync, &mut seen, $room, $want).await;
                eprintln!("STEP {} got={got:?} want={:?}", $name, $want);
                steps.push(($name, got, $want));
            }};
        }
        let scope = RoomScope { account_id: account, room_id: RoomId::new(room.clone()) };
        // The open room's thread list, as the app follows it.
        type Lists = tokio::sync::mpsc::UnboundedReceiver<crate::operations::OperationResult>;
        let watch_threads = |sync: &RoomSync| -> (crate::pinned::Following, Lists) {
            let (out, lists) = tokio::sync::mpsc::unbounded_channel();
            (crate::thread_watch::follow(sync.live_handles_for_test().0, account, scope.clone(), out), lists)
        };
        /// Syncs until the watch publishes a list with these `(unread, mentioned)`, and returns it.
        async fn listed(sync: &mut RoomSync, lists: &mut tokio::sync::mpsc::UnboundedReceiver<crate::operations::OperationResult>, last: &mut crate::thread_watch::ThreadList, want: (u32, u32)) -> crate::thread_watch::ThreadList {
            for _ in 0..30 {
                let _ = sync.sliding_round().await;
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                while let Ok(crate::operations::OperationResult::ThreadList { list, .. }) = lists.try_recv() {
                    *last = list;
                }
                if (last.unread, last.mentioned) == want {
                    break;
                }
            }
            eprintln!("THREADS want={want:?} got={last:?}");
            assert_eq!((last.unread, last.mentioned), want, "threads (unread, mentioned)");
            last.clone()
        }
        /// `(root, unread, mention)` in list order.
        fn flags(list: &crate::thread_watch::ThreadList) -> Vec<(&str, bool, bool)> {
            list.threads.iter().map(|t| (t.root.as_str(), t.unread, t.mention)).collect()
        }
        macro_rules! follow {
            ($root:expr, $on:expr) => {{
                let got = crate::threads::follow(&client, account, &scope, $root, Some($on)).await;
                assert_eq!(got, Some($on), "SETUP: thread subscription of {}", $root.as_str());
            }};
        }
        // Opening the room as the app does: `operations::mark_room` with `main_only`.
        macro_rules! read_main {
            () => {{
                let (client, timelines) = sync.live_handles_for_test();
                crate::operations::mark_room(&client, &timelines, account, &scope, true, false, true)
                    .await
                    .expect("SETUP: main read");
            }};
        }
        /// The replies reached the client (so a zero badge is not a delivery problem), then the thread is read.
        macro_rules! read_thread {
            ($root:expr, $replies:expr) => {{
                let mut got = 0;
                for _ in 0..10 {
                    got = sync.open_thread(&scope, $root, 25).await.map_or(0, |p| p.replies.len());
                    if got >= $replies {
                        break;
                    }
                    let _ = sync.sliding_round().await;
                }
                assert_eq!(got, $replies, "SETUP: thread replies on the client");
                sync.mark_thread_read(&scope, $root, false).await.expect("SETUP: thread read");
            }};
        }

        let root = send("alice", &room, "root", None, false).await;
        let quiet = send("alice", &room, "quiet-root", None, false).await;
        settle(&mut sync, &mut seen, &room, (0, 0)).await; // the client must know the room
        follow!(&root, true);
        follow!(&quiet, true); // unsubscribing needs a subscription
        follow!(&quiet, false);
        settle(&mut sync, &mut seen, &room, (0, 0)).await;

        // Control: the pipeline counts a main message, today too.
        send("bob", &room, "control", None, false).await;
        let got = settle(&mut sync, &mut seen, &room, (1, 0)).await;
        assert_eq!(got, (1, 0), "SETUP: a main message must count");
        read_main!();
        step!("control_read", &room, (0, 0));

        let (watch, mut lists) = watch_threads(&sync);
        let mut list = crate::thread_watch::ThreadList::default();
        let reply_one = send("bob", &room, "reply-one", Some(&root), false).await;
        send("bob", &room, "reply-mention", Some(&root), true).await;
        step!("thread_reply_and_mention", &room, (2, 1));
        read_main!();
        step!("main_read_keeps_threads", &room, (2, 1));

        // A main message that becomes a thread root: the root counts once, its reply once.
        let other = send("bob", &room, "other-root", None, false).await;
        follow!(&other, true);
        send("bob", &room, "other-reply", Some(&other), false).await;
        step!("main_plus_threads_no_double", &room, (4, 1));
        read_main!();
        step!("main_read_again", &room, (3, 1));

        send("bob", &room, "quiet-reply", Some(&quiet), false).await;
        step!("unfollowed_thread_not_counted", &room, (3, 1));
        follow!(&quiet, true);
        step!("followed_again_counts", &room, (4, 1));
        follow!(&quiet, false);
        step!("unfollowed_again", &room, (3, 1));
        let now = listed(&mut sync, &mut lists, &mut list, (2, 1)).await;
        assert!(!now.failed);
        assert_eq!(flags(&now), [(quiet.as_str(), false, false), (other.as_str(), true, false), (root.as_str(), true, true)], "newest activity first");
        let top = &now.threads[2];
        assert_eq!((top.root_body.as_deref(), top.latest_body.as_deref(), top.latest_sender.as_deref()), (Some("root"), Some("reply-mention"), Some("@bob:matrix-desktop.test")));
        assert!(top.latest_ts_ms > 0);

        // Muted room: main, thread reply and thread mention stay at zero.
        client.notification_settings().await
            .set_room_notification_mode(&matrix_sdk::ruma::RoomId::parse(&muted).unwrap(),
                matrix_sdk::notification_settings::RoomNotificationMode::Mute)
            .await
            .expect("SETUP: mute");
        settle(&mut sync, &mut seen, &muted, (0, 0)).await;
        let muted_root = send("bob", &muted, "muted-root", None, false).await;
        send("bob", &muted, "muted-reply", Some(&muted_root), false).await;
        send("bob", &muted, "muted-mention", Some(&muted_root), true).await;
        step!("muted_room", &muted, (0, 0));

        // Restart on the same store, with one reply sent while the client is closed.
        drop(watch);
        drop(lists);
        drop(sync);
        drop(client);
        send("bob", &room, "while-closed", Some(&root), false).await;
        let session = AccountStore::open(&stores, account)
            .unwrap()
            .restore_with_http(PASS, http(&config))
            .await
            .expect("SETUP: restore");
        sync = RoomSync::new(session);
        seen = Badges::new();
        step!("after_restart", &room, (4, 1));

        let (watch, mut lists) = watch_threads(&sync);
        list = Default::default();
        listed(&mut sync, &mut lists, &mut list, (2, 1)).await;
        let page = sync.open_thread(&scope, &root, 25).await.expect("SETUP: thread page");
        assert_eq!(page.first_unread.as_ref(), Some(&reply_one), "opens on the oldest unread reply");

        read_thread!(&root, 3);
        step!("thread_read_clears_only_that_thread", &room, (1, 0));
        let now = listed(&mut sync, &mut lists, &mut list, (1, 0)).await;
        assert_eq!(now.threads.iter().find(|t| t.root == root).map(|t| t.unread), Some(false), "read threads stay listed");
        read_thread!(&other, 1);
        step!("all_threads_read", &room, (0, 0));

        drop(watch);
        drop(lists);
        drop(sync);
        let session = AccountStore::open(&stores, account)
            .unwrap()
            .restore_with_http(PASS, http(&config))
            .await
            .expect("SETUP: second restore");
        sync = RoomSync::new(session);
        seen = Badges::new();
        step!("read_stays_after_restart", &room, (0, 0));

        // «Mark as read» on the room (not just opening it) reads the threads too.
        let (watch, mut lists) = watch_threads(&sync);
        list = Default::default();
        listed(&mut sync, &mut lists, &mut list, (0, 0)).await;
        let after_all = send("bob", &room, "after-all", Some(&root), false).await;
        step!("new_reply_counts", &room, (1, 0));
        // The watch is live: the reply moves its thread to the top.
        let now = listed(&mut sync, &mut lists, &mut list, (1, 0)).await;
        assert_eq!(flags(&now)[0], (root.as_str(), true, false));
        assert_eq!(now.threads[0].latest_body.as_deref(), Some("after-all"));
        let page = sync.open_thread(&scope, &root, 25).await.expect("SETUP: thread page");
        assert_eq!(page.first_unread.as_ref(), Some(&after_all), "only what arrived since the last read");
        drop(watch);
        let (client, timelines) = sync.live_handles_for_test();
        crate::operations::mark_room(&client, &timelines, account, &scope, true, false, false)
            .await
            .expect("SETUP: mark as read");
        step!("mark_as_read_reads_threads", &room, (0, 0));

        // Several unread replies (one delivery skips the others), only the main chat read, one more reply: the
        // badge goes up by one. A thread never opened: an open one keeps its whole cache.
        let tail = send("alice", &room, "tail-root", None, false).await;
        let (client, _timelines) = sync.live_handles_for_test();
        let followed = crate::threads::follow(&client, account, &scope, &tail, Some(true)).await;
        assert_eq!(followed, Some(true), "SETUP: thread subscription");
        settle(&mut sync, &mut seen, &room, (0, 0)).await;
        for body in ["tail-one", "tail-two", "tail-three"] {
            send("bob", &room, body, Some(&tail), false).await;
        }
        step!("tail_replies", &room, (3, 0));
        read_main!();
        step!("tail_main_read", &room, (3, 0));
        send("bob", &room, "tail-four", Some(&tail), false).await;
        step!("tail_new_reply_after_main_read", &room, (4, 0));

        let wrong: Vec<_> = steps.iter().filter(|(_, got, want)| got != want).collect();
        assert!(wrong.is_empty(), "BADGE (unread, mentions) wrong, as (step, got, want): {wrong:?}");
    });
    std::fs::remove_dir_all(&stores).unwrap();
}
