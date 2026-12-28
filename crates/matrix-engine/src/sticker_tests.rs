/// A sticker on the room's send queue, as the app sends it; waits for the server.
async fn send_sticker(client: &matrix_sdk::Client, account: matrix_domain::AccountId, scope: &matrix_domain::RoomScope, sticker: &crate::stickers::Sticker) -> Result<matrix_domain::EventId, crate::sending::SendError> {
    let request = crate::sending::SendRequest { scope: scope.clone(), transaction_id: crate::sending::fresh_transaction_id(), body: String::new(), attachment: None, poll: None, mentions: Vec::new(), sticker: Some(crate::sending::StickerSend { sticker: sticker.clone(), thread: None }) };
    crate::sending::send_text(client, account, &request).await
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_sticker_pack_is_listed_and_sent_with_the_plain_url_in_plain_and_encrypted_rooms() {
    use crate::stickers::{Sticker, packs};
    runtime().block_on(async {
        let config = fixture();
        let alice = login(&config, "alice", 300).await;
        let account = alice.account_id();
        let client = alice.client.unwrap();
        let pack = serde_json::json!({"images": {"ciao": {"url": "mxc://matrix-desktop.test/ciaoSticker1", "body": "Ciao", "info": {"mimetype": "image/png", "w": 64, "h": 64}}},
            "pack": {"display_name": "Prova", "usage": ["sticker"]}});
        let encryption = serde_json::json!({"type": "m.room.encryption", "state_key": "", "content": {"algorithm": "m.megolm.v1.aes-sha2"}});
        let mut rooms = Vec::new();
        for (name, encrypted) in [("sticker-plain", false), ("sticker-enc", true)] {
            let mut state = vec![serde_json::json!({"type": "m.room.image_pack", "state_key": "p1", "content": pack})];
            if encrypted { state.push(encryption.clone()); }
            let made = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": name, "visibility": "private", "initial_state": state})).await;
            rooms.push(made["room_id"].as_str().unwrap().to_owned());
        }
        // The plain room's pack is also enabled for the account (`m.image_pack.rooms`), so it must be listed once.
        room_request(&config, "alice", reqwest::Method::PUT, "user/@alice:matrix-desktop.test/account_data/m.image_pack.rooms",
            serde_json::json!({"rooms": {rooms[0].clone(): {"p1": {}}}})).await;
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        for (i, id) in rooms.iter().enumerate() {
            let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(id) };
            let listed = packs(&client, account, &scope).await.unwrap();
            // Only the pack enabled by the account (the plain room's) is listed, in both rooms; the other room's own pack is not synced.
            assert_eq!(listed.len(), 1, "room {i}: {:?}", listed.iter().map(|p| &p.id).collect::<Vec<_>>());
            let sticker: &Sticker = &listed[0].stickers[0];
            assert_eq!((listed[0].name.as_str(), sticker.body.as_str(), sticker.mimetype.as_deref()), ("Prova", "Ciao", Some("image/png")));
            let event = send_sticker(&client, account, &scope, sticker).await.expect("sticker sent");
            let raw = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{id}/event/{}", event.as_str()), serde_json::json!({})).await;
            if i == 0 {
                assert_eq!(raw["type"], "m.sticker");
                assert_eq!(raw["content"]["url"], "mxc://matrix-desktop.test/ciaoSticker1");
                assert!(raw["content"].get("file").is_none());
            } else {
                // Megolm hides the event; the url inside is the pack's, no new upload happened.
                assert_eq!(raw["type"], "m.room.encrypted");
            }
        }
        eprintln!("STICKER ok");
    });
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_sticker_made_from_a_picture_is_a_synced_pack_and_reaches_a_second_account() {
    use crate::stickers::{PackEdit, edit, packs, prepare};
    runtime().block_on(async {
        let config = fixture();
        let rooms_path = "user/@alice:matrix-desktop.test/account_data/m.image_pack.rooms";
        room_request(&config, "alice", reqwest::Method::PUT, rooms_path, serde_json::json!({"rooms": {}})).await;
        let alice = login(&config, "alice", 301).await;
        let account = alice.account_id();
        let client = alice.client.unwrap();
        let made = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "sticker-bob", "visibility": "private", "invite": ["@bob:matrix-desktop.test"]})).await;
        let room = made["room_id"].as_str().unwrap().to_owned();
        room_request(&config, "bob", reqwest::Method::POST, &format!("rooms/{room}/join"), serde_json::json!({})).await;
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(&room) };
        for code in ["gatto", "cane"] {
            let ready = prepare(300, 200, &[200u8; 300 * 200 * 4], false).unwrap();
            edit(&client, PackEdit::Add { pack: None, default_name: "Miei".into(), shortcode: code.into(), png: ready.png, side: ready.side }).await.expect("sticker added");
            crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        }
        // One pack, both stickers: the second add found the pack of the first.
        let listed = packs(&client, account, &scope).await.unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        let pack = &listed[0];
        assert_eq!((pack.name.as_str(), pack.own, pack.enabled, pack.stickers.len()), ("Miei", true, true, 2));
        let (library, key) = pack.id.split_once('/').unwrap();
        let data = room_request(&config, "alice", reqwest::Method::GET, rooms_path, serde_json::json!({})).await;
        assert!(data["rooms"][library][key].is_object(), "{data}");
        let state = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{library}/state/m.room.image_pack/{key}"), serde_json::json!({})).await;
        assert_eq!((state["pack"]["usage"][0].as_str(), state["images"]["gatto"]["info"]["w"].as_u64()), (Some("sticker"), Some(300)));
        // Bob, in the chat room only, reads the sticker event with the pack's url.
        let sticker = pack.stickers.iter().find(|s| s.shortcode == "gatto").unwrap();
        let event = send_sticker(&client, account, &scope, sticker).await.expect("sticker sent");
        let raw = room_request(&config, "bob", reqwest::Method::GET, &format!("rooms/{room}/event/{}", event.as_str()), serde_json::json!({})).await;
        assert_eq!((raw["type"].as_str(), raw["content"]["url"].as_str(), raw["content"]["body"].as_str()), (Some("m.sticker"), Some(sticker.url.as_str()), Some("gatto")));
        assert_eq!((raw["content"]["info"]["w"].as_u64(), raw["content"]["info"]["mimetype"].as_str()), (Some(300), Some("image/png")));
        // A pack of another room is imported by room id; a room that cannot be read is refused.
        let other = serde_json::json!({"images": {"ciao": {"url": sticker.url}}, "pack": {"display_name": "Altro"}});
        let shared = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "sticker-altro", "initial_state": [{"type": "m.room.image_pack", "state_key": "x", "content": other}]})).await;
        let hidden = room_request(&config, "bob", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "sticker-bob-solo"})).await;
        edit(&client, PackEdit::Import { room: shared["room_id"].as_str().unwrap().into() }).await.expect("imported");
        assert_eq!(edit(&client, PackEdit::Import { room: hidden["room_id"].as_str().unwrap().into() }).await, Err(crate::operations::OperationError::Forbidden));
        // Second pack, move, rename, remove, disable, delete.
        edit(&client, PackEdit::Create { name: "Secondo".into() }).await.expect("created");
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let listed = packs(&client, account, &scope).await.unwrap();
        assert_eq!(listed.len(), 3, "{listed:?}");
        let second = listed.iter().find(|p| p.name == "Secondo").unwrap().id.clone();
        assert!(!second.starts_with(library), "the second pack has a room of its own");
        edit(&client, PackEdit::Move { pack: pack.id.clone(), shortcode: "cane".into(), to: second.clone() }).await.expect("moved");
        edit(&client, PackEdit::Rename { pack: second.clone(), name: "Animali".into() }).await.expect("renamed");
        edit(&client, PackEdit::Remove { pack: pack.id.clone(), shortcode: "gatto".into() }).await.expect("removed");
        edit(&client, PackEdit::Enable { pack: format!("{}/x", shared["room_id"].as_str().unwrap()), on: false }).await.expect("disabled");
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let listed = packs(&client, account, &scope).await.unwrap();
        let shape: Vec<_> = listed.iter().map(|p| (p.name.as_str(), p.stickers.iter().map(|s| s.shortcode.as_str()).collect::<Vec<_>>())).collect();
        assert_eq!(shape, [("Miei", vec![]), ("Animali", vec!["cane"])]);
        edit(&client, PackEdit::Delete { pack: second }).await.expect("deleted");
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        assert_eq!(packs(&client, account, &scope).await.unwrap().len(), 1);
        eprintln!("STICKER PACKS ok");
    });
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_sticker_delete_keeps_the_pack_when_closing_its_room_fails() {
    use crate::stickers::{PackEdit, edit, packs};
    runtime().block_on(async {
        let config = fixture();
        // A pack room of version 11: there the creator can lower her own level (from version 12 on she cannot).
        let content = serde_json::json!({"images": {}, "pack": {"display_name": "Aperto"}});
        let made = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"room_version": "11", "initial_state": [{"type": "m.room.image_pack", "state_key": "", "content": content}]})).await;
        let room = made["room_id"].as_str().unwrap().to_owned();
        let pack = format!("{room}/");
        let data = "user/@alice:matrix-desktop.test/account_data";
        room_request(&config, "alice", reqwest::Method::PUT, &format!("{data}/chat.gnobbi.pack_rooms"), serde_json::json!({"rooms": [room]})).await;
        room_request(&config, "alice", reqwest::Method::PUT, &format!("{data}/m.image_pack.rooms"), serde_json::json!({"rooms": {room.clone(): {"": {}}}})).await;
        let alice = login(&config, "alice", 303).await;
        let account = alice.account_id();
        let client = alice.client.unwrap();
        let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(&room) };
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        edit(&client, PackEdit::Share { pack: pack.clone(), on: true }).await.expect("shared");
        // The pack can still be written, but no longer the room's history visibility and join rule: closing fails.
        let path = format!("rooms/{room}/state/m.room.power_levels/");
        let mut levels = room_request(&config, "alice", reqwest::Method::GET, &path, serde_json::json!({})).await;
        levels["users"] = serde_json::json!({"@alice:matrix-desktop.test": 50});
        levels["events"] = serde_json::json!({"m.room.image_pack": 50, "m.room.history_visibility": 100, "m.room.join_rules": 100});
        room_request(&config, "alice", reqwest::Method::PUT, &path, levels).await;
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        assert_eq!(edit(&client, PackEdit::Delete { pack: pack.clone() }).await, Err(crate::operations::OperationError::Forbidden));
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let listed = packs(&client, account, &scope).await.unwrap();
        assert!(listed.len() == 1 && listed[0].id == pack, "the pack stays, to be retried: {listed:?}");
        // A pack that cannot be shared (its room is not a pack room) has nothing to close and is still deleted.
        let chat = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"initial_state": [{"type": "m.room.image_pack", "state_key": "x", "content": content}]})).await;
        let chat = chat["room_id"].as_str().unwrap().to_owned();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        edit(&client, PackEdit::Delete { pack: format!("{chat}/x") }).await.expect("deleted");
    });
}

