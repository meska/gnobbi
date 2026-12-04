// Room-list previews fall back to the last visible message after a location is redacted.
// Exercise live sync and the same client's persistent store, using made-up coordinates.
// Run on a disposable homeserver: python3 tools/auth_smoke.py --filter disposable_redacted_

const RP_PHRASE: &str = "disposable redacted preview phrase";
const RP_BEFORE: &str = "visible before";

fn rp_ok(preview: &Option<String>) -> bool {
    preview.as_deref() == Some(RP_BEFORE)
}

/// Room with bob and the text `RP_BEFORE` already in it; alice's persistent session on it.
async fn rp_setup(config: &serde_json::Value, name: &str, account: u64) -> (String, crate::room_sync::RoomSync) {
    let id = ll_room(config, name, 0).await;
    room_request(config, "bob", reqwest::Method::PUT, &format!("rooms/{id}/send/m.room.message/rp-before"), serde_json::json!({"msgtype": "m.text", "body": RP_BEFORE})).await;
    let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap();
    let session = AccountStore::create(root, AccountId::new(account)).unwrap()
        .password_login_with_http(HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(), "@alice:matrix-desktop.test", config["alice_password"].as_str().unwrap(), RP_PHRASE, http(config))
        .await.unwrap();
    (id, crate::room_sync::RoomSync::new(session))
}

/// Sliding rounds (the first one after `action`) until the room's preview satisfies `until` or 5 rounds pass; the last preview seen.
async fn rp_preview(sync: &mut crate::room_sync::RoomSync, room: &str, action: impl std::future::Future<Output = ()>, until: impl Fn(&Option<String>) -> bool, last: &mut Option<String>) {
    use crate::RoomListDiff;
    let mut batch = sync.sliding_round_after(action).await.unwrap();
    for round in 0..5 {
        for change in batch {
            if let RoomListDiff::Upsert(r) = change && r.scope.room_id.as_str() == room {
                *last = r.info.preview.clone();
            }
        }
        if until(last) || round == 4 { return; }
        batch = sync.sliding_round().await.unwrap();
    }
}

/// The room's preview after `send` (bob's location events) and the deletion of the ids it returns: with the app open (the redaction
/// arrives by sync) or closed (`offline`: the redaction is only on the server when the app reopens), then after a restart from the store.
async fn rp_scenario(config: &serde_json::Value, name: &str, account: u64, offline: bool, send: impl AsyncFn(&str) -> Vec<String>) {
    let (room, mut sync) = rp_setup(config, name, account).await;
    let mut last = None;
    rp_preview(&mut sync, &room, async {}, |p| p.as_deref() == Some(RP_BEFORE), &mut last).await;
    assert_eq!(last.as_deref(), Some(RP_BEFORE), "{name}: setup, the text must be the preview");
    let ids = send(&room).await;
    rp_preview(&mut sync, &room, async {}, |p| p.as_deref() != Some(RP_BEFORE), &mut last).await;
    let shown = last.clone();
    assert!(matches!(shown.as_deref(), Some("Location" | "Made-up place")), "{name}: expected the location before deletion, got {shown:?}");
    let delete = async { for (n, id) in ids.iter().enumerate() {
        room_request(config, "bob", reqwest::Method::PUT, &format!("rooms/{room}/redact/{id}/rp-del-{n}"), serde_json::json!({})).await;
    } };
    if offline {
        drop(sync);
        delete.await;
    } else {
        rp_preview(&mut sync, &room, delete, rp_ok, &mut last).await;
        assert_eq!(last.as_deref(), Some(RP_BEFORE), "{name}: room list after live redaction (before: {shown:?})");
        drop(sync);
    }
    if offline {
        let mut sync = rp_restore(config, account).await;
        let mut last = None;
        rp_preview(&mut sync, &room, async {}, rp_ok, &mut last).await;
        assert_eq!(last.as_deref(), Some(RP_BEFORE), "{name}: room list after catch-up (before: {shown:?})");
    } else {
        rp_assert_saved(config, account, &room).await;
    }
}

async fn rp_restore(config: &serde_json::Value, account: u64) -> crate::room_sync::RoomSync {
    let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap();
    let session = AccountStore::open(root, AccountId::new(account)).unwrap().restore_with_http(RP_PHRASE, http(config)).await.unwrap();
    crate::room_sync::RoomSync::new(session)
}

async fn rp_assert_saved(config: &serde_json::Value, account: u64, room: &str) {
    let batch = rp_restore(config, account).await.saved_batch().await.unwrap();
    let cached = batch.iter().find_map(|diff| match diff {
        crate::RoomListDiff::Upsert(row) if row.scope.room_id.as_str() == room => Some(row),
        _ => None,
    }).expect("room in the persistent store before sync");
    assert_eq!(cached.info.preview.as_deref(), Some(RP_BEFORE), "first room list from cache");
    assert!(!cached.info.preview_is_label);
}

