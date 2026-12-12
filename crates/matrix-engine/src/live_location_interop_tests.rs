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