#[test]
#[ignore = "requires disposable Synapse: STICKER_URL, users alice and bob with STICKER_PASSWORD"]
fn disposable_sticker_library_never_shows_in_the_room_list_but_others_do() {
    use crate::{RoomListDiff, room_sync::RoomSync, stickers::{PackEdit, edit, forget_made}};
    use matrix_sdk::config::SyncSettings;
    let (url, password) = (std::env::var("STICKER_URL").unwrap(), std::env::var("STICKER_PASSWORD").unwrap());
    runtime().block_on(async {
        let login = |who: &'static str| {
            let (url, password) = (url.clone(), password.clone());
            async move {
                let c = matrix_sdk::Client::builder().homeserver_url(url).build().await.unwrap();
                c.matrix_auth().login_username(who, &password).send().await.unwrap();
                c
            }
        };
        let sync = |c: &matrix_sdk::Client| {
            let c = c.clone();
            async move { c.sync_once(SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await.unwrap(); }
        };
        let (alice, bob) = (login("alice").await, login("bob").await);
        let tag = std::process::id();
        // bob's room with a sticker pack, alice joined and enabled it; alice's plain room.
        let pack = serde_json::json!({"images": {}, "pack": {"display_name": "Di bob", "usage": ["sticker"]}});
        let mut request = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
        request.name = Some(format!("bob-pack-{tag}"));
        request.initial_state = vec![matrix_sdk::ruma::serde::Raw::from_json(serde_json::value::to_raw_value(&serde_json::json!({"type": "m.room.image_pack", "state_key": "b", "content": pack})).unwrap())];
        request.invite = vec![alice.user_id().unwrap().to_owned()];
        let shared = bob.create_room(request).await.unwrap();
        alice.join_room_by_id(shared.room_id()).await.unwrap();
        let mut plain = matrix_sdk::ruma::api::client::room::create_room::v3::Request::new();
        plain.name = Some(format!("plain-{tag}"));
        let plain = alice.create_room(plain).await.unwrap();
        sync(&alice).await;
        edit(&alice, PackEdit::Enable { pack: format!("{}/b", shared.room_id()), on: true }).await.unwrap();
        let ready = crate::stickers::prepare(64, 64, &[200u8; 64 * 64 * 4], false).unwrap();
        edit(&alice, PackEdit::Add { pack: None, default_name: "Miei".into(), shortcode: "uno".into(), png: ready.png, side: ready.side }).await.unwrap();
        // The library is the enabled room alice created, as `library` finds it.
        let data = alice.account().fetch_account_data(matrix_sdk::ruma::events::GlobalAccountDataEventType::from("m.image_pack.rooms")).await.unwrap().unwrap();
        let data: serde_json::Value = serde_json::from_str(data.json().get()).unwrap();
        let library = data["rooms"].as_object().unwrap().keys().find(|k| *k != shared.room_id().as_str()).cloned().expect("library enabled");

        let listed = |diffs: Vec<RoomListDiff>| -> Vec<String> { diffs.into_iter().filter_map(|d| match d { RoomListDiff::Upsert(r) => Some(r.scope.room_id.as_str().to_owned()), _ => None }).collect() };
        let mut room_sync = RoomSync::from_client(matrix_domain::AccountId::new(1), alice.clone());
        // Right after the creation, before any sync brought its state or the account data.
        let early = listed(room_sync.saved_batch().await.unwrap());
        assert!(!early.contains(&library), "library flashes before the sync: {early:?}");
        sync(&alice).await;
        let after = listed(room_sync.saved_batch().await.unwrap());
        let all: Vec<_> = early.iter().chain(&after).collect();
        assert!(!all.iter().any(|id| **id == library), "library listed: {all:?}");
        assert!(all.iter().any(|id| **id == plain.room_id().as_str()) && all.iter().any(|id| **id == shared.room_id().as_str()), "normal rooms missing: {all:?}");
        // A restart: no memory of the creation, only the synced account data and create event.
        forget_made();
        let again = login("alice").await;
        sync(&again).await;
        let fresh = listed(RoomSync::from_client(matrix_domain::AccountId::new(1), again).saved_batch().await.unwrap());
        assert!(!fresh.contains(&library) && fresh.iter().any(|id| id == plain.room_id().as_str()) && fresh.iter().any(|id| id == shared.room_id().as_str()), "{fresh:?}");
        eprintln!("STICKER LIBRARY HIDDEN ok");
    });
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_gif_goes_out_animated_and_joins_the_stickers_with_its_mxc() {
    use crate::{sending::{Attachment, SendRequest, fresh_transaction_id, send_text, tests::two_frame_gif}, stickers::{PackEdit, edit, packs}};
    runtime().block_on(async {
        let config = fixture();
        let rooms_path = "user/@alice:matrix-desktop.test/account_data/m.image_pack.rooms";
        room_request(&config, "alice", reqwest::Method::PUT, rooms_path, serde_json::json!({"rooms": {}})).await;
        let alice = login(&config, "alice", 302).await;
        let account = alice.account_id();
        let client = alice.client.unwrap();
        let made = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "gif-room", "visibility": "private"})).await;
        let room = made["room_id"].as_str().unwrap().to_owned();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(&room) };
        let gif = two_frame_gif(400, 300);
        let request = SendRequest { sticker: None, scope: scope.clone(), transaction_id: fresh_transaction_id(), body: String::new(), attachment: Some(Attachment { filename: "gatto felice.gif".into(), data: gif.clone(), voice: None, ..Default::default() }), poll: None, mentions: Vec::new() };
        let sent = send_text(&client, account, &request).await.expect("gif sent");
        let event = |id: String| { let (config, room) = (config.clone(), room.clone()); async move { room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{room}/event/{id}"), serde_json::json!({})).await } };
        let raw = event(sent.as_str().to_owned()).await;
        let content = &raw["content"];
        let url = content["url"].as_str().unwrap().to_owned();
        println!("GIF_EVENT {}", serde_json::json!({"msgtype": content["msgtype"], "url": url, "info": content["info"]}));
        assert_eq!((content["msgtype"].as_str(), content["info"]["mimetype"].as_str()), (Some("m.image"), Some("image/gif")));
        assert_eq!((content["info"]["w"].as_u64(), content["info"]["h"].as_u64(), content["info"]["size"].as_u64()), (Some(400), Some(300), Some(gif.len() as u64)));
        assert_eq!((content["info"]["thumbnail_info"]["mimetype"].as_str(), content["info"]["thumbnail_info"]["w"].as_u64()), (Some("image/png"), Some(320)));
        assert!(content["info"]["thumbnail_url"].as_str().is_some_and(|u| u.starts_with("mxc://") && u != url));
        // The server holds the original bytes, unchanged.
        let stored = client.media().get_media_content(&matrix_sdk::media::MediaRequestParameters { source: matrix_sdk::ruma::events::room::MediaSource::Plain(url.as_str().into()), format: matrix_sdk::media::MediaFormat::File }, false).await.unwrap();
        assert_eq!(stored, gif);
        // «Add to my stickers»: same mxc and mimetype, no new upload; then sent as a sticker.
        edit(&client, PackEdit::AddMessage { pack: None, default_name: "Miei".into(), room: room.clone(), event: sent.as_str().to_owned(), gif: true }).await.expect("gif added");
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let listed = packs(&client, account, &scope).await.unwrap();
        let sticker = listed.iter().flat_map(|p| &p.stickers).find(|s| s.shortcode == "gatto_felice").expect("sticker in the pack").clone();
        assert!(listed.iter().any(|p| crate::stickers::is_gif_pack(&p.id) && p.stickers.iter().any(|s| s.url == sticker.url)), "an animated message goes to the GIF pack");
        assert_eq!((sticker.url.as_str(), sticker.mimetype.as_deref(), sticker.width, sticker.size), (url.as_str(), Some("image/gif"), Some(400), Some(gif.len() as u32)));
        let as_sticker = send_sticker(&client, account, &scope, &sticker).await.expect("sticker sent");
        let raw = event(as_sticker.as_str().to_owned()).await;
        println!("GIF_STICKER {}", serde_json::json!({"type": raw["type"], "url": raw["content"]["url"], "info": raw["content"]["info"]}));
        assert_eq!((raw["type"].as_str(), raw["content"]["url"].as_str(), raw["content"]["info"]["mimetype"].as_str()), (Some("m.sticker"), Some(url.as_str()), Some("image/gif")));
        // The room timeline (/messages) shows both with the same mxc.
        let messages = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{room}/messages?dir=b&limit=10"), serde_json::json!({})).await;
        let urls: Vec<_> = messages["chunk"].as_array().unwrap().iter().filter(|e| e["type"] == "m.sticker" || e["content"]["msgtype"] == "m.image").map(|e| (e["type"].as_str().unwrap().to_owned(), e["content"]["url"].as_str().unwrap().to_owned(), e["content"]["info"]["mimetype"].as_str().unwrap().to_owned())).collect();
        println!("GIF_MESSAGES {urls:?}");
        assert!(urls.len() == 2 && urls.iter().all(|(_, u, m)| u == &url && m == "image/gif"), "{urls:?}");
    });
}