async fn rp_send(config: &serde_json::Value, room: &str, kind: &str, txn: &str, body: serde_json::Value) -> String {
    room_request(config, "bob", reqwest::Method::PUT, &format!("rooms/{room}/send/{kind}/{txn}"), body).await["event_id"].as_str().unwrap().to_owned()
}

/// bob's `beacon_info` (state, `live` as given) and the id of the event that carries it.
async fn rp_beacon_info(config: &serde_json::Value, room: &str, live: bool) -> String {
    rp_beacon_state(config, room, live, 1_700_000_000_000).await
}

async fn rp_beacon_state(config: &serde_json::Value, room: &str, live: bool, timestamp: u64) -> String {
    let body = serde_json::json!({"description": "Made-up share", "live": live, "timeout": 900_000, "org.matrix.msc3488.ts": timestamp, "org.matrix.msc3488.asset": {"type": "m.self"}});
    room_request(config, "bob", reqwest::Method::PUT, &format!("rooms/{room}/state/org.matrix.msc3672.beacon_info/@bob:matrix-desktop.test"), body).await["event_id"].as_str().unwrap().to_owned()
}

async fn rp_beacon(config: &serde_json::Value, room: &str, info: &str) -> String {
    let body = serde_json::json!({"m.relates_to": {"rel_type": "m.reference", "event_id": info}, "org.matrix.msc3488.location": {"uri": "geo:45.000000,9.000000"}, "org.matrix.msc3488.ts": 1_700_000_001_000_u64});
    rp_send(config, room, "org.matrix.msc3672.beacon", "rp-beacon", body).await
}

/// bob's events for a case: `place` an m.location; `live` a share and a beacon; `share` the same, only the share deleted; `ended` also ended.
/// The ids come back in the order bob deletes them.
async fn rp_events(config: &serde_json::Value, room: &str, case: &str) -> Vec<String> {
    if case == "place" {
        return vec![rp_send(config, room, "m.room.message", "rp-loc", serde_json::json!({"msgtype": "m.location", "body": "Made-up place", "geo_uri": "geo:45.000000,9.000000"})).await];
    }
    let info = rp_beacon_info(config, room, true).await;
    let beacon = rp_beacon(config, room, &info).await;
    match case {
        "live" => vec![beacon, info],
        "share" => vec![info],
        "start-only" => {
            rp_beacon_info(config, room, false).await;
            vec![info]
        }
        "stop-only" => vec![rp_beacon_info(config, room, false).await],
        _ => vec![beacon, rp_beacon_info(config, room, false).await, info],
    }
}

macro_rules! rp_test {
    ($name:ident, $account:expr, $offline:expr, $case:expr) => {
        #[test]
        #[ignore = "requires disposable Synapse or Tuwunel; run with tools/auth_smoke.py"]
        fn $name() {
            let config = fixture();
            runtime().block_on(async { tokio::time::timeout(std::time::Duration::from_secs(280), async {
                rp_scenario(&config, stringify!($name), $account, $offline, async |room| rp_events(&config, room, $case).await).await;
            }).await.expect("redacted location preview deadline (280 s)"); });
        }
    };
}

rp_test!(disposable_redacted_open_location, 93, false, "place");
rp_test!(disposable_redacted_closed_location, 94, true, "place");
rp_test!(disposable_redacted_open_live_location, 95, false, "live");
rp_test!(disposable_redacted_closed_live_location, 96, true, "live");
rp_test!(disposable_redacted_open_live_location_share_only, 97, false, "share");
rp_test!(disposable_redacted_open_ended_live_location, 98, false, "ended");
rp_test!(disposable_redacted_closed_ended_live_location, 99, true, "ended");
rp_test!(disposable_redacted_partial_start, 100, false, "start-only");
rp_test!(disposable_redacted_partial_stop, 101, true, "stop-only");

