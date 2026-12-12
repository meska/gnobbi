// Live location (MSC3489 beacons) end to end on a disposable homeserver: alice's share through `live_location::start`, bob's
// observer (`live_location::Shares`, what the app's room bar and bubbles read). The clock is made up so the expiry needs no wait.
// Run: python3 tools/auth_smoke.py --filter disposable_live_location [--server tuwunel]   (on the CT)

fn ll_fix(lat: f64, lon: f64) -> matrix_domain::Fix {
    matrix_domain::Fix::new(lat, lon, None).unwrap()
}

/// A private room of alice with bob in it; `beacon_level` is the level the room asks for `beacon_info` and `beacon` (bob has 0).
async fn ll_room(config: &serde_json::Value, name: &str, beacon_level: i64) -> String {
    let events = serde_json::json!({"org.matrix.msc3672.beacon": beacon_level, "m.beacon": beacon_level});
    let state = serde_json::json!({"org.matrix.msc3672.beacon_info": beacon_level, "m.beacon_info": beacon_level});
    let body = serde_json::json!({"visibility": "private", "name": name, "invite": ["@bob:matrix-desktop.test"],
        "power_level_content_override": {"events": events.as_object().unwrap().iter().chain(state.as_object().unwrap()).map(|(k, v)| (k.clone(), v.clone())).collect::<serde_json::Map<_, _>>()}});
    let room = room_request(config, "alice", reqwest::Method::POST, "createRoom", body).await["room_id"].as_str().unwrap().to_owned();
    room_request(config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
    room
}

/// Bob syncs until `want` accepts the shares he sees in `room`; the last snapshot when it never does (the caller asserts).
async fn ll_wait(bob: &matrix_sdk::Client, shares: &crate::live_location::Shares, now: impl Fn() -> u64, want: impl Fn(&[crate::live_location::Received]) -> bool) -> Vec<crate::live_location::Received> {
    let started = std::time::Instant::now();
    loop {
        let _ = bob.sync_once(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await;
        let now = shares.snapshot(now());
        if want(&now) || started.elapsed() > std::time::Duration::from_secs(40) {
            return now;
        }
    }
}

/// What the server holds for `room`: the beacon events (ground truth when the observer shows nothing).
async fn ll_server_beacons(config: &serde_json::Value, room: &str) -> Vec<serde_json::Value> {
    let all = room_request(config, "bob", reqwest::Method::GET, &format!("rooms/{room}/messages?dir=f&limit=200"), serde_json::json!({})).await;
    all["chunk"].as_array().unwrap().iter().filter(|e| e["type"].as_str().is_some_and(|t| t.contains("beacon"))).map(|e| e["content"].clone()).collect()
}

fn ll_near(r: &crate::live_location::Received, fix: &matrix_domain::Fix) -> bool {
    r.last.as_ref().is_some_and(|(f, _)| (f.lat - fix.lat).abs() < 1e-6 && (f.lon - fix.lon).abs() < 1e-6)
}

#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run with tools/auth_smoke.py"]
fn disposable_live_location_share_moves_pauses_stops_and_expires() {
    use crate::live_location::{PLATFORM_CAN_SEND, ShareDuration, ShareState, Shares, can_share_in, start};
    use std::sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}};
    let config = fixture();
    runtime().block_on(async { tokio::time::timeout(std::time::Duration::from_secs(280), async {
        let alice = login(&config, "alice", 91).await.client.clone().unwrap();
        let bob = login(&config, "bob", 92).await.client.clone().unwrap();
        // The app syncs all the time; the SDK reads the user's own beacon_info from what sync delivered.
        let syncing = tokio::spawn({ let alice = alice.clone(); async move { let _ = alice.sync(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await; } });
        let (open, closed) = (ll_room(&config, "ll-open", 0).await, ll_room(&config, "ll-closed", 50).await);
        for c in [&alice, &bob] {
            for _ in 0..2 {
                c.sync_once(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await.unwrap();
            }
        }
        let room_of = |c: &matrix_sdk::Client, id: &str| c.get_room(&matrix_sdk::ruma::RoomId::parse(id).unwrap()).expect("room known");
        let (a_open, b_open) = (room_of(&alice, &open), room_of(&bob, &open));
        let skew = Arc::new(AtomicU64::new(0)); // ms added to the wall clock: «16 minutes later» without waiting
        let clock = { let skew = skew.clone(); move || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64 + skew.load(Ordering::SeqCst) };
        let here = Arc::new(Mutex::new(Some(ll_fix(45.0, 9.0))));
        let position = { let here = here.clone(); move || *here.lock().unwrap() };

        // Power levels: bob (0) may not beacon in the room that asks 50, so the option is not offered; the desktop never sends.
        assert!(can_share_in(&a_open).await && can_share_in(&b_open).await, "level 0 room: both may share");
        assert!(can_share_in(&room_of(&alice, &closed)).await, "alice created the room");
        assert!(!can_share_in(&room_of(&bob, &closed)).await, "bob has level 0, the room asks 50");
        assert_eq!(start(&room_of(&bob, &closed), ShareDuration::Min15, true, clock.clone(), position.clone()).await.err(), Some(crate::operations::OperationError::Forbidden));
        assert_eq!(start(&b_open, ShareDuration::Min15, PLATFORM_CAN_SEND, clock.clone(), position.clone()).await.err(), (!PLATFORM_CAN_SEND).then_some(crate::operations::OperationError::Unsupported), "a desktop only receives");

        // Start: bob's observer sees alice live, with her first position.
        let shares = Shares::new(&b_open).await;
        let share = start(&a_open, ShareDuration::Min15, true, clock.clone(), position.clone()).await.expect("share started");
        let alice_id = "@alice:matrix-desktop.test";
        let running = |s: &[crate::live_location::Received]| s.iter().any(|r| r.user_id == alice_id && r.state == ShareState::Active);
        let seen = ll_wait(&bob, &shares, &clock, |s| s.iter().any(|r| r.user_id == alice_id && r.state == ShareState::Active && ll_near(r, &ll_fix(45.0, 9.0)))).await;
        assert!(seen.iter().any(|r| r.user_id == alice_id && r.state == ShareState::Active && ll_near(r, &ll_fix(45.0, 9.0))), "first beacon not seen: {seen:?}; server beacons: {:?}", ll_server_beacons(&config, &open).await);

        // Three more beacons, each 0.001° (≈111 m) further: the marker moves each time.
        for (lat, lon) in [(45.001, 9.0), (45.002, 9.001), (45.003, 9.002)] {
            *here.lock().unwrap() = Some(ll_fix(lat, lon));
            let want = ll_fix(lat, lon);
            let seen = ll_wait(&bob, &shares, &clock, |s| s.iter().any(|r| ll_near(r, &want))).await;
            assert!(seen.iter().any(|r| ll_near(r, &want)), "the marker did not move to {lat},{lon}: {seen:?}");
        }

        // The app in the background without the «always» permission: paused, no beacon reaches bob.
        share.set_app(false, false);
        assert_eq!(share.state(), ShareState::Paused);
        *here.lock().unwrap() = Some(ll_fix(46.0, 10.0));
        let seen = ll_wait(&bob, &shares, &clock, |s| s.iter().any(|r| ll_near(r, &ll_fix(46.0, 10.0)))).await;
        assert!(!seen.iter().any(|r| ll_near(r, &ll_fix(46.0, 10.0))), "a paused share sent a beacon: {seen:?}");
        share.set_app(true, false);
        let seen = ll_wait(&bob, &shares, &clock, |s| s.iter().any(|r| ll_near(r, &ll_fix(46.0, 10.0)))).await;
        assert!(seen.iter().any(|r| ll_near(r, &ll_fix(46.0, 10.0))), "back in front, the beacon did not resume: {seen:?}");

        // «Stop»: the server holds live=false, and bob's observer no longer lists it as running (the app then draws «Terminata»).
        share.stop().await.expect("stop");
        let seen = ll_wait(&bob, &shares, &clock, |s| !running(s)).await;
        assert!(!running(&seen), "stop not seen: {seen:?}");
        let info = room_request(&config, "bob", reqwest::Method::GET, &format!("rooms/{open}/state/org.matrix.msc3672.beacon_info/{alice_id}"), serde_json::json!({})).await;
        assert_eq!(info["live"], false, "the server still holds the share as live: {info}");

        // A share nobody stops: past its end the observer reports it ended (bob's clock), and alice's session ends it on the server.
        let share = start(&a_open, ShareDuration::Min15, true, clock.clone(), position.clone()).await.expect("second share");
        let seen = ll_wait(&bob, &shares, &clock, |s| s.iter().any(|r| r.user_id == alice_id && r.state == ShareState::Active)).await;
        assert!(seen.iter().any(|r| r.user_id == alice_id && r.state == ShareState::Active), "second share not live: {seen:?}");
        skew.fetch_add(ShareDuration::Min15.millis() + 1_000, Ordering::SeqCst);
        let seen = ll_wait(&bob, &shares, &clock, |s| !running(s)).await;
        assert!(!running(&seen), "expiry not seen: {seen:?}");
        drop(share);
        syncing.abort();
    }).await.expect("live location deadline (280 s)"); });
}

// Investigation (t_36078af7): what the stop call returns, per scenario, on the real servers. Prints `LLSTOP <label>: <result>`;
// no coordinates are ever sent (the position source is empty) and nothing but the SDK's error variant is printed.
// Run: python3 tools/auth_smoke.py --filter disposable_live_location_stop [--server tuwunel]   (on the CT)

async fn ll_sliding(client: &matrix_sdk::Client) -> matrix_sdk_ui::sync_service::SyncService {
    client.set_sliding_sync_version(matrix_sdk::sliding_sync::Version::Unstable);
    let service = matrix_sdk_ui::sync_service::SyncService::builder(client.clone()).build().await.unwrap();
    service.start().await;
    service
}

async fn ll_until<F: std::future::Future<Output = bool>>(mut f: impl FnMut() -> F) -> Option<u128> {
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_secs(25) {
        if f().await {
            return Some(started.elapsed().as_millis());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    None
}

async fn ll_room_known(client: &matrix_sdk::Client, id: &str) -> Option<matrix_sdk::Room> {
    let id = matrix_sdk::ruma::RoomId::parse(id).unwrap();
    ll_until(|| { let (c, id) = (client.clone(), id.clone()); async move { match c.get_room(&id) { Some(r) => crate::live_location::can_share_in(&r).await, None => false } } }).await?;
    client.get_room(&id)
}

async fn ll_has_info(room: &matrix_sdk::Room) -> bool {
    let me = room.own_user_id().to_owned();
    use matrix_sdk::deserialized_responses::SyncOrStrippedState::Sync;
    use matrix_sdk::ruma::events::SyncStateEvent::Original;
    // true when the local store holds the user's beacon_info AND it is live (a stale, stopped one counts as «not there yet»)
    match room.get_state_event_static_for_key::<matrix_sdk::ruma::events::beacon_info::BeaconInfoEventContent, _>(&me).await {
        Ok(Some(raw)) => matches!(raw.deserialize(), Ok(Sync(Original(e))) if e.content.live),
        _ => false,
    }
}

/// Stop at once, and when the SDK refuses, again once the room state has reached the local store.
async fn ll_stop_twice(label: &str, room: &matrix_sdk::Room) -> bool {
    let first = room.stop_live_location_share().await.map(|_| ());
    eprintln!("LLSTOP {label} immediate: {first:?}");
    if first.is_ok() {
        return true;
    }
    let warm = ll_until(|| ll_has_info(room)).await;
    eprintln!("LLSTOP {label} beacon_info in local store after: {warm:?} ms");
    let second = room.stop_live_location_share().await.map(|_| ());
    eprintln!("LLSTOP {label} after warm-up: {second:?}");
    second.is_ok()
}

async fn ll_server_live(config: &serde_json::Value, room: &str, who: &str) -> String {
    let mut out = String::new();
    for ty in ["org.matrix.msc3672.beacon_info", "m.beacon_info"] {
        let (status, text) = room_request_status(config, "alice", reqwest::Method::GET, &format!("rooms/{room}/state/{ty}/{who}"), serde_json::json!({})).await;
        let live = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v["live"].as_bool());
        out.push_str(&format!(" {ty}: status {status} live {live:?};"));
    }
    out
}

#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run with tools/auth_smoke.py"]
fn disposable_live_location_stop_scenarios() {
    use crate::live_location::{ShareDuration, start};
    use crate::persistence::AccountStore;
    let config = fixture();
    runtime().block_on(async { tokio::time::timeout(std::time::Duration::from_secs(280), async {
        let who = "@alice:matrix-desktop.test";
        let root = std::path::PathBuf::from(std::env::var("FIXTURE_RUN_ROOT").unwrap()).join(format!("llstop-{}", std::process::id()));
        { use std::os::unix::fs::DirBuilderExt; std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap(); }
        let pass = "long disposable live stop passphrase";
        let clock = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        let homeserver = || crate::discovery::HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap();
        for (n, encrypted) in [false, true].into_iter().enumerate() {
            let tag = if encrypted { "encrypted" } else { "plain" };
            let account = matrix_domain::AccountId::new(95 + n as u64);
            let alice = AccountStore::create(&root, account).unwrap()
                .password_login_with_http(homeserver(), who, config["alice_password"].as_str().unwrap(), pass, http(&config)).await.expect("login");
            let mut a = alice.client.clone().unwrap();
            let mut sync_a = ll_sliding(&a).await;
            let mut body = serde_json::json!({"visibility": "private", "name": format!("ll-stop-{tag}"),
                "power_level_content_override": {"events": {"org.matrix.msc3672.beacon_info": 0, "m.beacon_info": 0, "org.matrix.msc3672.beacon": 0, "m.beacon": 0}}});
            if encrypted { body["initial_state"] = serde_json::json!([{"type": "m.room.encryption", "state_key": "", "content": {"algorithm": "m.megolm.v1.aes-sha2"}}]); }
            let id = room_request(&config, "alice", reqwest::Method::POST, "createRoom", body).await["room_id"].as_str().unwrap().to_owned();
            let room = ll_room_known(&a, &id).await.expect("room reaches A");

            // (a) stop right after the start, then once the state was synced
            let share = start(&room, ShareDuration::Min15, true, clock, || None).await.expect("start");
            drop(share);
            ll_stop_twice(&format!("{tag} (a) right after start"), &room).await;
            eprintln!("LLSTOP {tag} (a) server:{}", ll_server_live(&config, &id, who).await);
            let share = start(&room, ShareDuration::Min15, true, clock, || None).await.expect("start 2");
            ll_until(|| ll_has_info(&room)).await;
            drop(share);
            ll_stop_twice(&format!("{tag} (a2) after the state was synced"), &room).await;

            // (b) the app restarts: client restored from its store, share still live on the server (the engine's `stop_unowned`)
            let share = start(&room, ShareDuration::Min15, true, clock, || None).await.expect("start 3");
            ll_until(|| ll_has_info(&room)).await;
            drop(share);
            sync_a.stop().await;
            drop((room, sync_a, a, alice));
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            let alice = AccountStore::open(&root, account).unwrap().restore_with_http(pass, http(&config)).await.expect("restore");
            a = alice.client.clone().unwrap();
            let room = a.get_room(&matrix_sdk::ruma::RoomId::parse(&id).unwrap());
            eprintln!("LLSTOP {tag} (b) room in the restored store: {}", room.is_some());
            if let Some(room) = &room {
                eprintln!("LLSTOP {tag} (b) beacon_info in the restored store, no sync yet: {}", ll_has_info(room).await);
                ll_stop_twice(&format!("{tag} (b) restart, no sync yet"), room).await;
            }
            sync_a = ll_sliding(&a).await;
            let room = ll_room_known(&a, &id).await.expect("room after restart sync");


            // (d) the share has been running with beacons for a few seconds; the app's own `LiveShare::stop` (what «Interrompi» calls)
            let here = || Some(matrix_domain::Fix::new(1.0, 1.0, None).unwrap());
            let share = start(&room, ShareDuration::Min15, true, clock, here).await.expect("start 5");
            ll_until(|| ll_has_info(&room)).await;
            tokio::time::sleep(std::time::Duration::from_secs(8)).await;
            eprintln!("LLSTOP {tag} (d) running share state {:?}", share.state());
            eprintln!("LLSTOP {tag} (d) LiveShare::stop after 8 s: {:?}", share.stop().await);
            eprintln!("LLSTOP {tag} (d) server:{}", ll_server_live(&config, &id, who).await);

            // (e) stop twice in a row: start, stop (ok), start again and stop at once: the local copy still says «stopped»
            let share = start(&room, ShareDuration::Min15, true, clock, || None).await.expect("start 6");
            ll_until(|| ll_has_info(&room)).await;
            drop(share);
            let _ = room.stop_live_location_share().await;
            let share = start(&room, ShareDuration::Min15, true, clock, || None).await.expect("start 7");
            eprintln!("LLSTOP {tag} (e) second share stopped at once, local copy still the first (stopped) one: {:?}", room.stop_live_location_share().await.map(|_| ()));
            drop(share);
            // (f) the room raises the level for beacon_info after the start: the server refuses the stop
            if !encrypted {
                let bob_id = "@bob:matrix-desktop.test";
                room_request(&config, "alice", reqwest::Method::POST, &format!("rooms/{id}/invite"), serde_json::json!({"user_id": bob_id})).await;
                room_request(&config, "bob", reqwest::Method::POST, &format!("join/{id}"), serde_json::json!({})).await;
                let bob = login(&config, "bob", 97).await.client.clone().unwrap();
                let sync_bob = ll_sliding(&bob).await;
                let room_bob = ll_room_known(&bob, &id).await.expect("room reaches bob");
                start(&room_bob, ShareDuration::Min15, true, clock, || None).await.expect("bob start").stop().await.ok();
                let share = start(&room_bob, ShareDuration::Min15, true, clock, || None).await.expect("bob start 2");
                ll_until(|| ll_has_info(&room_bob)).await;
                drop(share);
                let mut levels = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{id}/state/m.room.power_levels"), serde_json::json!({})).await;
                levels["events"]["org.matrix.msc3672.beacon_info"] = serde_json::json!(50);
                levels["events"]["m.beacon_info"] = serde_json::json!(50);
                room_request(&config, "alice", reqwest::Method::PUT, &format!("rooms/{id}/state/m.room.power_levels"), levels).await;
                ll_stop_twice("plain (f) level raised after start, bob stops", &room_bob).await;
                sync_bob.stop().await;
            }

            // (c) a second device of the same account
            let share = start(&room, ShareDuration::Min15, true, clock, || None).await.expect("start 4");
            ll_until(|| ll_has_info(&room)).await;
            drop(share);
            let second = login(&config, "alice", 98 + n as u64).await;
            let b = second.client.clone().unwrap();
            let sync_c = ll_sliding(&b).await;
            let room_b = ll_room_known(&b, &id).await.expect("room reaches device 2");
            ll_stop_twice(&format!("{tag} (c) second device"), &room_b).await;
            eprintln!("LLSTOP {tag} (c) server:{}", ll_server_live(&config, &id, who).await);
            sync_c.stop().await;
            sync_a.stop().await;
        }
        let _ = std::fs::remove_dir_all(&root);
    }).await.expect("deadline 280 s"); });
}

/// The `m.beacon` events the server holds for `room` (not the `beacon_info` states).
async fn ll_beacon_count(config: &serde_json::Value, room: &str) -> usize {
    let all = room_request(config, "bob", reqwest::Method::GET, &format!("rooms/{room}/messages?dir=f&limit=200"), serde_json::json!({})).await;
    all["chunk"].as_array().unwrap().iter().filter(|e| e["type"].as_str().is_some_and(|t| t.ends_with(".beacon") || t == "m.beacon")).count()
}

/// Alice's own `beacon_info` as the server holds it (what any other client reads).
async fn ll_beacon_info(config: &serde_json::Value, room: &str) -> serde_json::Value {
    room_request(config, "bob", reqwest::Method::GET, &format!("rooms/{room}/state/org.matrix.msc3672.beacon_info/@alice:matrix-desktop.test"), serde_json::json!({})).await
}

/// A share on the server that «Stop» must end, from a device that did not start it: (1) the app restarted (the share handle is
/// gone, the stop goes through `stop_unowned` of a fresh login), (2) a second device stops while the first keeps running.
/// After the stop the server holds `live: false` and no beacon arrives any more (fake positions, a made-up clock).
// Run: python3 tools/auth_smoke.py --filter disposable_live_location_stop [--server tuwunel]   (on the CT)
#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run with tools/auth_smoke.py"]
fn disposable_live_location_stop_from_another_session_is_effective() {
    use crate::live_location::{ShareDuration, ShareState, Shares, start, stop_unowned};
    use std::sync::{Arc, atomic::{AtomicU64, Ordering}};
    let config = fixture();
    runtime().block_on(async { tokio::time::timeout(std::time::Duration::from_secs(280), async {
        let sync_once = |c: matrix_sdk::Client| async move { c.sync_once(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await.unwrap(); };
        let alice1 = login(&config, "alice", 93).await.client.clone().unwrap();
        let bob = login(&config, "bob", 94).await.client.clone().unwrap();
        let syncing = tokio::spawn({ let alice1 = alice1.clone(); async move { let _ = alice1.sync(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await; } });
        let (restart_room, device_room) = (ll_room(&config, "ll-stop-restart", 0).await, ll_room(&config, "ll-stop-device", 0).await);
        for c in [&alice1, &bob] {
            for _ in 0..2 { sync_once(c.clone()).await; }
        }
        let skew = Arc::new(AtomicU64::new(0)); // ms added to the wall clock: beacons are due without waiting 30 s each
        let clock = { let skew = skew.clone(); move || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64 + skew.load(Ordering::SeqCst) };
        let alice_id = "@alice:matrix-desktop.test";
        let scope = |room: &str| matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(93), room_id: matrix_domain::RoomId::new(room) };
        let room_of = |c: &matrix_sdk::Client, id: &str| c.get_room(&matrix_sdk::ruma::RoomId::parse(id).unwrap()).expect("room known");
        let moving = Arc::new(AtomicU64::new(0)); // every poll a new fake point: a beacon is always due
        let position = { let moving = moving.clone(); move || Some(ll_fix(45.0 + moving.fetch_add(1, Ordering::SeqCst) as f64 * 0.001, 9.0)) };

        // Two shares of alice's first session: in `restart_room` the app goes away (share handle dropped), in `device_room` it keeps sending.
        let (restart_alice, device_alice) = (ll_room_known(&alice1, &restart_room).await.expect("room reaches alice"), ll_room_known(&alice1, &device_room).await.expect("room reaches alice"));
        let restart_share = start(&restart_alice, ShareDuration::Hour1, true, clock.clone(), position.clone()).await.expect("share started");
        let share = start(&device_alice, ShareDuration::Hour1, true, clock.clone(), position.clone()).await.expect("share started");
        for room in [&restart_room, &device_room] {
            let shares = Shares::new(&ll_room_known(&bob, room).await.expect("room reaches bob")).await;
            let seen = ll_wait(&bob, &shares, &clock, |s| s.iter().any(|r| r.user_id == alice_id && r.state == ShareState::Active && r.last.is_some())).await;
            assert!(seen.iter().any(|r| r.user_id == alice_id && r.state == ShareState::Active && r.last.is_some()), "share not live with a position in {room}: {seen:?}");
        }
        drop(restart_share);
        // The second session is what the app is after a restart or on another device: a fresh login that learns the room by the app's sliding sync.
        let session = login(&config, "alice", 95).await;
        let alice2 = session.client.clone().unwrap();
        crate::room_sync::RoomSync::new(session).sliding_round().await.expect("sliding sync of the second session");

        // (1) Restart: the share has no handle in this session, «Stop» goes through `stop_unowned`.
        let stopped = stop_unowned(&alice2, &scope(&restart_room)).await;
        // The engine maps every SDK error to `Transport`: whether the session knows the share says why the stop failed.
        let known = room_of(&alice2, &restart_room).get_state_event_static_for_key::<matrix_sdk::ruma::events::beacon_info::BeaconInfoEventContent, _>(&matrix_sdk::ruma::UserId::parse(alice_id).unwrap()).await.map(|e| e.is_some()); // read only
        assert!(stopped.is_ok(), "restart: «Stop» failed with {stopped:?}; does the second session know alice's beacon_info (from its sliding sync)? {known:?}");
        let info = ll_beacon_info(&config, &restart_room).await;
        assert_eq!(info["live"], false, "restart: the stop did not reach the server, the share is still live: {info}");
        let before = ll_beacon_count(&config, &restart_room).await;
        skew.fetch_add(60_000, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_secs(12)).await;
        assert_eq!(ll_beacon_count(&config, &restart_room).await, before, "restart: beacons kept arriving after the stop");

        // (2) Second device: the first session keeps sending, the second stops the share; the first must stop sending too.
        let stopped = stop_unowned(&alice2, &scope(&device_room)).await;
        assert!(stopped.is_ok(), "second device: «Stop» failed with {stopped:?}");
        let info = ll_beacon_info(&config, &device_room).await;
        assert_eq!(info["live"], false, "second device: the stop did not reach the server, the share is still live: {info}");
        tokio::time::sleep(std::time::Duration::from_secs(3)).await; // alice1 learns of the stop from sync
        let before = ll_beacon_count(&config, &device_room).await;
        skew.fetch_add(60_000, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_secs(12)).await; // two ticks of the sender
        assert_eq!(ll_beacon_count(&config, &device_room).await, before, "second device: the first one kept sending beacons after the stop");
        drop(share);
        syncing.abort();
    }).await.expect("live location stop deadline (280 s)"); });
}

/// «Stop» right after the start (the sync has not delivered the share's `beacon_info` yet) ends the share, and when the room refuses
/// (the level was raised after the start) the error says so, the sending is already off, and nothing is sent any more.
// Run: python3 tools/auth_smoke.py --filter disposable_live_location_stop [--server tuwunel]   (on the CT)
#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run with tools/auth_smoke.py"]
fn disposable_live_location_stop_right_after_start_and_when_refused() {
    use crate::live_location::{ShareDuration, ShareState, start};
    use crate::operations::OperationError;
    use std::sync::{Arc, atomic::{AtomicU64, Ordering}};
    let config = fixture();
    runtime().block_on(async { tokio::time::timeout(std::time::Duration::from_secs(280), async {
        let skew = Arc::new(AtomicU64::new(0));
        let clock = { let skew = skew.clone(); move || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64 + skew.load(Ordering::SeqCst) };
        let moving = Arc::new(AtomicU64::new(0));
        let position = { let moving = moving.clone(); move || Some(ll_fix(45.0 + moving.fetch_add(1, Ordering::SeqCst) as f64 * 0.001, 9.0)) };
        let alice = login(&config, "alice", 96).await.client.clone().unwrap();
        let bob = login(&config, "bob", 97).await.client.clone().unwrap();
        let syncing = tokio::spawn({ let alice = alice.clone(); async move { let _ = alice.sync(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await; } });
        let (quick, refused) = (ll_room(&config, "ll-stop-quick", 0).await, ll_room(&config, "ll-stop-refused", 0).await);
        for _ in 0..2 { let _ = alice.sync_once(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await; }
        let room_of = |id: &str| alice.get_room(&matrix_sdk::ruma::RoomId::parse(id).unwrap()).expect("room known");

        // (1) start, stop at once, twice in a row (the second time the local copy is still the first, stopped share)
        for _ in 0..2 {
            let share = start(&room_of(&quick), ShareDuration::Hour1, true, clock.clone(), position.clone()).await.expect("start");
            let stopped = share.stop().await;
            assert!(stopped.is_ok(), "stop right after the start failed with {stopped:?}");
            assert_eq!(share.state(), ShareState::Ended);
        }
        assert_eq!(ll_beacon_info(&config, &quick).await["live"], false, "the stop did not reach the server");
        let before = ll_beacon_count(&config, &quick).await;
        skew.fetch_add(60_000, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_secs(12)).await;
        assert_eq!(ll_beacon_count(&config, &quick).await, before, "beacons after the stop");

        // (2) bob shares, then the room raises the level for beacon_info (alice, the creator, cannot be lowered): the stop is refused,
        // nothing is sent any more
        let syncing_bob = tokio::spawn({ let bob = bob.clone(); async move { let _ = bob.sync(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await; } });
        let room_bob = ll_room_known(&bob, &refused).await.expect("room reaches bob");
        let share = start(&room_bob, ShareDuration::Hour1, true, clock.clone(), position.clone()).await.expect("start");
        let mut levels = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{refused}/state/m.room.power_levels"), serde_json::json!({})).await;
        levels["events"]["org.matrix.msc3672.beacon_info"] = serde_json::json!(50);
        levels["events"]["m.beacon_info"] = serde_json::json!(50);
        room_request(&config, "alice", reqwest::Method::PUT, &format!("rooms/{refused}/state/m.room.power_levels"), levels).await;
        ll_until(|| async { room_bob.power_levels().await.is_ok_and(|l| !l.user_can_send_state(room_bob.own_user_id(), matrix_sdk::ruma::events::StateEventType::BeaconInfo)) }).await.expect("levels reach bob");
        let stopped = share.stop().await;
        assert_eq!(stopped, Err(OperationError::Forbidden), "a refused stop must say Forbidden");
        assert_eq!(share.state(), ShareState::Ended, "the sending must be off after a refused stop");
        let before = ll_beacon_count(&config, &refused).await;
        skew.fetch_add(60_000, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_secs(12)).await;
        assert_eq!(ll_beacon_count(&config, &refused).await, before, "beacons after a refused stop");
        drop(share);
        syncing.abort();
        syncing_bob.abort();
    }).await.expect("live location stop deadline (280 s)"); });
}

#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run with tools/auth_smoke.py"]
fn disposable_live_location_stop_with_stale_local_copy() {
    use crate::live_location::{ShareDuration, start};
    let config = fixture();
    runtime().block_on(async { tokio::time::timeout(std::time::Duration::from_secs(200), async {
        let clock = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        let position = || Some(ll_fix(45.0, 9.0));
        let settings = || matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500));
        let alice = login(&config, "alice", 98).await.client.clone().unwrap();
        let room_id = ll_room(&config, "ll-probe", 0).await;
        for _ in 0..2 { let _ = alice.sync_once(settings()).await; }
        let room = ll_room_known(&alice, &room_id).await.expect("room known");
        let s1 = start(&room, ShareDuration::Hour1, true, clock, position).await.expect("start 1");
        let mut n = 0;
        while !ll_has_info(&room).await { let _ = alice.sync_once(settings()).await; n += 1; assert!(n < 40, "copy never live"); }
        let first = s1.stop().await;
        n = 0;
        while ll_has_info(&room).await { let _ = alice.sync_once(settings()).await; n += 1; assert!(n < 40, "copy never stopped"); }
        // second share; from here the sync does not run (network gone or long poll stalled)
        let s2 = start(&room, ShareDuration::Hour1, true, clock, position).await.expect("start 2");
        let t = std::time::Instant::now();
        let stopped = s2.stop().await;
        let ms = t.elapsed().as_millis();
        let info = ll_beacon_info(&config, &room_id).await;
        assert!(first.is_ok(), "first stop failed with {first:?}");
        assert!(stopped.is_ok(), "stop with a stale local copy (the previous share, stopped) failed with {stopped:?} after {ms} ms");
        assert_eq!(info["live"], false, "the stop answered Ok but the share is still live on the server: {info}");
    }).await.expect("probe deadline"); });
}

/// Bob's local copy is stuck on a first, stopped share while a second one is live on the server (his sync does not run from then
/// on), so `stop` has to read the server. Returns the room id and the second share.
async fn ll_stale_copy_second_share(config: &serde_json::Value, bob: &matrix_sdk::Client, name: &str) -> (String, crate::live_location::LiveShare) {
    use crate::live_location::{ShareDuration, can_share_in, start};
    let clock = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let position = || Some(ll_fix(45.0, 9.0));
    let settings = || matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500));
    let room_id = ll_room(config, name, 0).await;
    let mut n = 0;
    let room = loop {
        let _ = bob.sync_once(settings()).await;
        if let Some(r) = bob.get_room(&matrix_sdk::ruma::RoomId::parse(&room_id).unwrap()) { if can_share_in(&r).await { break r; } }
        n += 1;
        assert!(n < 40, "room never known");
    };
    let s1 = start(&room, ShareDuration::Hour1, true, clock, position).await.expect("start 1");
    n = 0;
    while !ll_has_info(&room).await { let _ = bob.sync_once(settings()).await; n += 1; assert!(n < 40, "copy never live"); }
    s1.stop().await.expect("first stop");
    n = 0;
    while ll_has_info(&room).await { let _ = bob.sync_once(settings()).await; n += 1; assert!(n < 40, "copy never stopped"); }
    let s2 = start(&room, ShareDuration::Hour1, true, clock, position).await.expect("start 2");
    (room_id, s2)
}

/// The two ways the server can refuse a stop that has to read the server: the PUT is refused (the room raised the level for
/// `beacon_info` and bob's copy does not know), and the GET fails (not a 404). Neither may read as stopped: the answer is an `Err`,
/// the sending is off, and the share is still live on the server (fake coordinates, no positions logged).
// Run: python3 tools/auth_smoke.py --filter disposable_live_location_stop [--server tuwunel]   (on the CT)
#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run with tools/auth_smoke.py"]
fn disposable_live_location_stop_server_path_errors() {
    use crate::{live_location::ShareState, operations::OperationError};
    let config = fixture();
    runtime().block_on(async { tokio::time::timeout(std::time::Duration::from_secs(200), async {
        // PUT refused (403)
        let bob = login(&config, "bob", 99).await.client.clone().unwrap();
        let (room_id, share) = ll_stale_copy_second_share(&config, &bob, "ll-put-refused").await;
        let mut levels = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{room_id}/state/m.room.power_levels"), serde_json::json!({})).await;
        levels["events"]["org.matrix.msc3672.beacon_info"] = serde_json::json!(50);
        levels["events"]["m.beacon_info"] = serde_json::json!(50);
        room_request(&config, "alice", reqwest::Method::PUT, &format!("rooms/{room_id}/state/m.room.power_levels"), levels).await;
        assert_eq!(share.stop().await, Err(OperationError::Forbidden), "a refused PUT must say Forbidden");
        assert_eq!(share.state(), ShareState::Ended, "the sending must be off after a refused stop");
        let live = ll_server_live(&config, &room_id, "@bob:matrix-desktop.test").await;
        assert!(live.contains("live Some(true)"), "the share must still be live on the server: {live}");

        // GET fails (not 404): bob's session is gone, so the read of the server answers 401
        let bob = login(&config, "bob", 100).await.client.clone().unwrap();
        let (room_id, share) = ll_stale_copy_second_share(&config, &bob, "ll-get-fails").await;
        bob.matrix_auth().logout().await.expect("logout");
        assert_eq!(share.stop().await, Err(OperationError::Transport), "a failed GET must be a Transport error, never Ok");
        assert_eq!(share.state(), ShareState::Ended, "the sending must be off after a failed stop");
        let live = ll_server_live(&config, &room_id, "@bob:matrix-desktop.test").await;
        assert!(live.contains("live Some(true)"), "the share must still be live on the server: {live}");
    }).await.expect("server path errors deadline"); });
}