/// A GIF of a few MB (noise does not compress): 30 frames of 480x360.
fn big_noise_gif() -> Vec<u8> {
    use image::{Delay, Frame, RgbaImage, codecs::gif};
    let mut out = Vec::new();
    {
        let mut enc = gif::GifEncoder::new_with_speed(&mut out, 30);
        enc.set_repeat(gif::Repeat::Infinite).unwrap();
        let mut x = 0x1234_5678_u32;
        for _ in 0..30 {
            let px: Vec<u8> = (0..480 * 360 * 4).map(|i| { x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); if i % 4 == 3 { 255 } else { (x >> 24) as u8 } }).collect();
            enc.encode_frame(Frame::from_parts(RgbaImage::from_raw(480, 360, px).unwrap(), 0, 0, Delay::from_numer_denom_ms(50, 1))).unwrap();
        }
    }
    out
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_big_gif_joins_the_stickers_from_plain_and_encrypted_rooms_and_errors_are_specific() {
    use crate::{operations::OperationError, sending::{Attachment, SendRequest, fresh_transaction_id, send_text}, stickers::{PackEdit, edit, packs}};
    runtime().block_on(async {
        let config = fixture();
        room_request(&config, "alice", reqwest::Method::PUT, "user/@alice:matrix-desktop.test/account_data/m.image_pack.rooms", serde_json::json!({"rooms": {}})).await;
        let alice = login(&config, "alice", 303).await;
        let account = alice.account_id();
        let client = alice.client.unwrap();
        let gif = big_noise_gif();
        println!("BIG_GIF bytes={}", gif.len());
        assert!(gif.len() > 2 << 20, "the test GIF must be a few MB");
        let encryption = serde_json::json!({"type": "m.room.encryption", "state_key": "", "content": {"algorithm": "m.megolm.v1.aes-sha2"}});
        for (kind, state) in [("plain", vec![]), ("enc", vec![encryption])] {
            let made = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": format!("big-gif-{kind}"), "visibility": "private", "initial_state": state})).await;
            let room = made["room_id"].as_str().unwrap().to_owned();
            crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
            let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(&room) };
            let send_file = |name: &str, data: Vec<u8>| {
                let request = SendRequest { sticker: None, scope: scope.clone(), transaction_id: fresh_transaction_id(), body: String::new(), attachment: Some(Attachment { filename: name.into(), data, voice: None, ..Default::default() }), poll: None, mentions: Vec::new() };
                let client = client.clone();
                async move { send_text(&client, account, &request).await.expect("sent") }
            };
            let sent = send_file(&format!("grande {kind}.gif"), gif.clone()).await;
            edit(&client, PackEdit::AddMessage { pack: None, default_name: "Miei".into(), room: room.clone(), event: sent.as_str().to_owned(), gif: false }).await.unwrap_or_else(|e| panic!("{kind}: big gif not added: {e:?}"));
            crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
            let listed = packs(&client, account, &scope).await.unwrap();
            let added = listed.iter().flat_map(|p| &p.stickers).find(|s| s.shortcode == format!("grande_{kind}")).unwrap_or_else(|| panic!("{kind}: sticker not in the pack")).clone();
            println!("BIG_GIF_STICKER {kind} {added:?}");
            assert_eq!(added.mimetype.as_deref(), Some("image/gif"));
            assert!(added.url.starts_with("mxc://") && added.size.is_some_and(|n| n as usize <= crate::stickers::MAX_BYTES), "{added:?}");
            // Not a picture: a specific error, not the generic one.
            let text = send_text(&client, account, &SendRequest { sticker: None, scope: scope.clone(), transaction_id: fresh_transaction_id(), body: "ciao".into(), attachment: None, poll: None, mentions: Vec::new() }).await.expect("text sent");
            assert_eq!(edit(&client, PackEdit::AddMessage { pack: None, default_name: "Miei".into(), room: room.clone(), event: text.as_str().to_owned(), gif: false }).await, Err(OperationError::Unsupported));
        }
    });
}

