/// Thread replies the sync does not deliver (the room list carries one event per room) still count in the
/// badge: mention buried under main messages while the client is closed, replies in several threads between two
/// rounds, 120 threads replied to while the sync runs. Then, after a restart, the stored list makes no request:
/// with the server paused it arrives as fast as with it up, with the same numbers.
/// Synthetic accounts on a disposable Synapse with thread subscriptions (MSC4306) enabled.
/// Run: as `disposable_thread_replies_count_in_the_room_badge`, with this test name.
#[test]
#[cfg(unix)]
#[ignore = "requires disposable homeserver; needs the external test harness (not in this repo)"]
fn disposable_thread_replies_the_sync_skips_count_in_the_room_badge() {
    std::thread::Builder::new().stack_size(256 << 20).spawn(thread_replies_the_sync_skips_count).unwrap().join().unwrap();
}

#[cfg(unix)]
fn thread_replies_the_sync_skips_count() {
    use crate::{RoomListDiff, persistence::AccountStore, room_sync::RoomSync};
    use std::collections::HashMap;
    use std::os::unix::fs::DirBuilderExt as _;
    const PASS: &str = "synthetic-passphrase-thread-badge-2";
    const ALICE: &str = "@alice:matrix-desktop.test";
    const MANY: usize = 120;
    type Badges = HashMap<String, (u64, u64)>;
    fn fold(seen: &mut Badges, diffs: Vec<RoomListDiff>) {
        for diff in diffs {
            if let RoomListDiff::Upsert(r) = diff {
                seen.insert(r.scope.room_id.as_str().to_owned(), (r.unread, r.info.mentions));
            }
        }
    }
    /// At least two sync rounds, then up to 10 until `want`.
    async fn settle(sync: &mut RoomSync, seen: &mut Badges, room: &str, want: (u64, u64)) -> (u64, u64) {
        for round in 0..10 {
            fold(seen, sync.sliding_round().await.expect("SETUP: sync round"));
            if round > 0 && seen.get(room) == Some(&want) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        *seen.get(room).expect("SETUP: the room is in the list")
    }

    let config = fixture();
    let url = config["url"].as_str().unwrap().to_owned();
    let account = AccountId::new(97);
    let stores = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("thread-missed");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&stores).unwrap();
    runtime().block_on(async {
        let new_room = async || {
            let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom",
                serde_json::json!({"invite":["@bob:matrix-desktop.test"], "preset":"private_chat"})).await["room_id"]
                .as_str().unwrap().to_owned();
            room_request(&config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
            room
        };
        let (buried, several, many) = (new_room().await, new_room().await, new_room().await);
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

        let root = send("alice", &buried, "buried-root", None, false).await;
        let mut roots = Vec::new();
        for i in 0..5 {
            roots.push(send("alice", &several, &format!("several-root{i}"), None, false).await);
        }
        let mut many_roots = Vec::new();
        for i in 0..MANY {
            many_roots.push(send("alice", &many, &format!("many-root{i}"), None, false).await);
        }
        settle(&mut sync, &mut seen, &buried, (0, 0)).await; // the client must know the rooms
        for (room, root) in [(&buried, &root)].into_iter().chain(roots.iter().map(|r| (&several, r))) {
            let scope = RoomScope { account_id: account, room_id: RoomId::new(room.clone()) };
            let got = crate::threads::follow(&client, account, &scope, root, Some(true)).await;
            assert_eq!(got, Some(true), "SETUP: thread subscription");
        }
        settle(&mut sync, &mut seen, &several, (0, 0)).await;

        // Five followed threads, seven replies between two rounds: the sync delivers only the last one.
        for (i, root) in roots.iter().enumerate() {
            send("bob", &several, &format!("several-reply{i}"), Some(root), i == 0).await;
        }
        send("bob", &several, "several-reply5", Some(&roots[0]), false).await;
        send("bob", &several, "several-reply6", Some(&roots[0]), false).await;
        step!("replies_in_several_threads", &several, (7, 1));

        // Closed client: a mention in a followed thread, then two main messages.
        drop(sync);
        drop(client);
        send("bob", &buried, "buried-mention", Some(&root), true).await;
        send("bob", &buried, "buried-main1", None, false).await;
        send("bob", &buried, "buried-main2", None, false).await;
        let session = AccountStore::open(&stores, account).unwrap().restore_with_http(PASS, http(&config)).await.expect("SETUP: restore");
        sync = RoomSync::new(session);
        seen = Badges::new();
        step!("mention_buried_while_closed", &buried, (3, 1));

        // Sync running: one mention in each of 120 threads.
        let live = async {
            for (i, root) in many_roots.iter().enumerate() {
                send("bob", &many, &format!("many-reply{i}"), Some(root), true).await;
                tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            }
        };
        fold(&mut seen, sync.sliding_round_after(live).await.expect("SETUP: live round"));
        step!("mentions_in_120_threads", &many, (MANY as u64, MANY as u64));
        let start = std::time::Instant::now();
        sync.summarize().await.expect("SETUP: summaries");
        eprintln!("STEP summaries of the three rooms, nothing changed: {:?}", start.elapsed());

        drop(sync);
        let session = AccountStore::open(&stores, account).unwrap().restore_with_http(PASS, http(&config)).await.expect("SETUP: second restore");
        sync = RoomSync::new(session);
        let mut stored = Badges::new();
        {
            // The first list of this start, with the server not answering.
            let _paused = PausedServer::new(&config);
            let start = std::time::Instant::now();
            fold(&mut stored, sync.saved_batch().await.expect("SETUP: saved batch, server paused"));
            let paused = start.elapsed();
            eprintln!("STEP first saved_batch, server paused: {paused:?}");
            assert!(paused < std::time::Duration::from_millis(1500), "the stored list waited for the server: {paused:?}");
        }
        let start = std::time::Instant::now();
        sync.saved_batch().await.expect("SETUP: saved batch");
        eprintln!("STEP second saved_batch: {:?}", start.elapsed());
        for (name, room, want) in [("stored_many", &many, (MANY as u64, MANY as u64)), ("stored_several", &several, (7, 1))] {
            let got = stored.get(room.as_str()).copied().unwrap_or_default();
            eprintln!("STEP {name} got={got:?} want={want:?}");
            steps.push((name, got, want));
        }

        let wrong: Vec<_> = steps.iter().filter(|(_, got, want)| got != want).collect();
        assert!(wrong.is_empty(), "BADGE (unread, mentions) wrong, as (step, got, want): {wrong:?}");
    });
    std::fs::remove_dir_all(&stores).unwrap();
}
