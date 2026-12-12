// m.location end to end on a disposable homeserver (Synapse or Tuwunel), plain and encrypted room.
// alice sends through the app's own `location::send` and with the raw shapes other clients (Element) put on the wire; bob reads
// through `RoomSync::open_history`, the app's receive path. Synthetic accounts only.
// Run: python3 tools/auth_smoke.py --filter disposable_location_interop [--server tuwunel]   (on the CT)

fn loc_fix(lat: f64, lon: f64, u: Option<f64>) -> matrix_domain::Fix {
    matrix_domain::Fix::new(lat, lon, u).unwrap()
}

/// What Element sends for a shared pin: body «Location <uri> at <date>», `geo_uri`, the MSC3488 blocks.
fn element_shape(geo: &str, body: &str, asset: &str) -> serde_json::Value {
    serde_json::json!({
        "msgtype": "m.location", "body": body, "geo_uri": geo,
        "org.matrix.msc3488.location": { "uri": geo },
        "org.matrix.msc3488.asset": { "type": asset },
        "org.matrix.msc3488.ts": 1_700_000_000_000_u64,
        "org.matrix.msc1767.text": body,
    })
}

fn near(a: Option<matrix_domain::Fix>, want: Option<(f64, f64, Option<f64>)>) -> bool {
    match (a, want) {
        (None, None) => true,
        (Some(f), Some((lat, lon, u))) => (f.lat - lat).abs() < 1e-9 && (f.lon - lon).abs() < 1e-9 && f.accuracy == u,
        _ => false,
    }
}

/// The decrypted content of `event_id` as bob's client has it (the history already proved the keys arrived).
async fn loc_content(client: &matrix_sdk::Client, room: &str, event_id: &str) -> serde_json::Value {
    let room = client.get_room(&matrix_sdk::ruma::RoomId::parse(room).unwrap()).expect("room known");
    let event = room.event(&matrix_sdk::ruma::EventId::parse(event_id).unwrap(), None).await.expect("event readable");
    let raw: serde_json::Value = serde_json::from_str(event.raw().json().get()).unwrap();
    raw["content"].clone()
}