#[test]
fn a_big_noise_gif_keeps_its_animation_for_a_sticker() {
    let gif = big_noise_gif();
    let verdict = match crate::sticker_anim::prepare(&gif) {
        crate::sticker_anim::StickerPrep::Animated(a) => format!("Animated {}x{} {}B reencoded={}", a.width, a.height, a.bytes.len(), a.reencoded),
        crate::sticker_anim::StickerPrep::Static { warning } => format!("Static {warning:?}"),
    };
    println!("PREPARE {} -> {verdict}", gif.len());
    assert!(verdict.starts_with("Animated"), "{verdict}");
    let crate::sticker_anim::StickerPrep::Animated(a) = crate::sticker_anim::prepare(&gif) else { unreachable!() };
    assert!(a.bytes.len() <= crate::stickers::MAX_BYTES && a.reencoded, "a few MB is shrunk to the pack limit: {} bytes", a.bytes.len());
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_two_pack_edits_queued_together_keep_one_pack_room_and_both_stickers() {
    use crate::{sending::{Attachment, SendRequest, fresh_transaction_id, send_text, tests::two_frame_gif}, stickers::{EditQueue, PackEdit, edit, packs}};
    runtime().block_on(async {
        let config = fixture();
        let rooms_path = "user/@alice:matrix-desktop.test/account_data/m.image_pack.rooms";
        room_request(&config, "alice", reqwest::Method::PUT, rooms_path, serde_json::json!({"rooms": {}})).await;
        let alice = login(&config, "alice", 303).await;
        let account = alice.account_id();
        let client = alice.client.unwrap();
        let made = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "queue-room", "visibility": "private"})).await;
        let room = made["room_id"].as_str().unwrap().to_owned();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(&room) };
        let mut events = Vec::new();
        for name in ["uno.gif", "due.gif"] {
            let request = SendRequest { sticker: None, scope: scope.clone(), transaction_id: fresh_transaction_id(), body: String::new(), attachment: Some(Attachment { filename: name.into(), data: two_frame_gif(40, 30), voice: None, ..Default::default() }), poll: None, mentions: Vec::new() };
            events.push(send_text(&client, account, &request).await.expect("gif sent").as_str().to_owned());
        }
        // Two «add to my stickers» on a first use, handed over together exactly as the worker does (spawned, not awaited in turn).
        let mut queue = EditQueue::default();
        // The app syncs all the time: without it `creators()` never arrives and the second edit makes a second pack.
        let syncing = { let client = client.clone(); tokio::spawn(async move { loop { let _ = crate::room_sync::RoomSync::sliding_catch_up(&client).await; tokio::time::sleep(std::time::Duration::from_millis(200)).await; } }) };
        // QA_STICKER_GAP_MS spaces the two presses (default 0: together; 300 reproduces the review's timing).
        let gap = std::time::Duration::from_millis(std::env::var("QA_STICKER_GAP_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(0));
        let mut jobs = Vec::new();
        for (i, event) in events.into_iter().enumerate() {
            if i > 0 { tokio::time::sleep(gap).await; }
            let (client, room) = (client.clone(), room.clone());
            let job = queue.push(async move { edit(&client, PackEdit::AddMessage { pack: None, default_name: "Miei".into(), room, event, gif: false }).await });
            jobs.push(tokio::spawn(job));
        }
        for job in jobs { job.await.unwrap().expect("edit ok"); }
        syncing.abort();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let listed = packs(&client, account, &scope).await.unwrap();
        let rooms = room_request(&config, "alice", reqwest::Method::GET, rooms_path, serde_json::json!({})).await;
        let libraries = rooms["rooms"].as_object().map_or(0, |m| m.len());
        let stickers: usize = listed.iter().map(|p| p.stickers.len()).sum();
        // The server's own state, not the client's view: the library room's image-pack events carry both images.
        let library = rooms["rooms"].as_object().and_then(|m| m.keys().next().cloned()).unwrap_or_default();
        let state = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{library}/state"), serde_json::json!({})).await;
        let on_server: usize = state.as_array().map_or(0, |a| a.iter().filter(|e| e["type"] == "m.room.image_pack").map(|e| e["content"]["images"].as_object().map_or(0, |i| i.len())).sum());
        println!("QUEUE gap_ms={} libraries={libraries} packs={} stickers={stickers} on_server={on_server}", gap.as_millis(), listed.len());
        assert_eq!((libraries, listed.len(), stickers, on_server), (1, 1, 2, 2), "{rooms}");
    });
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_each_new_pack_has_its_own_plain_read_only_room_hidden_from_the_list() {
    use crate::stickers::{PackEdit, edit, hidden_rooms};
    runtime().block_on(async {
        let config = fixture();
        let alice = login(&config, "alice", 304).await;
        let client = alice.client.unwrap();
        for name in ["A", "B"] {
            edit(&client, PackEdit::Create { name: name.into() }).await.expect("pack created");
        }
        let listed = room_request(&config, "alice", reqwest::Method::GET, "user/@alice:matrix-desktop.test/account_data/chat.gnobbi.pack_rooms", serde_json::json!({})).await;
        let rooms: Vec<String> = listed["rooms"].as_array().expect("pack rooms listed").iter().map(|r| r.as_str().unwrap().to_owned()).collect();
        assert!(rooms.len() >= 2, "{listed}");
        let hidden = hidden_rooms(&client).await;
        let room = rooms.last().unwrap();
        // Only the two rooms made here: earlier tests of the same process leave theirs in the list.
        assert!(rooms[rooms.len() - 2..].iter().all(|r| hidden.iter().any(|h| h.as_str() == r)), "{hidden:?}");
        let (status, _) = room_request_status(&config, "alice", reqwest::Method::GET, &format!("rooms/{room}/state/m.room.encryption/"), serde_json::json!({})).await;
        assert_eq!(status, 404, "pack room must not be encrypted");
        let pack = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{room}/state/m.room.image_pack/"), serde_json::json!({})).await;
        assert_eq!(pack["pack"]["display_name"], "B");
        // A member with power level 0 reads only.
        room_request(&config, "alice", reqwest::Method::POST, &format!("rooms/{room}/invite"), serde_json::json!({"user_id": "@bob:matrix-desktop.test"})).await;
        room_request(&config, "bob", reqwest::Method::POST, &format!("rooms/{room}/join"), serde_json::json!({})).await;
        let bob = |method, path: String, body| { let config = &config; async move { room_request_status(config, "bob", method, &path, body).await.0 } };
        let denied = [
            bob(reqwest::Method::PUT, format!("rooms/{room}/state/m.room.image_pack/"), serde_json::json!({"images": {}})).await,
            bob(reqwest::Method::PUT, format!("rooms/{room}/state/m.room.topic/"), serde_json::json!({"topic": "x"})).await,
            bob(reqwest::Method::PUT, format!("rooms/{room}/send/m.room.message/t1"), serde_json::json!({"msgtype": "m.text", "body": "x"})).await,
            bob(reqwest::Method::POST, format!("rooms/{room}/invite"), serde_json::json!({"user_id": "@carol:matrix-desktop.test"})).await,
        ];
        assert_eq!(denied, [403; 4]);
        eprintln!("STICKER PACK ROOM ok");
    });
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_a_shared_pack_is_joinable_by_link_but_not_listed_and_unsharing_closes_it() {
    use crate::stickers::{PackEdit, edit, packs};
    runtime().block_on(async {
        let config = fixture();
        let alice = login(&config, "alice", 330).await;
        let account = alice.account_id();
        let client = alice.client.unwrap();
        edit(&client, PackEdit::Create { name: "Condiviso".into() }).await.expect("pack created");
        let listed = room_request(&config, "alice", reqwest::Method::GET, "user/@alice:matrix-desktop.test/account_data/chat.gnobbi.pack_rooms", serde_json::json!({})).await;
        let room = listed["rooms"].as_array().unwrap().last().unwrap().as_str().unwrap().to_owned();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(&room) };
        let rule = |config: &serde_json::Value| { let (config, room) = (config.clone(), room.clone()); async move { room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{room}/state/m.room.join_rules/"), serde_json::json!({})).await["join_rule"].as_str().unwrap().to_owned() } };
        let shared = |client: &matrix_sdk::Client| { let (client, scope) = (client.clone(), scope.clone()); async move { packs(&client, account, &scope).await.unwrap().into_iter().find(|p| p.name == "Condiviso") } };
        // Nothing is asked: the pack stays closed and can be shared.
        assert_eq!((rule(&config).await.as_str(), shared(&client).await.map(|p| p.shared)), ("invite", Some(Some(false))));
        // Not shared: a stranger reads neither the pack nor the members.
        let read = |who: &'static str, path: &'static str| { let (config, room) = (config.clone(), room.clone()); async move { room_request_status(&config, who, reqwest::Method::GET, &format!("rooms/{room}/{path}"), serde_json::json!({})).await.0 } };
        // Synapse answers 403, Tuwunel 404: both refuse.
        let closed = |status: u16| matches!(status, 403 | 404);
        assert!(closed(read("carol", "state/m.room.image_pack/").await) && closed(read("carol", "members").await));
        edit(&client, PackEdit::Share { pack: format!("{room}/"), on: true }).await.expect("shared");
        assert_eq!(read("carol", "state/m.room.image_pack/").await, 200, "shared: readable by link");
        let pack = shared(&client).await.unwrap();
        assert_eq!((rule(&config).await.as_str(), pack.shared), ("public", Some(true)));
        let directory = room_request(&config, "alice", reqwest::Method::GET, "publicRooms", serde_json::json!({})).await;
        assert!(!directory["chunk"].as_array().unwrap().iter().any(|r| r["room_id"] == room.as_str()), "{directory}");
        assert_eq!(pack.link.as_deref(), Some(format!("https://matrix.to/#/{room}?via=matrix-desktop.test").as_str()));
        // Whoever has the link joins, and reads only.
        room_request(&config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
        let (status, _) = room_request_status(&config, "bob", reqwest::Method::PUT, &format!("rooms/{room}/state/m.room.image_pack/"), serde_json::json!({"images": {}})).await;
        assert_eq!(status, 403);
        edit(&client, PackEdit::Share { pack: format!("{room}/"), on: false }).await.expect("unshared");
        assert_eq!((rule(&config).await.as_str(), shared(&client).await.map(|p| p.shared)), ("invite", Some(Some(false))));
        let (status, _) = room_request_status(&config, "carol", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
        assert_eq!(status, 403);
        assert!(closed(read("carol", "state/m.room.image_pack/").await), "unshared: closed again");
        eprintln!("STICKER PACK SHARE ok");
    });
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_a_failed_unshare_write_leaves_the_pack_shared_and_retryable() {
    use crate::stickers::{PackEdit, edit};
    runtime().block_on(async {
        let config = fixture();
        let alice = login(&config, "alice", 332).await.client.unwrap();
        edit(&alice, PackEdit::Create { name: "Interrotto".into() }).await.expect("pack created");
        let listed = room_request(&config, "alice", reqwest::Method::GET, "user/@alice:matrix-desktop.test/account_data/chat.gnobbi.pack_rooms", serde_json::json!({})).await;
        let room = listed["rooms"].as_array().unwrap().last().unwrap().as_str().unwrap().to_owned();
        crate::room_sync::RoomSync::sliding_catch_up(&alice).await.unwrap();
        edit(&alice, PackEdit::Share { pack: format!("{room}/"), on: true }).await.expect("shared");
        // One of the two writes of "Smetti" is refused: bob may change the join rules but not the history visibility.
        // (The creator cannot be demoted, so a second editor plays the part.)
        room_request(&config, "bob", reqwest::Method::POST, &format!("join/{room}"), serde_json::json!({})).await;
        let path = format!("rooms/{room}/state/m.room.power_levels/");
        let mut levels = room_request(&config, "alice", reqwest::Method::GET, &path, serde_json::json!({})).await;
        levels["events"]["m.room.join_rules"] = 50.into();
        levels["events"]["m.room.history_visibility"] = 100.into();
        levels["events"]["m.image_pack"] = 50.into();
        levels["events"]["im.ponies.room_emotes"] = 50.into();
        levels["users"]["@bob:matrix-desktop.test"] = 50.into();
        room_request(&config, "alice", reqwest::Method::PUT, &path, levels).await;
        room_request(&config, "bob", reqwest::Method::PUT, "user/@bob:matrix-desktop.test/account_data/chat.gnobbi.pack_rooms", serde_json::json!({"rooms": [room]})).await;
        let bob = login(&config, "bob", 333).await.client.unwrap();
        crate::room_sync::RoomSync::sliding_catch_up(&bob).await.unwrap();
        let refused = edit(&bob, PackEdit::Share { pack: format!("{room}/"), on: false }).await.expect_err("refused write");
        let rule = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{room}/state/m.room.join_rules/"), serde_json::json!({})).await;
        assert_eq!(rule["join_rule"], "public", "still reads as shared, so \"Smetti\" stays on offer ({refused:?})");
        eprintln!("STICKER PACK UNSHARE FAILURE ok");
    });
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_room_packs_are_offered_until_one_is_enabled_in_plain_and_encrypted_rooms() {
    use crate::stickers::{PackEdit, edit, packs, room_packs};
    runtime().block_on(async {
        let config = fixture();
        room_request(&config, "alice", reqwest::Method::PUT, "user/@alice:matrix-desktop.test/account_data/m.image_pack.rooms", serde_json::json!({"rooms": {}})).await;
        let alice = login(&config, "alice", 310).await;
        let account = alice.account_id();
        let client = alice.client.unwrap();
        let image = |n: &str| serde_json::json!({"url": format!("mxc://matrix-desktop.test/{n}"), "body": n});
        let pack = |name: &str| serde_json::json!({"images": {"a": image("rpA"), "b": image("rpB")}, "pack": {"display_name": name}});
        let encryption = serde_json::json!({"type": "m.room.encryption", "state_key": "", "content": {"algorithm": "m.megolm.v1.aes-sha2"}});
        for (name, encrypted) in [("roompacks-plain", false), ("roompacks-enc", true)] {
            let mut state = vec![
                serde_json::json!({"type": "m.room.image_pack", "state_key": "one", "content": pack("Uno")}),
                serde_json::json!({"type": "m.room.image_pack", "state_key": "two", "content": pack("Due")}),
            ];
            if encrypted { state.push(encryption.clone()); }
            let made = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": name, "visibility": "private", "initial_state": state})).await;
            let id = made["room_id"].as_str().unwrap().to_owned();
            crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
            let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(&id) };
            let names = |l: &[crate::stickers::StickerPack]| l.iter().map(|p| (p.name.clone(), p.stickers.len())).collect::<Vec<_>>();
            assert_eq!(names(&room_packs(&client, account, &scope).await.unwrap()), [("Uno".to_owned(), 2), ("Due".to_owned(), 2)], "{name}");
            edit(&client, PackEdit::Enable { pack: format!("{id}/one"), on: true }).await.expect("enabled");
            assert_eq!(names(&room_packs(&client, account, &scope).await.unwrap()), [("Due".to_owned(), 2)], "{name}: only the chosen pack left the offer");
            crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
            assert!(packs(&client, account, &scope).await.unwrap().iter().any(|p| p.id == format!("{id}/one") && p.enabled), "{name}: enabled pack is in the panel");
            edit(&client, PackEdit::Enable { pack: format!("{id}/one"), on: false }).await.expect("disabled");
        }
        eprintln!("ROOMPACKS ok");
    });
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_a_pack_link_joins_imports_only_that_pack_updates_live_and_is_removed() {
    use crate::stickers::{PackEdit, edit, hidden_rooms, packs, preview, prepare};
    use crate::operations::OperationError as E;
    runtime().block_on(async {
        let config = fixture();
        let alice = login(&config, "alice", 320).await;
        let bob = login(&config, "bob", 321).await;
        let (account, bob_account) = (alice.account_id(), bob.account_id());
        let (alice, bob) = (alice.client.unwrap(), bob.client.unwrap());
        let ready = || prepare(300, 200, &[200u8; 300 * 200 * 4], false).unwrap();
        let add = |code: &'static str, pack: Option<String>| { let alice = alice.clone(); async move { let r = ready(); edit(&alice, PackEdit::Add { pack, default_name: "Gatti".into(), shortcode: code.into(), png: r.png, side: r.side }).await.expect("sticker added") } };
        add("uno", None).await;
        crate::room_sync::RoomSync::sliding_catch_up(&alice).await.unwrap();
        let scope = |id: &str, a| RoomScope { account_id: a, room_id: matrix_domain::RoomId::new(id) };
        let mine = packs(&alice, account, &scope("!x:matrix-desktop.test", account)).await.unwrap();
        let (room, key) = mine[0].id.split_once('/').map(|(r, k)| (r.to_owned(), k.to_owned())).unwrap();
        assert_eq!(key, "");
        // Another pack in the same room: the link brings only the plain one.
        room_request(&config, "alice", reqwest::Method::PUT, &format!("rooms/{room}/state/m.room.image_pack/extra"), serde_json::json!({"images": {"b": {"url": "mxc://matrix-desktop.test/extra1"}}, "pack": {"display_name": "Extra"}})).await;
        let link = format!("https://matrix.to/#/{room}?via=matrix-desktop.test");
        // Not shared: neither readable nor joinable.
        assert!(preview(&bob, &link).await.is_err(), "an unshared pack must not preview");
        assert_eq!(edit(&bob, PackEdit::Import { room: link.clone() }).await, Err(E::Forbidden));
        // Shared: anyone with the link joins.
        edit(&alice, PackEdit::Share { pack: format!("{room}/"), on: true }).await.expect("shared");
        assert_eq!(preview(&bob, &link).await.expect("shared pack readable without joining").stickers.len(), 1);
        edit(&bob, PackEdit::Import { room: link.clone() }).await.expect("joined and imported");
        crate::room_sync::RoomSync::sliding_catch_up(&bob).await.unwrap();
        crate::stickers::forget_made(); // alice and bob share this process: «made here» must not make bob an author
        let chat = scope("!none:matrix-desktop.test", bob_account);
        let got = packs(&bob, bob_account, &chat).await.unwrap();
        let shape: Vec<_> = got.iter().map(|p| (p.name.as_str(), p.own, p.enabled, p.stickers.len())).collect();
        assert_eq!(shape, [("Gatti", false, true, 1)], "only the plain pack, read-only");
        assert!(hidden_rooms(&bob).await.iter().any(|h| h.as_str() == room), "the room is hidden from the list");
        // The author adds a sticker: the receiver sees it with no action.
        add("due", None).await;
        assert_eq!(packs(&bob, bob_account, &chat).await.unwrap()[0].stickers.len(), 2);
        // Importing again changes nothing.
        edit(&bob, PackEdit::Import { room: link.clone() }).await.expect("again");
        assert_eq!(packs(&bob, bob_account, &chat).await.unwrap().len(), 1);
        // Remove pack: leaves the room and disables the pack; the author's own pack cannot be removed this way.
        assert_eq!(edit(&alice, PackEdit::Leave { pack: format!("{room}/") }).await, Err(E::Unsupported));
        edit(&bob, PackEdit::Leave { pack: format!("{room}/") }).await.expect("removed");
        crate::room_sync::RoomSync::sliding_catch_up(&bob).await.unwrap();
        assert!(packs(&bob, bob_account, &chat).await.unwrap().is_empty());
        let joined = room_request(&config, "bob", reqwest::Method::GET, "joined_rooms", serde_json::json!({})).await;
        assert!(!joined["joined_rooms"].as_array().unwrap().iter().any(|r| r == room.as_str()), "{joined}");
        // A shared pack with no sticker is «empty»; a room that is no pack is refused; neither is kept.
        edit(&alice, PackEdit::Create { name: "Vuoto".into() }).await.expect("created");
        let data = room_request(&config, "alice", reqwest::Method::GET, "user/@alice:matrix-desktop.test/account_data/chat.gnobbi.pack_rooms", serde_json::json!({})).await;
        let empty = data["rooms"].as_array().unwrap().last().unwrap().as_str().unwrap().to_owned();
        room_request(&config, "alice", reqwest::Method::PUT, &format!("rooms/{empty}/state/m.room.join_rules"), serde_json::json!({"join_rule": "public"})).await;
        assert_eq!(edit(&bob, PackEdit::Import { room: format!("https://matrix.to/#/{empty}?via=matrix-desktop.test") }).await, Err(E::Empty));
        let plain = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "chat", "preset": "public_chat"})).await;
        let plain = plain["room_id"].as_str().unwrap();
        assert_eq!(edit(&bob, PackEdit::Import { room: plain.into() }).await, Err(E::Unavailable));
        let joined = room_request(&config, "bob", reqwest::Method::GET, "joined_rooms", serde_json::json!({})).await;
        assert!(!joined["joined_rooms"].as_array().unwrap().iter().any(|r| r == empty.as_str() || r == plain), "{joined}");
        let listed = room_request(&config, "bob", reqwest::Method::GET, "user/@bob:matrix-desktop.test/account_data/chat.gnobbi.pack_rooms", serde_json::json!({})).await;
        assert!(!listed["rooms"].as_array().unwrap().iter().any(|r| r == room.as_str()), "a pack room left is not hidden any more: {listed}");
        // I1: a normal chat that happens to carry a pack stays in bob's list after he pastes its id.
        let chat_room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "chat con pack", "preset": "private_chat", "invite": ["@bob:matrix-desktop.test"],
            "initial_state": [{"type": "m.room.image_pack", "state_key": "", "content": {"images": {"a": {"url": "mxc://matrix-desktop.test/chat1"}}, "pack": {"display_name": "Nella chat"}}}]})).await;
        let chat_room = chat_room["room_id"].as_str().unwrap().to_owned();
        edit(&bob, PackEdit::Import { room: chat_room.clone() }).await.expect("chat joined and pack imported");
        crate::room_sync::RoomSync::sliding_catch_up(&bob).await.unwrap();
        assert!(!hidden_rooms(&bob).await.iter().any(|h| h.as_str() == chat_room), "a normal chat is not a pack room");
        // I2: a group made by bob with a pack of its own stays listed while someone else is in it; alone, it is the old library.
        for (invite, hidden) in [(vec!["@alice:matrix-desktop.test"], false), (vec![], true)] {
            let group = room_request(&config, "bob", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "gruppo", "preset": "private_chat", "invite": invite})).await;
            let group = group["room_id"].as_str().unwrap().to_owned();
            room_request(&config, "bob", reqwest::Method::PUT, &format!("rooms/{group}/state/m.room.image_pack/emo"), serde_json::json!({"images": {"a": {"url": "mxc://matrix-desktop.test/g1"}}, "pack": {"display_name": "emo"}})).await;
            edit(&bob, PackEdit::Enable { pack: format!("{group}/emo"), on: true }).await.expect("enabled");
            crate::room_sync::RoomSync::sliding_catch_up(&bob).await.unwrap();
            assert_eq!(hidden_rooms(&bob).await.iter().any(|h| h.as_str() == group), hidden, "group invited={invite:?}");
        }
        eprintln!("STICKER LINK ok");
    });
}

