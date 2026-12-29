//! Call signalling against a disposable MatrixRTC server: sign in, sync like the app, join the
//! call and print what the media layer would get (never a token or a key).
//!
//! CALL_CREDS=<creds.json> CALL_USER=alice CALL_SECONDS=60 [CALL_SFU=1] [CALL_PLAIN=1] \
//!   cargo test -p matrix-engine --features sdk --test call_live -- --ignored --nocapture

#![recursion_limit = "512"]
use std::{sync::Arc, time::Duration};

use matrix_engine::room_sync::rows_for_test;
use matrix_engine::sdk::{self as matrix_sdk, Client, ruma::RoomId, sliding_sync::Version};
use matrix_engine::sdk_ui::sync_service::SyncService;
use matrix_engine::sdk_ui::timeline::{RoomExt, Timeline};

#[tokio::test]
#[ignore = "needs a MatrixRTC server"]
async fn call_live() {
    tracing_subscriber::fmt()
        .with_env_filter("matrix_engine=info,matrix_sdk_base::sticky=debug")
        .init();
    let env = |name: &str| std::env::var(name).ok();
    let creds = std::fs::read_to_string(env("CALL_CREDS").expect("CALL_CREDS")).unwrap();
    let creds: serde_json::Value = serde_json::from_str(&creds).unwrap();
    let user = env("CALL_USER").unwrap_or_else(|| "alice".into());
    let seconds: u64 = env("CALL_SECONDS")
        .and_then(|s| s.parse().ok())
        .unwrap_or(60);

    let client = Client::builder()
        .homeserver_url(creds["homeserver_url"].as_str().unwrap())
        .disable_well_known_lookup(true)
        .build()
        .await
        .unwrap();
    client.set_sliding_sync_version(Version::Unstable);
    let password = creds["users"][&user]["password"].as_str().unwrap();
    client
        .matrix_auth()
        .login_username(&user, password)
        .send()
        .await
        .unwrap();
    println!(
        "signed in as {} device {}",
        client.user_id().unwrap(),
        client.device_id().unwrap()
    );

    let sync = SyncService::builder(client.clone()).build().await.unwrap();
    sync.start().await;
    let room_id = RoomId::parse(creds["room_id"].as_str().unwrap()).unwrap();
    let room = loop {
        if let Some(room) = client.get_room(&room_id)
            && room
                .latest_encryption_state()
                .await
                .is_ok_and(|s| s.is_encrypted())
        {
            break room;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    println!("sync running, room loaded");
    if env("CALL_PLAIN").is_some() {
        println!(
            "join: {:?}",
            matrix_engine::call::join(room).await.map(|_| ())
        );
        return;
    }

    let (call, mut commands) = matrix_engine::call::join(room).await.expect("join");
    let started = std::time::Instant::now();
    let printer = tokio::spawn(async move {
        while let Some(command) = commands.recv().await {
            println!("[{:>3}s] command {command:?}", started.elapsed().as_secs());
        }
    });
    if env("CALL_SFU").is_some() {
        call.sfu_connected().await;
    }
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    println!("leaving");
    call.leave().await;
    printer.await.unwrap();
    sync.stop().await;
}

/// The call row on the other side, encrypted room: there while the caller is in the call, still there (over) after it left and
/// after a restart. CALL_CREDS=<creds.json> cargo test -p matrix-engine --features sdk --test call_live rows -- --ignored
#[tokio::test]
#[ignore = "needs a MatrixRTC server"]
async fn call_rows_live() {
    let creds = std::fs::read_to_string(std::env::var("CALL_CREDS").expect("CALL_CREDS")).unwrap();
    let creds: serde_json::Value = serde_json::from_str(&creds).unwrap();
    let store = std::env::temp_dir().join(format!("gnobbi-call-rows-{}", std::process::id()));
    let room_id = RoomId::parse(creds["room_id"].as_str().unwrap()).unwrap();
    let build = |dir: Option<std::path::PathBuf>| {
        let mut builder = Client::builder().homeserver_url(creds["homeserver_url"].as_str().unwrap()).disable_well_known_lookup(true);
        if let Some(dir) = dir {
            builder = builder.sqlite_store(dir, None);
        }
        builder.build()
    };
    let login = async |client: &Client, user: &str| {
        client.set_sliding_sync_version(Version::Unstable);
        client.matrix_auth().login_username(user, creds["users"][user]["password"].as_str().unwrap()).send().await.unwrap();
    };
    let synced = async |client: &Client| {
        let sync = SyncService::builder(client.clone()).build().await.unwrap();
        sync.start().await;
        let room = loop {
            if let Some(room) = client.get_room(&room_id)
                && room.latest_encryption_state().await.is_ok_and(|s| s.is_encrypted())
            {
                break room;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        (sync, room)
    };
    let alice = build(None).await.unwrap();
    login(&alice, "alice").await;
    let bob = build(Some(store.clone())).await.unwrap();
    login(&bob, "bob").await;
    let (alice_sync, alice_room) = synced(&alice).await;
    let (bob_sync, bob_room) = synced(&bob).await;
    let timeline = Arc::new(bob_room.timeline().await.unwrap());

    let (call, mut commands) = matrix_engine::call::join(alice_room.clone()).await.expect("join");
    let drain = tokio::spawn(async move { while commands.recv().await.is_some() {} });
    call.sfu_connected().await;
    let ring = matrix_engine::call::ringing::ring(&alice_room).await.expect("rung");

    // The row of `ring` as «Status», once it says `want`.
    let row = async |room: &matrix_sdk::Room, timeline: &Arc<Timeline>, ring: &matrix_sdk::ruma::EventId, want: &str| {
        let mut last = String::new();
        println!("waiting: {ring} {want}");
        for turn in 0..150 {
            // After a restart or a gap in the sync the row may be older than what is loaded.
            if turn % 10 == 9 && last == "no row" {
                let _ = timeline.paginate_backwards(50).await;
            }
            let rows = rows_for_test(room, timeline).await;
            last = rows.iter().find(|r| r.event_id.as_str() == ring.as_str()).map_or_else(|| "no row".into(), |r| format!("{:?}", r.status_row.as_ref().map(|s| &s.status)));
            if last.contains(want) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("want {want}, got {last}");
    };
    row(&bob_room, &timeline, &ring, "Call { mine: false, live: true,").await;
    call.leave().await;
    drain.await.unwrap();
    row(&bob_room, &timeline, &ring, "live: false, end: Unanswered }").await;

    // Rung again and refused.
    let (call, mut commands) = matrix_engine::call::join(alice_room.clone()).await.expect("join");
    let drain = tokio::spawn(async move { while commands.recv().await.is_some() {} });
    call.sfu_connected().await;
    let refused = matrix_engine::call::ringing::ring(&alice_room).await.expect("rung");
    row(&bob_room, &timeline, &refused, "live: true,").await;
    assert!(matrix_engine::call::ringing::decline(&bob_room, &refused).await);
    call.leave().await;
    drain.await.unwrap();
    row(&bob_room, &timeline, &refused, "live: false, end: Declined }").await;

    // Rung a third time, answered and hung up after a few seconds.
    let (call, mut commands) = matrix_engine::call::join(alice_room.clone()).await.expect("join");
    let drain = tokio::spawn(async move { while commands.recv().await.is_some() {} });
    call.sfu_connected().await;
    let answered = matrix_engine::call::ringing::ring(&alice_room).await.expect("rung");
    let (answer, mut commands) = matrix_engine::call::join(bob_room.clone()).await.expect("answer");
    let drain_bob = tokio::spawn(async move { while commands.recv().await.is_some() {} });
    answer.sfu_connected().await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    answer.leave().await;
    drain_bob.await.unwrap();
    call.leave().await;
    drain.await.unwrap();
    row(&bob_room, &timeline, &answered, "live: false, end: Lasted(").await;
    row(&alice_room, &Arc::new(alice_room.timeline().await.unwrap()), &answered, "Call { mine: true, live: false, end: Lasted(").await;
    row(&bob_room, &timeline, &ring, "end: Unanswered }").await;

    // Answered, but the media of one side never connects (as with an unreachable SFU): no duration.
    let mut failed = Vec::new();
    for (alice_media, bob_media) in [(true, false), (false, true)] {
        let (call, mut commands) = matrix_engine::call::join(alice_room.clone()).await.expect("join");
        let drain = tokio::spawn(async move { while commands.recv().await.is_some() {} });
        if alice_media {
            call.sfu_connected().await;
        }
        let ring = matrix_engine::call::ringing::ring(&alice_room).await.expect("rung");
        let (answer, mut commands) = matrix_engine::call::join(bob_room.clone()).await.expect("answer");
        let drain_bob = tokio::spawn(async move { while commands.recv().await.is_some() {} });
        if bob_media {
            answer.sfu_connected().await;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        // The side without media gives up first, as the app does.
        let (first, second) = if bob_media { (call, answer) } else { (answer, call) };
        first.leave().await;
        second.leave().await;
        drain.await.unwrap();
        drain_bob.await.unwrap();
        row(&bob_room, &timeline, &ring, "live: false, end: Unanswered }").await;
        failed.push(ring);
    }
    // One row per ring: five attempts, five rows, also the two made within the same minute.
    let rows = rows_for_test(&bob_room, &timeline).await;
    let calls = rows.iter().filter(|r| matches!(r.status_row.as_ref().map(|s| &s.status), Some(matrix_engine::status_line::Status::Call { .. }))).count();
    assert_eq!(calls, 5, "one row per attempt");

    bob_sync.stop().await;
    let session = bob.matrix_auth().session().unwrap();
    drop((timeline, bob_room, bob_sync, bob));
    let again = build(Some(store.clone())).await.unwrap();
    again.set_sliding_sync_version(Version::Unstable);
    again.restore_session(session).await.unwrap();
    let (again_sync, room) = synced(&again).await;
    let timeline = Arc::new(room.timeline().await.unwrap());
    row(&room, &timeline, &ring, "end: Unanswered }").await;
    row(&room, &timeline, &refused, "end: Declined }").await;
    row(&room, &timeline, &answered, "end: Lasted(").await;
    for ring in &failed {
        row(&room, &timeline, ring, "end: Unanswered }").await;
    }
    again_sync.stop().await;
    alice_sync.stop().await;
    let _ = std::fs::remove_dir_all(store);
}

/// A group call of three devices (two of alice, one of bob): who is in, a leaver does not end it
/// and brings new keys, the room's power levels are obeyed.
///
/// CALL_CREDS=<creds.json> cargo test -p matrix-engine --features sdk --test call_live group_live -- --ignored --nocapture
#[tokio::test]
#[ignore = "needs a MatrixRTC server"]
async fn group_live() {
    use matrix_domain::call::{CallCommand, CallError};
    use matrix_engine::call::{Call, allowed, join, watch_participants};
    use matrix_engine::sdk::Room;
    use matrix_engine::sdk::ruma::api::client::room::create_room;
    use matrix_engine::sdk::ruma::events::room::power_levels::RoomPowerLevelsEventContent as PowerLevels;
    use matrix_engine::sdk::ruma::serde::Raw;
    use std::sync::{Arc, Mutex};

    let creds = std::fs::read_to_string(std::env::var("CALL_CREDS").expect("CALL_CREDS")).unwrap();
    let creds: serde_json::Value = serde_json::from_str(&creds).unwrap();
    let room_id = RoomId::parse(creds["room_id"].as_str().unwrap()).unwrap();
    let sign_in = async |user: &str| {
        let client = Client::builder()
            .homeserver_url(creds["homeserver_url"].as_str().unwrap())
            .disable_well_known_lookup(true)
            .build()
            .await
            .unwrap();
        client.set_sliding_sync_version(Version::Unstable);
        let password = creds["users"][user]["password"].as_str().unwrap();
        client
            .matrix_auth()
            .login_username(user, password)
            .send()
            .await
            .unwrap();
        let sync = SyncService::builder(client.clone()).build().await.unwrap();
        sync.start().await;
        let room = until("room loaded", || async {
            let room = client.get_room(&room_id)?;
            let state = room.latest_encryption_state().await.ok()?;
            state.is_encrypted().then_some(room)
        })
        .await;
        (room, sync)
    };
    // All devices exist before anybody speaks: a later one could not read the earlier memberships.
    let (alice, _a) = sign_in("alice").await;
    let (second, _b) = sign_in("alice").await;
    let (bob, _c) = sign_in("bob").await;

    /// Join, keeping the (index, identity) of the keys handed to the media.
    async fn enter(room: Room) -> (Call, Arc<Mutex<Vec<(u8, String)>>>) {
        let (call, mut commands) = join(room).await.expect("join");
        let keys = Arc::new(Mutex::new(Vec::new()));
        let seen = keys.clone();
        tokio::spawn(async move {
            while let Some(command) = commands.recv().await {
                if let CallCommand::SetKey {
                    identity, index, ..
                } = command
                {
                    seen.lock().unwrap().push((index, identity));
                }
            }
        });
        (call, keys)
    }

    assert!(allowed(&alice).await);
    let watched = watch_participants(alice.clone());
    let count = async |n: usize| {
        until(&format!("{n} in the call"), || async {
            (watched.borrow().len() == n).then_some(())
        })
        .await
    };
    let mut rings = matrix_engine::call::ringing::watch(&bob.client());
    let (first, first_keys) = enter(alice.clone()).await;
    let ring = matrix_engine::call::ringing::ring(&alice)
        .await
        .expect("ring sent");
    let incoming = tokio::time::timeout(Duration::from_secs(30), rings.recv())
        .await
        .expect("bob rings")
        .unwrap();
    assert_eq!(incoming.event_id, ring);
    // Past the grace of a membership: it rings on, the caller being in the call.
    let over = matrix_engine::call::ringing::over(&incoming);
    assert!(tokio::time::timeout(Duration::from_secs(8), over).await.is_err(), "over too soon");
    // One ring per call in a group.
    matrix_engine::call::ringing::ring(&second).await.expect("ring sent");
    assert!(tokio::time::timeout(Duration::from_secs(5), rings.recv()).await.is_err(), "rang twice");
    let (other, _) = enter(second.clone()).await;
    let (third, _) = enter(bob.clone()).await;
    count(3).await;
    let now = watched.borrow().clone();
    assert_eq!(now.iter().filter(|p| p.own).count(), 1, "{now:?}");
    let own = now.iter().find(|p| p.own).unwrap().identity.clone();
    let theirs = |keys: &Mutex<Vec<(u8, String)>>| {
        let keys = keys.lock().unwrap();
        keys.iter()
            .map(|(_, identity)| identity.clone())
            .filter(|identity| *identity != own)
            .collect::<std::collections::HashSet<_>>()
            .len()
    };
    until("the keys of the two others", || async {
        (theirs(&first_keys) == 2).then_some(())
    })
    .await;
    let newest = |keys: &Mutex<Vec<(u8, String)>>| {
        let keys = keys.lock().unwrap();
        keys.iter()
            .filter(|(_, i)| *i == own)
            .map(|(index, _)| *index)
            .max()
    };
    // Past the first key's grace: the leave is what makes the next one.
    tokio::time::sleep(Duration::from_secs(12)).await;
    let before = newest(&first_keys).unwrap();
    third.leave().await;
    count(2).await;
    until("a new key of ours after the leaver", || async {
        (newest(&first_keys) > Some(before)).then_some(())
    })
    .await;
    let before = newest(&first_keys).unwrap();
    println!("leaver gone, the call goes on with key {before}");
    let (third, _) = enter(bob.clone()).await;
    count(3).await;
    until("a new key of ours after the newcomer", || async {
        (newest(&first_keys) > Some(before)).then_some(())
    })
    .await;
    println!("newcomer in, key {:?}", newest(&first_keys));
    third.leave().await;

    other.leave().await;
    first.leave().await;
    count(0).await;

    // A room where only the admin may take part.
    let request = serde_json::from_value::<PowerLevels>(serde_json::json!({
        "events": { "m.rtc.member": 50 }
    }))
    .unwrap();
    let mut create = create_room::v3::Request::new();
    create.invite = vec![bob.own_user_id().to_owned()];
    create.power_level_content_override = Some(Raw::new(&request).unwrap().cast_unchecked());
    let closed = alice
        .client()
        .create_room(create)
        .await
        .unwrap()
        .room_id()
        .to_owned();
    let invited = until("invite", || async { bob.client().get_room(&closed) }).await;
    invited.join().await.unwrap();
    until("bob is told he may not", || async {
        let room = bob.client().get_room(&closed)?;
        (!allowed(&room).await).then_some(())
    })
    .await;
    assert!(allowed(&alice.client().get_room(&closed).unwrap()).await);
    let room = bob.client().get_room(&closed).unwrap();
    assert_eq!(join(room).await.map(|_| ()), Err(CallError::NotAllowed));
    println!("group call ok");
}

/// Poll for up to a minute.
async fn until<T, F: Future<Output = Option<T>>>(what: &str, check: impl Fn() -> F) -> T {
    for _ in 0..300 {
        if let Some(found) = check().await {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("never: {what}");
}
