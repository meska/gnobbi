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