// ---- Federated sticker-pack QA (two homeservers, tools/fed_sticker_probe.py, FED_CONFIG) ----
fn fed_cfg() -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(std::env::var("FED_CONFIG").expect("FED_CONFIG")).unwrap()).unwrap()
}

struct FedUser { id: String, srv: String, who: String, account: matrix_domain::AccountId, client: matrix_sdk::Client }

async fn fed_user(cfg: &serde_json::Value, srv: &str, who: &str, n: u64) -> FedUser {
    let (s, u) = (&cfg[srv], &cfg[srv]["users"][who]);
    let mut tries = 0;
    let session = loop {
        let r = AccountSession::password_login_with_http(AccountId::new(n), HomeserverUrl::parse(s["url"].as_str().unwrap()).unwrap(), u["id"].as_str().unwrap(), u["pw"].as_str().unwrap(), http(cfg)).await;
        match r { Err(_) if tries < 2 => { tries += 1; tokio::time::sleep(std::time::Duration::from_secs(2)).await } r => break r.expect("fed login") }
    };
    FedUser { id: u["id"].as_str().unwrap().into(), srv: srv.into(), who: who.into(), account: session.account_id(), client: session.client.unwrap() }
}

async fn fed_raw(cfg: &serde_json::Value, u: &FedUser, method: reqwest::Method, path: &str, body: serde_json::Value) -> (u16, serde_json::Value) {
    let r = http(cfg).request(method, format!("{}_matrix/client/v3/{path}", cfg[&u.srv]["url"].as_str().unwrap()))
        .bearer_auth(cfg[&u.srv]["users"][&u.who]["tok"].as_str().unwrap()).header("Content-Type", "application/json").body(body.to_string())
        .timeout(std::time::Duration::from_secs(90)).send().await.expect("fed request");
    let status = r.status().as_u16();
    let text = r.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)))
}