#[test]
#[ignore = "requires disposable Synapse or Tuwunel; run with tools/auth_smoke.py"]
fn disposable_location_interop_send_and_receive_plain_and_encrypted() {
    use matrix_domain::{AccountId, RoomId, RoomScope};
    let config = fixture();
    runtime().block_on(async { tokio::time::timeout(std::time::Duration::from_secs(280), async {
        let sync_a = crate::room_sync::RoomSync::new(login(&config, "alice", 81).await);
        let (alice, timelines) = sync_a.live_handles_for_test();
        let sync_b = crate::room_sync::RoomSync::new(login(&config, "bob", 82).await);
        let bob = login(&config, "bob", 83).await.client.clone().unwrap();
        let bob_app = sync_b.client().unwrap().clone();
        for c in [&alice, &bob, &bob_app] {
            c.encryption().wait_for_e2ee_initialization_tasks().await;
        }
        let mut failures: Vec<String> = Vec::new();
        for encrypted in [false, true] {
            let tag = if encrypted { "encrypted" } else { "plain" };
            let room = fwd_room(&config, &format!("loc-{tag}"), encrypted).await;
            for _ in 0..2 {
                bob.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
                crate::room_sync::RoomSync::sliding_catch_up(&alice).await.unwrap();
            }
            let scope = RoomScope { account_id: AccountId::new(81), room_id: RoomId::new(&room) };
            // 1. The app sends (accuracy or not, negative, the limits, long decimals, rounding at the pole).
            let sent = [
                loc_fix(45.4642, 9.19, Some(12.3)), loc_fix(41.9028, 12.4964, None), loc_fix(-33.8688, 151.2093, Some(5.)),
                loc_fix(-90., -180., None), loc_fix(90., 180., Some(0.)), loc_fix(0., 0., None),
                loc_fix(-0.0000004, 0.0000004, None), loc_fix(45.123456789012, -9.987654321098, Some(7.01)), loc_fix(89.9999995, 179.9999996, None),
            ];
            for fix in &sent {
                let mut done = Err(crate::operations::OperationError::Unavailable);
                for _ in 0..20 {
                    done = crate::location::send(&alice, &timelines, AccountId::new(81), &scope, fix, false).await;
                    if done.is_ok() { break; }
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
                if let Err(e) = done { failures.push(format!("{tag} app send {fix:?}: {e:?}")); }
            }
            // 2. Raw events as other clients write them.
            let ev = |g: &str, b: &str| element_shape(g, b, "m.self");
            let raw: Vec<(&str, serde_json::Value, Option<(f64, f64, Option<f64>)>, &str)> = vec![
                ("element_with_accuracy", ev("geo:51.5008,-0.1247;u=35", "Location geo:51.5008,-0.1247;u=35 at 2026-11-29 10:00"), Some((51.5008, -0.1247, Some(35.))), ""),
                ("element_no_accuracy", ev("geo:51.5008,-0.1247", "Location geo:51.5008,-0.1247 at 2026-11-29 10:00"), Some((51.5008, -0.1247, None)), ""),
                ("element_named_pin", element_shape("geo:45.4642,9.19", "Il Duomo", "m.pin"), Some((45.4642, 9.19, None)), "Il Duomo"),
                ("name_absent", ev("geo:10,20", ""), Some((10., 20., None)), ""),
                ("limit_north_east", ev("geo:90,180", "geo:90,180"), Some((90., 180., None)), ""),
                ("limit_south_west", ev("geo:-90,-180;u=1", "x"), Some((-90., -180., Some(1.))), "x"),
                ("long_decimals", ev("geo:45.123456789012345678,-9.123456789012345678;u=12.7", ""), Some((45.123456789012345678, -9.123456789012345678, Some(12.7))), ""),
                ("altitude_crs_uppercase", ev("GEO:45.5,9.25,120;crs=WGS84;u=3", "Via Roma"), Some((45.5, 9.25, Some(3.))), "Via Roma"),
                ("comma_decimal_locale", ev("geo:45,4642,9,19", "45,4642, 9,19"), None, "45,4642, 9,19"),
                ("comma_decimal_accuracy", ev("geo:45.4642,9.19;u=12,5", "con virgola"), None, "con virgola"),
                ("not_a_number", ev("geo:abc,def", "non valido"), None, "non valido"),
                ("latitude_out_of_range", ev("geo:91,0", "fuori"), None, "fuori"),
                ("longitude_out_of_range", ev("geo:0,181", "fuori"), None, "fuori"),
                ("other_crs", ev("geo:1,2;crs=epsg:3857", "altro crs"), None, "altro crs"),
                ("not_a_geo_scheme", ev("https://example.org/1,2", "web"), None, "web"),
                ("empty_geo_uri", ev("", "vuoto"), None, "vuoto"),
            ];
            let mut raw_ids: Vec<(&str, String)> = Vec::new();
            for (name, content, _, _) in &raw {
                let room_id = matrix_sdk::ruma::RoomId::parse(&room).unwrap();
                let id = alice.get_room(&room_id).unwrap().send_raw("m.room.message", content.clone()).await.unwrap().response.event_id.as_str().to_owned();
                raw_ids.push((name, id));
            }
            // A location with no geo_uri at all: the event does not deserialize as a message.
            let missing = alice.get_room(&matrix_sdk::ruma::RoomId::parse(&room).unwrap()).unwrap()
                .send_raw("m.room.message", serde_json::json!({"msgtype": "m.location", "body": "senza geo"})).await.unwrap().response.event_id.as_str().to_owned();
            // 3. bob reads through the app's history.
            let hidden = crate::receipts::ReadVisibility { window_focused: false, room_foreground: false, bottom_gap_px: 0.0, public_receipts: true };
            let started = std::time::Instant::now();
            let events = loop {
                let _ = crate::room_sync::RoomSync::sliding_catch_up(&bob_app).await;
                let _ = bob_app.sync_once(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await;
                let (page, _) = sync_b.open_history(crate::ViewRequests::new().start(RoomScope { account_id: AccountId::new(82), room_id: RoomId::new(&room) }).unwrap(), hidden).await.unwrap();
                let seen = page.events.iter().filter(|e| e.location.is_some() || raw_ids.iter().any(|r| r.1 == e.event_id.as_str())).count();
                if seen >= sent.len() + raw_ids.len() || started.elapsed() > std::time::Duration::from_secs(60) { break page.events; }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            };
            let raw_set: Vec<&str> = raw_ids.iter().map(|r| r.1.as_str()).collect();
            println!("LOC {tag} history read after {}s", started.elapsed().as_secs());
            let mut used: Vec<String> = Vec::new();
            for fix in &sent {
                let want = (fix.lat, fix.lon, fix.accuracy.map(f64::ceil));
                let rounded = matrix_domain::Fix::parse(&fix.geo_uri()).unwrap();
                let found = events.iter().find(|e| !raw_set.contains(&e.event_id.as_str()) && !used.contains(&e.event_id.as_str().to_owned()) && near(e.location, Some((rounded.lat, rounded.lon, rounded.accuracy))));
                match found {
                    Some(e) => {
                        used.push(e.event_id.as_str().to_owned());
                        println!("LOC {tag} app {} -> {:?} name={:?}", fix.geo_uri(), e.location, e.body);
                        if !e.body.is_empty() { failures.push(format!("{tag} app {}: name {:?} should be empty", fix.geo_uri(), e.body)); }
                        // Wire shape, as the decrypted event: what Element reads.
                        let c = loc_content(&bob_app, &room, e.event_id.as_str()).await;
                        println!("LOC {tag} wire ok for {}s", started.elapsed().as_secs());
                        let ok = c["msgtype"] == "m.location" && c["geo_uri"] == fix.geo_uri().as_str() && c["body"] == fix.body().as_str()
                            && c["org.matrix.msc3488.location"]["uri"] == fix.geo_uri().as_str() && c["org.matrix.msc3488.asset"]["type"] == "m.self" && c.get("m.relates_to").is_none();
                        if !ok { failures.push(format!("{tag} app {}: wire content {c}", fix.geo_uri())); }
                    }
                    None => failures.push(format!("{tag} app {}: not received as a location (want {want:?})", fix.geo_uri())),
                }
            }
            for ((name, _, want, name_text), (_, id)) in raw.iter().zip(&raw_ids) {
                match events.iter().find(|e| e.event_id.as_str() == id) {
                    Some(e) => {
                        let ok = near(e.location, *want) && e.body == *name_text && !e.utd;
                        println!("LOC {tag} {name} {} location={:?} body={:?}", if ok { "PASS" } else { "FAIL" }, e.location, e.body);
                        if !ok { failures.push(format!("{tag} {name}: location={:?} body={:?}", e.location, e.body)); }
                    }
                    None => failures.push(format!("{tag} {name}: event not in bob's history")),
                }
            }
            match events.iter().find(|e| e.event_id.as_str() == missing) {
                Some(e) => println!("LOC {tag} missing_geo_uri location={:?} body={:?} utd={}", e.location, e.body, e.utd),
                None => println!("LOC {tag} missing_geo_uri: not shown (dropped by the SDK, no crash)"),
            }
            // 4. Encrypted room: the server never sees a location.
            let all = room_request(&config, "bob", reqwest::Method::GET, &format!("rooms/{room}/messages?dir=f&limit=200"), serde_json::json!({})).await;
            let server_sees = all["chunk"].as_array().unwrap().iter().filter(|e| e["content"]["msgtype"] == "m.location").count();
            let ciphertext = all["chunk"].as_array().unwrap().iter().filter(|e| e["type"] == "m.room.encrypted").count();
            println!("LOC {tag} server: {server_sees} plaintext locations, {ciphertext} encrypted events");
            if encrypted && (server_sees != 0 || ciphertext < sent.len() + raw.len()) { failures.push(format!("{tag}: the server holds {server_sees} plaintext locations / {ciphertext} ciphertexts")); }
            if !encrypted && server_sees < sent.len() + raw.len() { failures.push(format!("{tag}: the server holds only {server_sees} locations")); }
        }
        assert!(failures.is_empty(), "location interop findings:\n{}", failures.join("\n"));
    }).await.expect("location interop deadline (280 s)"); });
}