#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run with tools/auth_smoke.py"]
fn disposable_redacted_live_preserves_other_sessions() {
    let config = fixture();
    runtime().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(180), async {
            let (id, mut sync) = rp_setup(&config, "separate-shares", 103).await;
            let mut preview = None;
            rp_preview(&mut sync, &id, async {}, rp_ok, &mut preview).await;
            let room = sync.client().unwrap().get_room(&matrix_sdk::ruma::RoomId::parse(&id).unwrap()).unwrap();
            let oldest = rp_beacon_info(&config, &id, true).await;
            let started_at = 1_700_000_010_000;
            let start = rp_beacon_state(&config, &id, true, started_at).await;
            let sample = rp_beacon(&config, &id, &start).await;
            let stop = rp_beacon_state(&config, &id, false, started_at).await;
            let is_latest = |expected: &str| room.latest_event().event_id().is_some_and(|id| id.as_str() == expected);
            let delete = async |target: &str| {
                room_request(&config, "bob", reqwest::Method::PUT,
                    &format!("rooms/{id}/redact/{target}/rp-{target}"), serde_json::json!({})).await;
            };
            rp_preview(&mut sync, &id, async {}, |_| is_latest(&stop), &mut preview).await;
            assert!(is_latest(&stop), "stopping a live share keeps it visible");
            rp_preview(&mut sync, &id, delete(&sample), |_| is_latest(&stop), &mut preview).await;
            assert!(is_latest(&stop), "redacting a sample must not remove the share");
            rp_preview(&mut sync, &id, delete(&stop), |_| is_latest(&oldest), &mut preview).await;
            assert!(is_latest(&oldest), "redacting a stop must not hide an unrelated older share");
            assert_eq!(preview.as_deref(), Some("Location"));
            drop(room);
            drop(sync);

            // Invalidate the stored preview so the selector must consult the cache again.
            let mut sync = rp_restore(&config, 103).await;
            rp_preview(&mut sync, &id, delete(&oldest), rp_ok, &mut preview).await;
            assert_eq!(preview.as_deref(), Some(RP_BEFORE), "the observed pair survives reopening");
        }).await.expect("separate live shares deadline");
    });
}

#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run with tools/auth_smoke.py"]
fn disposable_redacted_own_location() {
    // Like the account worker, leave room for the SDK send queue's debug futures.
    std::thread::Builder::new().stack_size(16 << 20)
        .spawn(rp_own_location).unwrap().join().unwrap();
}

fn rp_own_location() {
    let config = fixture();
    runtime().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(150), async {
            use matrix_sdk::ruma::events::location::AssetType;
            use matrix_sdk_base::latest_event::LatestEventValue;
            let (id, mut sync) = rp_setup(&config, "own-location", 102).await;
            let fix = ll_fix(45.0, 9.0);
            let mut preview = None;
            rp_preview(&mut sync, &id, async {}, rp_ok, &mut preview).await;
            let (client, timelines) = sync.live_handles_for_test();
            client.encryption().wait_for_e2ee_initialization_tasks().await;
            client.send_queue().set_enabled(true).await;
            let room = client.get_room(&matrix_sdk::ruma::RoomId::parse(&id).unwrap()).unwrap();
            assert!(client.access_token().unwrap() != config["alice_token"].as_str().unwrap(), "distinct fixture sessions");
            let timeline = timelines.get(&room).await.unwrap();
            let body = fix.body();
            for (live, second_device) in [(false, false), (false, true), (true, false), (true, true)] {
                let expected = if live { "Location" } else { body.as_str() };
                if live {
                    let start = room.start_live_location_share(900_000, None).await.unwrap().event_id;
                    rp_preview(&mut sync, &id, async {}, |_| room.latest_event().event_id().as_ref() == Some(&start), &mut preview).await;
                    let stop = room.stop_live_location_share().await.unwrap().event_id;
                    rp_preview(&mut sync, &id, async {}, |_| room.latest_event().event_id().as_ref() == Some(&stop), &mut preview).await;
                    assert_eq!(room.latest_event().event_id(), Some(stop));
                } else {
                    rp_preview(&mut sync, &id, async {
                        timeline.send_location(body.clone(), fix.geo_uri(), None, None, Some(AssetType::Self_), None).await.unwrap();
                    }, |p| p.as_deref() == Some(expected) && matches!(room.latest_event(), LatestEventValue::Remote(_)), &mut preview).await;
                }
                assert_eq!(preview.as_deref(), Some(expected));
                let latest = room.latest_event();
                assert!(matches!(latest, LatestEventValue::Remote(_)), "sync must confirm the new location");
                let event_id = latest.event_id().expect("server-confirmed location");
                rp_preview(&mut sync, &id, async {
                    if second_device {
                        room_request(&config, "alice", reqwest::Method::PUT,
                            &format!("rooms/{id}/redact/{event_id}/other-device-{live}"), serde_json::json!({})).await;
                    } else {
                        room.redact(&event_id, None, None).await.unwrap();
                    }
                }, rp_ok, &mut preview).await;
                assert_eq!(preview.as_deref(), Some(RP_BEFORE), "live: {live}; second device: {second_device}");
            }
            drop((timeline, timelines, room, client, sync));
            rp_assert_saved(&config, 102, &id).await;
        }).await.expect("own location preview deadline");
    });
}