async fn fed_last_pack_room(cfg: &serde_json::Value, u: &FedUser) -> String {
    let (_, d) = fed_raw(cfg, u, reqwest::Method::GET, &format!("user/{}/account_data/chat.gnobbi.pack_rooms", u.id), serde_json::json!({})).await;
    d["rooms"].as_array().unwrap().last().unwrap().as_str().unwrap().to_owned()
}

async fn fed_shape(u: &FedUser) -> Vec<(String, bool, bool, usize)> {
    let chat = RoomScope { account_id: u.account, room_id: matrix_domain::RoomId::new("!none:fed.test") };
    crate::stickers::packs(&u.client, u.account, &chat).await.unwrap().iter().map(|p| (p.name.clone(), p.own, p.enabled, p.stickers.len())).collect()
}

#[test]
#[ignore = "requires two federated homeservers (tools/fed_sticker_probe.py)"]
fn disposable_fed_sticker_pack_both_directions() {
    use crate::{operations::OperationError as E, stickers::{PackEdit, edit, forget_made, hidden_rooms, packs, preview, prepare}};
    use std::time::{Duration, Instant};
    runtime().block_on(async {
        let cfg = fed_cfg();
        let (alice, bob) = (fed_user(&cfg, "a", "alice", 500).await, fed_user(&cfg, "b", "bob", 501).await);
        let (carol_a, carol_b) = (fed_user(&cfg, "a", "carol", 502).await, fed_user(&cfg, "b", "carol", 503).await);
        let mut fails: Vec<String> = Vec::new();
        for (label, owner, rcv) in [("A->B", &alice, &bob), ("B->A", &bob, &alice)] {
            let mut check = |name: &str, ok: bool, detail: String| { println!("CHECK {label} {name}: {} {detail}", if ok { "ok" } else { "FAIL" }); if !ok { fails.push(format!("{label} {name}")); } };
            let closed = |s: u16| matches!(s, 403 | 404);
            let r = prepare(300, 200, &[200u8; 300 * 200 * 4], false).unwrap();
            let name = format!("Gatti {}", label.replace("->", "a"));
            // A fresh homeserver can miss the client's timeout on the first request: one retry, as the other fixtures do.
            let mut made = edit(&owner.client, PackEdit::Create { name: name.clone() }).await;
            if made == Err(E::Transport) { tokio::time::sleep(Duration::from_secs(3)).await; made = edit(&owner.client, PackEdit::Create { name: name.clone() }).await; }
            made.expect("pack created");
            let room = fed_last_pack_room(&cfg, owner).await;
            edit(&owner.client, PackEdit::Add { pack: Some(format!("{room}/")), default_name: name.clone(), shortcode: "uno".into(), png: r.png.clone(), side: r.side }).await.expect("sticker added");
            crate::room_sync::RoomSync::sliding_catch_up(&owner.client).await.unwrap();
            let osrv = cfg[&owner.srv]["name"].as_str().unwrap().to_owned();
            let link = format!("https://matrix.to/#/{room}?via={osrv}");
            // Not shared yet: strangers of both servers read neither the pack nor the members; the receiver can neither preview nor join.
            for c in [&carol_a, &carol_b] {
                for path in ["state/m.room.image_pack/", "members"] {
                    let (s, _) = fed_raw(&cfg, c, reqwest::Method::GET, &format!("rooms/{room}/{path}"), serde_json::json!({})).await;
                    check(&format!("never shared: {} reads {path}", c.srv), closed(s), format!("status {s}"));
                }
            }
            check("never shared: receiver cannot preview", preview(&rcv.client, &link).await.is_err(), String::new());
            let imp = edit(&rcv.client, PackEdit::Import { room: link.clone() }).await;
            check("never shared: receiver cannot import", imp.is_err(), format!("{imp:?}"));
            // Share.
            edit(&owner.client, PackEdit::Share { pack: format!("{room}/"), on: true }).await.expect("shared");
            crate::room_sync::RoomSync::sliding_catch_up(&owner.client).await.unwrap();
            let scope = RoomScope { account_id: owner.account, room_id: matrix_domain::RoomId::new(&room) };
            let mine = packs(&owner.client, owner.account, &scope).await.unwrap().into_iter().find(|p| p.name == name).unwrap();
            check("link", mine.link.as_deref() == Some(link.as_str()) && mine.shared == Some(true), format!("{:?}", mine.link));
            let (s, _) = fed_raw(&cfg, if owner.srv == "a" { &carol_a } else { &carol_b }, reqwest::Method::GET, &format!("rooms/{room}/state/m.room.image_pack/"), serde_json::json!({})).await;
            check("shared: stranger reads by link", s == 200, format!("status {s}"));
            let (_, dir) = fed_raw(&cfg, owner, reqwest::Method::GET, "publicRooms", serde_json::json!({})).await;
            check("shared: not in the directory", !dir["chunk"].as_array().unwrap().iter().any(|x| x["room_id"] == room.as_str()), String::new());
            let pv = preview(&rcv.client, &link).await;
            println!("INFO {label} federated preview: {:?}", pv.as_ref().map(|p| p.stickers.len()));
            // Join from the link, import only that pack.
            let t0 = Instant::now();
            let imp = edit(&rcv.client, PackEdit::Import { room: link.clone() }).await;
            println!("INFO {label} import took {:.1}s", t0.elapsed().as_secs_f32());
            check("import from link", imp.is_ok(), format!("{imp:?}"));
            crate::room_sync::RoomSync::sliding_catch_up(&rcv.client).await.unwrap();
            forget_made();
            check("import only the pack, read-only, enabled", fed_shape(rcv).await.iter().filter(|p| p.0 == name).eq([(name.clone(), false, true, 1)].iter()) && fed_shape(rcv).await.iter().filter(|p| !p.1).count() == 1, format!("{:?}", fed_shape(rcv).await));
            check("pack room hidden from the list", hidden_rooms(&rcv.client).await.iter().any(|h| h.as_str() == room), String::new());
            // Live update.
            edit(&owner.client, PackEdit::Add { pack: Some(format!("{room}/")), default_name: name.clone(), shortcode: "due".into(), png: r.png.clone(), side: r.side }).await.expect("second sticker");
            let t0 = Instant::now();
            let mut live = false;
            while t0.elapsed() < Duration::from_secs(30) {
                crate::room_sync::RoomSync::sliding_catch_up(&rcv.client).await.unwrap();
                if fed_shape(rcv).await.iter().any(|p| p.0 == name && p.3 == 2) { live = true; break; }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            check("live update reaches the receiver", live, format!("{:.1}s", t0.elapsed().as_secs_f32()));
            // Read-only for the receiver: server and engine refuse.
            let w = [
                fed_raw(&cfg, rcv, reqwest::Method::PUT, &format!("rooms/{room}/state/m.room.image_pack/"), serde_json::json!({"images": {}})).await.0,
                fed_raw(&cfg, rcv, reqwest::Method::PUT, &format!("rooms/{room}/state/m.room.topic/"), serde_json::json!({"topic": "x"})).await.0,
                fed_raw(&cfg, rcv, reqwest::Method::PUT, &format!("rooms/{room}/send/m.room.message/t1"), serde_json::json!({"msgtype": "m.text", "body": "x"})).await.0,
                fed_raw(&cfg, rcv, reqwest::Method::POST, &format!("rooms/{room}/invite"), serde_json::json!({"user_id": carol_a.id})).await.0,
            ];
            check("receiver writes denied by the server", w == [403; 4], format!("{w:?}"));
            let rm = edit(&rcv.client, PackEdit::Remove { pack: format!("{room}/"), shortcode: "uno".into() }).await;
            check("engine refuses a sticker removal by the receiver", rm.is_err(), format!("{rm:?}"));
            // Stop sharing: new entries blocked, strangers read nothing, the one already in keeps his copy.
            edit(&owner.client, PackEdit::Share { pack: format!("{room}/"), on: false }).await.expect("unshared");
            for c in [&carol_a, &carol_b] {
                // The remote copy of the room learns of the change by federation: poll up to 20 s and report the lag.
                let t0 = Instant::now();
                let s = loop {
                    let (s, _) = fed_raw(&cfg, c, reqwest::Method::GET, &format!("rooms/{room}/state/m.room.image_pack/"), serde_json::json!({})).await;
                    if closed(s) || t0.elapsed() > Duration::from_secs(20) { break s; }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                };
                check(&format!("unshared: {} reads nothing", c.srv), closed(s), format!("status {s} after {:.1}s", t0.elapsed().as_secs_f32()));
                let (s, _) = fed_raw(&cfg, c, reqwest::Method::POST, &format!("join/{room}?server_name={osrv}"), serde_json::json!({})).await;
                check(&format!("unshared: {} cannot join", c.srv), closed(s), format!("status {s}"));
            }
            let carol_y = if rcv.srv == "a" { &carol_a } else { &carol_b };
            let revoked = edit(&carol_y.client, PackEdit::Import { room: link.clone() }).await;
            check("revoked link: import refused", revoked.is_err(), format!("{revoked:?}"));
            check("unshared: member keeps the pack", fed_shape(rcv).await.iter().any(|p| p.0 == name && p.3 == 2), String::new());
            // Empty pack and a normal chat carrying a pack.
            edit(&owner.client, PackEdit::Create { name: "Vuoto".into() }).await.expect("created");
            let empty = fed_last_pack_room(&cfg, owner).await;
            fed_raw(&cfg, owner, reqwest::Method::PUT, &format!("rooms/{empty}/state/m.room.join_rules"), serde_json::json!({"join_rule": "public"})).await;
            let e = edit(&rcv.client, PackEdit::Import { room: format!("https://matrix.to/#/{empty}?via={osrv}") }).await;
            check("empty pack refused", e == Err(E::Empty), format!("{e:?}"));
            let (_, chat) = fed_raw(&cfg, owner, reqwest::Method::POST, "createRoom", serde_json::json!({"name": "chat con pack", "preset": "private_chat", "invite": [rcv.id],
                "initial_state": [{"type": "m.room.image_pack", "state_key": "", "content": {"images": {"a": {"url": format!("mxc://{osrv}/chat1")}}, "pack": {"display_name": "Nella chat"}}}]})).await;
            let chat = chat["room_id"].as_str().unwrap().to_owned();
            let e = edit(&rcv.client, PackEdit::Import { room: chat.clone() }).await;
            crate::room_sync::RoomSync::sliding_catch_up(&rcv.client).await.unwrap();
            check("normal chat with a pack is not hidden", !hidden_rooms(&rcv.client).await.iter().any(|h| h.as_str() == chat), format!("import {e:?}"));
            // Remove pack.
            let e = edit(&rcv.client, PackEdit::Leave { pack: format!("{room}/") }).await;
            crate::room_sync::RoomSync::sliding_catch_up(&rcv.client).await.unwrap();
            let (_, j) = fed_raw(&cfg, rcv, reqwest::Method::GET, "joined_rooms", serde_json::json!({})).await;
            check("remove pack leaves the room", e.is_ok() && !j["joined_rooms"].as_array().unwrap().iter().any(|x| x == room.as_str()), format!("{e:?}"));
        }
        assert!(fails.is_empty(), "FAILED: {fails:?}");
    });
}

#[test]
#[ignore = "requires two federated homeservers (tools/fed_sticker_probe.py)"]
fn disposable_fed_sticker_pack_sync_cost_with_10_pack_rooms() {
    use crate::stickers::{PackEdit, edit, hidden_rooms, packs, prepare};
    use std::time::Instant;
    runtime().block_on(async {
        let cfg = fed_cfg();
        let measure = |label: &'static str, cfg: serde_json::Value, n0: u64| async move {
            let mut rows = Vec::new();
            for i in 0..3 {
                let u = fed_user(&cfg, "b", "bob", n0 + i).await;
                let t = Instant::now();
                let r = http(&cfg).post(format!("{}_matrix/client/unstable/org.matrix.simplified_msc3575/sync?timeout=0", cfg["b"]["url"].as_str().unwrap()))
                    .bearer_auth(cfg["b"]["users"]["bob"]["tok"].as_str().unwrap()).header("Content-Type", "application/json").body(body_json().to_string()).send().await.unwrap();
                let bytes = r.bytes().await.unwrap().len();
                let raw_ms = t.elapsed().as_millis();
                let t = Instant::now();
                crate::room_sync::RoomSync::sliding_catch_up(&u.client).await.unwrap();
                let sync_ms = t.elapsed().as_millis();
                let t = Instant::now();
                let scope = RoomScope { account_id: u.account, room_id: matrix_domain::RoomId::new("!none:fed.test") };
                let listed = packs(&u.client, u.account, &scope).await.unwrap().len();
                let hidden = hidden_rooms(&u.client).await.len();
                rows.push((raw_ms, bytes, sync_ms, t.elapsed().as_millis()));
                println!("COST {label} run{i}: raw sliding {raw_ms} ms {bytes} B | engine catch_up {sync_ms} ms | packs()+hidden_rooms() {} ms (packs {listed}, hidden {hidden})", t.elapsed().as_millis());
            }
            rows
        };
        fn body_json() -> serde_json::Value { serde_json::json!({"lists": {"all": {"ranges": [[0, 19]], "timeline_limit": 1, "required_state": [["m.room.name", ""], ["m.room.avatar", ""], ["m.room.canonical_alias", ""], ["m.room.encryption", ""], ["m.room.member", "$ME"]]}}, "conn_id": "cost"}) }
        let base = measure("0 pack rooms", cfg.clone(), 600).await;
        let bob = fed_user(&cfg, "b", "bob", 610).await;
        let r = prepare(300, 200, &[200u8; 300 * 200 * 4], false).unwrap();
        for i in 0..10 {
            edit(&bob.client, PackEdit::Create { name: format!("P{i}") }).await.expect("pack");
            let room = fed_last_pack_room(&cfg, &bob).await;
            edit(&bob.client, PackEdit::Add { pack: Some(format!("{room}/")), default_name: "x".into(), shortcode: "uno".into(), png: r.png.clone(), side: r.side }).await.expect("sticker");
        }
        let ten = measure("10 pack rooms", cfg.clone(), 620).await;
        let med = |v: &[(u128, usize, u128, u128)], f: fn(&(u128, usize, u128, u128)) -> u128| { let mut x: Vec<u128> = v.iter().map(f).collect(); x.sort(); x[1] };
        println!("COST_SUMMARY median raw ms {} -> {} | bytes {} -> {} | engine catch_up ms {} -> {} | packs()+hidden ms {} -> {}",
            med(&base, |r| r.0), med(&ten, |r| r.0), med(&base, |r| r.1 as u128), med(&ten, |r| r.1 as u128), med(&base, |r| r.2), med(&ten, |r| r.2), med(&base, |r| r.3), med(&ten, |r| r.3));
    });
}

