//! Call signalling against a disposable MatrixRTC server: sign in, sync like the app, join the
//! call and print what the media layer would get (never a token or a key).
//!
//! CALL_CREDS=<creds.json> CALL_USER=alice CALL_SECONDS=60 [CALL_SFU=1] [CALL_PLAIN=1] \
//!   cargo test -p matrix-engine --features sdk --test call_live -- --ignored --nocapture

use std::time::Duration;

use matrix_engine::sdk::{Client, ruma::RoomId, sliding_sync::Version};
use matrix_engine::sdk_ui::sync_service::SyncService;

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