#[test]
#[ignore = "requires two federated homeservers (tools/fed_sticker_probe.py); kills server A"]
fn disposable_fed_sticker_pack_remote_server_down() {
    use crate::stickers::{PackEdit, edit, preview, prepare};
    use std::time::Instant;
    runtime().block_on(async {
        let cfg = fed_cfg();
        let (alice, bob) = (fed_user(&cfg, "a", "alice", 700).await, fed_user(&cfg, "b", "bob", 701).await);
        let r = prepare(300, 200, &[200u8; 300 * 200 * 4], false).unwrap();
        edit(&alice.client, PackEdit::Add { pack: None, default_name: "Giu".into(), shortcode: "uno".into(), png: r.png, side: r.side }).await.expect("sticker");
        let room = fed_last_pack_room(&cfg, &alice).await;
        edit(&alice.client, PackEdit::Share { pack: format!("{room}/"), on: true }).await.expect("shared");
        let link = format!("https://matrix.to/#/{room}?via={}", cfg["a"]["name"].as_str().unwrap());
        assert!(std::process::Command::new("kill").args(["-9", &cfg["a"]["pid"].as_u64().unwrap().to_string()]).status().unwrap().success());
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let t = Instant::now();
        let pv = preview(&bob.client, &link).await;
        println!("DOWN preview: {:?} in {:.1}s", pv.map(|p| p.stickers.len()), t.elapsed().as_secs_f32());
        let t = Instant::now();
        let imp = edit(&bob.client, PackEdit::Import { room: link }).await;
        println!("DOWN import: {imp:?} in {:.1}s", t.elapsed().as_secs_f32());
        assert!(imp.is_err() && t.elapsed().as_secs() < 90, "{imp:?}");
        let scope = RoomScope { account_id: bob.account, room_id: matrix_domain::RoomId::new("!none:fed.test") };
        let listed = crate::stickers::packs(&bob.client, bob.account, &scope).await.unwrap();
        assert!(listed.is_empty(), "a failed import leaves nothing: {listed:?}");
    });
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_animated_goes_to_the_gif_pack_and_a_static_one_stays_in_the_chosen_pack() {
    use crate::stickers::{GIF_KEY, PackEdit, edit, is_gif_pack, packs, packs_of_kind, prepare};
    runtime().block_on(async {
        let config = fixture();
        room_request(&config, "alice", reqwest::Method::PUT, "user/@alice:matrix-desktop.test/account_data/m.image_pack.rooms", serde_json::json!({"rooms": {}})).await;
        let alice = login(&config, "alice", 302).await;
        let account = alice.account_id();
        let client = alice.client.unwrap();
        let made = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "gif-route", "visibility": "private"})).await;
        let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(made["room_id"].as_str().unwrap()) };
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let ready = prepare(64, 64, &[200u8; 64 * 64 * 4], false).unwrap();
        edit(&client, PackEdit::Add { pack: None, default_name: "Miei".into(), shortcode: "fermo".into(), png: ready.png, side: ready.side }).await.unwrap();
        // The pack is named by the caller but the animation still goes to the GIF pack, created now.
        let gif = crate::sending::tests::two_frame_gif(40, 30);
        edit(&client, PackEdit::AddAnimated { pack: None, default_name: "Miei".into(), shortcode: "mosso".into(), bytes: gif, mimetype: "image/gif".into(), width: 40, height: 30 }).await.unwrap();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let all = packs(&client, account, &scope).await.unwrap();
        let (gifs, stickers) = (packs_of_kind(all.clone(), true), packs_of_kind(all, false));
        assert_eq!((gifs.len(), stickers.len()), (1, 1));
        assert!(gifs[0].id.ends_with(&format!("/{GIF_KEY}")) && is_gif_pack(&gifs[0].id));
        assert_eq!((gifs[0].name.as_str(), gifs[0].stickers.iter().map(|s| s.shortcode.as_str()).collect::<Vec<_>>()), ("GIF", vec!["mosso"]));
        assert_eq!(stickers[0].stickers.iter().map(|s| s.shortcode.as_str()).collect::<Vec<_>>(), vec!["fermo"]);
        // Renamed, it is still the GIF pack.
        edit(&client, PackEdit::Rename { pack: gifs[0].id.clone(), name: "Animazioni".into() }).await.unwrap();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let gifs = packs_of_kind(packs(&client, account, &scope).await.unwrap(), true);
        assert_eq!((gifs.len(), gifs[0].name.as_str(), gifs[0].stickers.len()), (1, "Animazioni", 1));
    });
}

#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_gif_pack_is_a_standard_image_pack_for_a_second_client_and_survives_a_rename() {
    use crate::stickers::{GIF_KEY, PackEdit, edit, is_gif_pack, packs, packs_of_kind, prepare};
    runtime().block_on(async {
        let config = fixture();
        room_request(&config, "alice", reqwest::Method::PUT, "user/@alice:matrix-desktop.test/account_data/m.image_pack.rooms", serde_json::json!({"rooms": {}})).await;
        let alice = login(&config, "alice", 340).await;
        let account = alice.account_id();
        let client = alice.client.unwrap();
        let made = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"name": "gif-bob", "visibility": "private"})).await;
        let scope = RoomScope { account_id: account, room_id: matrix_domain::RoomId::new(made["room_id"].as_str().unwrap()) };
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        // A static picture first: it must not create or enter the GIF pack.
        let ready = prepare(64, 64, &[200u8; 64 * 64 * 4], false).unwrap();
        edit(&client, PackEdit::Add { pack: None, default_name: "Miei".into(), shortcode: "fermo".into(), png: ready.png, side: ready.side }).await.unwrap();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        assert!(packs_of_kind(packs(&client, account, &scope).await.unwrap(), true).is_empty(), "a static picture must not create the GIF pack");
        // Animated upload: goes to the GIF pack, created now.
        let gif = crate::sending::tests::two_frame_gif(40, 30);
        edit(&client, PackEdit::AddAnimated { pack: None, default_name: "Miei".into(), shortcode: "mosso".into(), bytes: gif, mimetype: "image/gif".into(), width: 40, height: 30 }).await.unwrap();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let gifs = packs_of_kind(packs(&client, account, &scope).await.unwrap(), true);
        assert_eq!(gifs.len(), 1);
        let (room, key) = gifs[0].id.rsplit_once('/').map(|(r, k)| (r.to_owned(), k.to_owned())).unwrap();
        assert_eq!(key, GIF_KEY);
        // Second synthetic client: invited and joined, it reads the raw Matrix state.
        room_request(&config, "alice", reqwest::Method::POST, &format!("rooms/{room}/invite"), serde_json::json!({"user_id": "@bob:matrix-desktop.test"})).await;
        room_request(&config, "bob", reqwest::Method::POST, &format!("rooms/{room}/join"), serde_json::json!({})).await;
        let path = format!("rooms/{room}/state/m.room.image_pack/{GIF_KEY}");
        let raw = room_request(&config, "bob", reqwest::Method::GET, &path, serde_json::json!({})).await;
        assert_eq!(raw["pack"]["display_name"], "GIF", "{raw}");
        assert!(raw["pack"]["usage"].as_array().is_some_and(|u| u.iter().any(|x| x == "sticker")), "{raw}");
        let images = raw["images"].as_object().expect("images map");
        assert_eq!(images.keys().collect::<Vec<_>>(), ["mosso"], "only the animation is in the GIF pack: {raw}");
        let img = &images["mosso"];
        assert!(img["url"].as_str().is_some_and(|u| u.starts_with("mxc://")), "{raw}");
        assert_eq!(img["info"]["mimetype"], "image/gif", "{raw}");
        // Renamed: the display name changes, the state key does not, the engine still finds it.
        edit(&client, PackEdit::Rename { pack: gifs[0].id.clone(), name: "Animazioni".into() }).await.unwrap();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let raw = room_request(&config, "bob", reqwest::Method::GET, &path, serde_json::json!({})).await;
        assert_eq!(raw["pack"]["display_name"], "Animazioni", "{raw}");
        let all = packs(&client, account, &scope).await.unwrap();
        let again = packs_of_kind(all.clone(), true);
        assert!(again.len() == 1 && is_gif_pack(&again[0].id) && again[0].name == "Animazioni", "{all:?}");
        // Edge: a normal pack renamed "GIF" is NOT the GIF pack.
        let normal = packs_of_kind(all, false);
        edit(&client, PackEdit::Rename { pack: normal[0].id.clone(), name: "GIF".into() }).await.unwrap();
        crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
        let all = packs(&client, account, &scope).await.unwrap();
        assert_eq!((packs_of_kind(all.clone(), true).len(), packs_of_kind(all, false).len()), (1, 1));
    });
}
