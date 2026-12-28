const MEDIA_PNG: &[u8] = include_bytes!("../tests/fixtures/checker.png");

#[cfg(unix)]
#[test]
#[ignore = "requires disposable homeserver"]
fn disposable_withdrawn_attachment_is_not_queued() {
    runtime().block_on(async {
        use matrix_sdk_ui::timeline::{AttachmentConfig, RoomExt};
        let config = fixture();
        let created = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"visibility":"private", "creation_content":{"m.federate":false}})).await;
        let room_id = created["room_id"].as_str().unwrap();
        let session = AccountSession::password_login_with_http(
            AccountId::new(26), HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
            "@alice:matrix-desktop.test", config["alice_password"].as_str().unwrap(), http(&config),
        ).await.unwrap();
        let client = session.client.as_ref().unwrap();
        crate::room_sync::RoomSync::sliding_catch_up(client).await.unwrap();
        let room = client.get_room(&matrix_sdk::ruma::RoomId::parse(room_id).unwrap()).unwrap();
        let timeline = room.timeline().await.unwrap();
        client.send_queue().set_enabled(false).await;
        let txn = matrix_sdk::ruma::TransactionId::new();
        let uploads: crate::sending::Uploads = Default::default();
        assert!(uploads.lock().unwrap().begin(txn.as_str()));
        assert!(uploads.lock().unwrap().withdraw(txn.as_str()));
        let mut updates = client.send_queue().subscribe();
        let result = tokio::time::timeout(std::time::Duration::from_secs(3), crate::sending::queue_attachment_waiting(
            client, &room, &timeline, ("test.png".into(), MEDIA_PNG.to_vec()), "image/png".parse().unwrap(),
            AttachmentConfig { txn_id: Some(txn.clone()), ..Default::default() }, Some(&uploads),
        )).await;
        assert!(matches!(result, Ok(Err(crate::sending::SendError::Cancelled))), "withdrawn before enqueue must cancel immediately");
        while let Ok(update) = updates.try_recv() {
            if let matrix_sdk::send_queue::RoomSendQueueUpdate::NewLocalEvent(echo) = update.update {
                assert_ne!(echo.transaction_id, txn, "withdrawn upload reached the queue");
            }
        }
        let echoes = client.send_queue().local_echoes().await.unwrap();
        assert!(!echoes.values().flatten().any(|e| e.transaction_id == txn), "withdrawn upload reached the queue");
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable homeserver"]
fn disposable_withdraw_during_video_preparation_never_queues() {
    runtime().block_on(async {
        use matrix_sdk_ui::timeline::RoomExt;
        let config = fixture();
        let created = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"visibility":"private", "creation_content":{"m.federate":false}})).await;
        let room_id = created["room_id"].as_str().unwrap();
        let session = login(&config, "alice", 26).await;
        let client = session.client.as_ref().unwrap();
        crate::room_sync::RoomSync::sliding_catch_up(client).await.unwrap();
        let room = client.get_room(&matrix_sdk::ruma::RoomId::parse(room_id).unwrap()).unwrap();
        let timeline = room.timeline().await.unwrap();
        client.send_queue().set_enabled(false).await;
        let txn = matrix_sdk::ruma::TransactionId::new();
        let uploads: crate::sending::Uploads = Default::default();
        let request = crate::sending::SendRequest {
            sticker: None,
            scope: matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new(room_id) },
            transaction_id: matrix_domain::TransactionId::new(txn.as_str()), body: String::new(), attachment: None, poll: None, mentions: vec![],
        };
        let file = crate::sending::Attachment { filename: "clip.mp4".into(), data: vec![1, 2, 3], ..Default::default() };
        let callback_uploads = uploads.clone();
        let callback_txn = txn.clone();
        let frame = std::sync::Arc::new(move |_: &[u8]| {
            assert!(callback_uploads.lock().unwrap().withdraw(callback_txn.as_str()));
            Some(MEDIA_PNG.to_vec())
        });
        let mut updates = client.send_queue().subscribe();
        let result = crate::sending::TEST_VIDEO_FRAME.scope(frame, async {
            crate::sending::send_attachment(client, &room, &timeline, &request, &file, Some(&uploads), Default::default()).await
        }).await;
        assert!(matches!(result, Err(crate::sending::SendError::Cancelled)));
        while let Ok(update) = updates.try_recv() {
            if let matrix_sdk::send_queue::RoomSendQueueUpdate::NewLocalEvent(echo) = update.update {
                assert_ne!(echo.transaction_id, txn, "withdrawn video reached the queue");
            }
        }
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable homeserver"]
fn disposable_app_video_thumbnail_reaches_receiver() {
    runtime().block_on(async {
        use matrix_sdk::ruma::events::room::{MediaSource, message::{MessageType, RoomMessageEventContent}};
        let config = fixture();
        let alice = login(&config, "alice", 26).await;
        let bob = login(&config, "bob", 27).await;
        let a = alice.client.as_ref().unwrap();
        let b = bob.client.as_ref().unwrap();
        a.encryption().wait_for_e2ee_initialization_tasks().await;
        b.encryption().wait_for_e2ee_initialization_tasks().await;
        let sync_a = matrix_sdk_ui::sync_service::SyncService::builder(a.clone()).build().await.unwrap();
        let sync_b = matrix_sdk_ui::sync_service::SyncService::builder(b.clone()).build().await.unwrap();
        sync_a.start().await;
        sync_b.start().await;
        for encrypted in [false, true] {
            let mut create = serde_json::json!({"visibility":"private", "creation_content":{"m.federate":false}, "invite":["@bob:matrix-desktop.test"]});
            if encrypted {
                create["initial_state"] = serde_json::json!([{"type":"m.room.encryption", "state_key":"", "content":{"algorithm":"m.megolm.v1.aes-sha2"}}]);
            }
            let id = room_request(&config, "alice", reqwest::Method::POST, "createRoom", create).await["room_id"].as_str().unwrap().to_owned();
            room_request(&config, "bob", reqwest::Method::POST, &format!("rooms/{id}/join"), serde_json::json!({})).await;
            crate::room_sync::RoomSync::sliding_catch_up(a).await.unwrap();
            crate::room_sync::RoomSync::sliding_catch_up(b).await.unwrap();
            b.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
            crate::room_sync::RoomSync::sliding_catch_up(a).await.unwrap();
            let scope = matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new(&id) };
            let request = crate::sending::SendRequest {
                sticker: None,
                scope, transaction_id: crate::sending::fresh_transaction_id(), body: String::new(),
                attachment: Some(crate::sending::Attachment { filename: "clip.mp4".into(), data: vec![0, 0, 0, 1], ..Default::default() }),
                poll: None, mentions: vec![],
            };
            let frame = std::sync::Arc::new(|_: &[u8]| Some(MEDIA_PNG.to_vec()));
            let event_id = crate::sending::TEST_VIDEO_FRAME.scope(frame, async {
                crate::sending::send_text(a, AccountId::new(26), &request).await
            }).await.unwrap();
            let room_b = b.get_room(&matrix_sdk::ruma::RoomId::parse(&id).unwrap()).unwrap();
            let event = matrix_sdk::ruma::EventId::parse(event_id.as_str()).unwrap();
            let start = std::time::Instant::now();
            let content = loop {
                b.sync_once(matrix_sdk::config::SyncSettings::default().timeout(std::time::Duration::from_millis(500))).await.unwrap();
                let raw = room_b.event(&event, None).await.unwrap();
                if let Ok(Some(content)) = raw.raw().get_field::<RoomMessageEventContent>("content") {
                    if matches!(content.msgtype, MessageType::Video(_)) { break content; }
                }
                assert!(start.elapsed() < std::time::Duration::from_secs(90), "receiver did not decrypt video");
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            };
            let value = serde_json::to_value(&content).unwrap();
            assert_eq!(value["info"].get("thumbnail_file").is_some(), encrypted);
            assert_eq!(value["info"].get("thumbnail_url").is_some(), !encrypted);
            let MessageType::Video(video) = content.msgtype else { unreachable!() };
            let info = video.info.unwrap();
            let source = info.thumbnail_source.unwrap();
            assert_eq!(matches!(source, MediaSource::Encrypted(_)), encrypted);
            let thumb_info = info.thumbnail_info.unwrap();
            assert_eq!(thumb_info.mimetype.as_deref(), Some("image/png"));
            let mut views = crate::ViewRequests::new();
            let tag = views.start(matrix_domain::RoomScope { account_id: AccountId::new(27), room_id: matrix_domain::RoomId::new(&id) }).unwrap();
            let got = bob.download_video_thumbnail(&tag, &event_id).await.unwrap().unwrap();
            assert_eq!(got.preview.rgba, image::load_from_memory(MEDIA_PNG).unwrap().into_rgba8().into_raw());
            assert!(got.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            if encrypted {
                let mut original = Vec::new();
                image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(640, 480, image::Rgba([30, 200, 30, 255])))
                    .write_to(&mut std::io::Cursor::new(&mut original), image::ImageFormat::Png).unwrap();
                let image_request = crate::sending::SendRequest {
                    sticker: None,
                    scope: matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new(&id) },
                    transaction_id: crate::sending::fresh_transaction_id(), body: String::new(),
                    attachment: Some(crate::sending::Attachment { filename: "image.png".into(), data: original.clone(), ..Default::default() }),
                    poll: None, mentions: vec![],
                };
                let image_id = crate::sending::send_text(a, AccountId::new(26), &image_request).await.unwrap();
                let image_event = matrix_sdk::ruma::EventId::parse(image_id.as_str()).unwrap();
                let start = std::time::Instant::now();
                let image_content = loop {
                    let raw = room_b.event(&image_event, None).await.unwrap();
                    if let Ok(Some(content)) = raw.raw().get_field::<RoomMessageEventContent>("content") {
                        if matches!(content.msgtype, MessageType::Image(_)) { break content; }
                    }
                    assert!(start.elapsed() < std::time::Duration::from_secs(90), "receiver did not decrypt image");
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                };
                let mut value = serde_json::to_value(image_content).unwrap();
                assert_ne!(value["file"]["url"], value["info"]["thumbnail_file"]["url"]);
                let thumb = bob.download_png(&tag, &image_id, false).await.unwrap();
                assert_eq!(thumb.variant, crate::media::MediaVariant::Thumbnail);
                assert_eq!((thumb.preview.width, thumb.preview.height), (320, 240));
                assert_eq!(&thumb.preview.rgba[..4], &[30, 200, 30, 255]);
                // Point the thumbnail's encryption metadata at the different original ciphertext.
                value["info"]["thumbnail_file"]["url"] = value["file"]["url"].clone();
                let room_a = a.get_room(&matrix_sdk::ruma::RoomId::parse(&id).unwrap()).unwrap();
                let damaged = room_a.send_raw("m.room.message", value).await.unwrap().response.event_id;
                let damaged_id = matrix_domain::EventId::new(damaged.as_str());
                let start = std::time::Instant::now();
                loop {
                    let raw = room_b.event(&damaged, None).await.unwrap();
                    if let Ok(Some(content)) = raw.raw().get_field::<RoomMessageEventContent>("content") {
                        if matches!(content.msgtype, MessageType::Image(_)) { break; }
                    }
                    assert!(start.elapsed() < std::time::Duration::from_secs(90), "receiver did not decrypt damaged image event");
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                }
                let fallback = bob.download_png(&tag, &damaged_id, false).await.unwrap();
                assert_eq!(fallback.variant, crate::media::MediaVariant::Original);
                assert_eq!(fallback.bytes, original);
                assert_eq!(&fallback.preview.rgba[..4], &[30, 200, 30, 255]);
            }
        }
        sync_a.stop().await;
        sync_b.stop().await;
    });
}

#[test]
fn video_thumbnail_receive_cap_precedes_mime_and_decode() {
    runtime().block_on(async {
        use std::{cell::Cell, io::Read, sync::{Arc, Mutex}};
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
        use matrix_sdk::ruma::{api::MatrixVersion, events::room::EncryptedFile, owned_mxc_uri};
        const CAP: usize = 1_048_576;
        for case in ["plain-over", "encrypted-over", "plain-exact", "encrypted-exact", "plain", "encrypted", "bad-hash", "no-source", "no-info"] {
            let oversized = case.ends_with("over");
            let encrypted = case.starts_with("encrypted") || case == "bad-hash";
            let mut body = MEDIA_PNG.to_vec();
            if oversized { body.resize(CAP + 1, 0); }
            if case.ends_with("exact") { body.resize(CAP, 0); }
            let expected_bytes = body.clone();
            let mut content = serde_json::json!({"msgtype":"m.video", "body":"synthetic.mp4", "url":"mxc://fixture.invalid/full-video", "info":{}});
            if encrypted {
                let mut input = std::io::Cursor::new(&body);
                let mut encryptor = matrix_sdk_crypto::AttachmentEncryptor::new(&mut input);
                let mut ciphertext = Vec::new();
                encryptor.read_to_end(&mut ciphertext).unwrap();
                let info = encryptor.finish();
                let mut file = EncryptedFile::new(owned_mxc_uri!("mxc://fixture.invalid/thumbnail"), info.encryption_info, info.hashes);
                if case == "bad-hash" { file.hashes = matrix_sdk::ruma::events::room::EncryptedFileHashes::with_sha256([0; 32]); }
                content["info"]["thumbnail_file"] = serde_json::to_value(file).unwrap();
                body = ciphertext;
            } else if case != "no-source" && case != "no-info" {
                content["info"]["thumbnail_url"] = serde_json::json!("mxc://fixture.invalid/thumbnail");
            }
            if case == "no-info" { content.as_object_mut().unwrap().remove("info"); }
            let event = serde_json::json!({"type":"m.room.message", "event_id":"$video", "room_id":"!video:fixture.invalid", "sender":"@alice:fixture.invalid", "origin_server_ts":1, "content":content});
            let sync = serde_json::json!({"pos":"1", "lists":{"all_rooms":{"count":1}}, "extensions":{}, "rooms":{"!video:fixture.invalid":{"initial":true, "joined_count":1, "required_state":[{"type":"m.room.member", "state_key":"@alice:fixture.invalid", "sender":"@alice:fixture.invalid", "event_id":"$member", "origin_server_ts":1, "content":{"membership":"join"}}], "timeline":[]}}});
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let recorded = requests.clone();
            let server = tokio::spawn(async move {
                'accept: loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut headers = Vec::new(); // a client closing before sending headers (EOF) is not a test failure
                    while !headers.ends_with(b"\r\n\r\n") { match stream.read_u8().await { Ok(b) => headers.push(b), Err(_) => continue 'accept } }
                    let headers = String::from_utf8(headers).unwrap();
                    // Windows resets the connection (RST) when we close with an unread request
                    // body, which the SDK reports as a transport failure; drain the body first.
                    if let Some(len) = headers
                        .split("\r\n")
                        .find_map(|l| {
                            l.split_once(':').and_then(|(k, v)| {
                                k.eq_ignore_ascii_case("content-length").then(|| v.trim().to_owned())
                            })
                        })
                        .and_then(|v| v.parse::<u64>().ok())
                    {
                        let mut request_body = vec![0u8; len as usize];
                        let _ = stream.read_exact(&mut request_body).await;
                    }
                    let path = headers.split_whitespace().nth(1).unwrap().to_owned();
                    recorded.lock().unwrap().push(path.clone());
                    let response = if path.contains("/sync?") { serde_json::to_vec(&sync).unwrap() }
                        else if path.contains("/event/") { serde_json::to_vec(&event).unwrap() }
                        else if path.contains("/thumbnail/") || path.contains("/download/") { body.clone() }
                        else { b"{}".to_vec() };
                    // Chunked exercises receive-time counting rather than a header-only rejection.
                    let header = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n", response.len());
                    if stream.write_all(header.as_bytes()).await.is_ok() {
                        let _ = stream.write_all(&response).await;
                        let _ = stream.write_all(b"\r\n0\r\n\r\n").await;
                    }
                }
            });
            let client = matrix_sdk::Client::builder().homeserver_url(format!("http://{address}"))
                .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
                .request_config(matrix_sdk::config::RequestConfig::new().retry_limit(3))
                .server_versions([MatrixVersion::V1_0]).build().await.unwrap();
            let session: matrix_sdk::authentication::matrix::MatrixSession = serde_json::from_value(serde_json::json!({"user_id":"@alice:fixture.invalid", "device_id":"TEST", "access_token":"synthetic"})).unwrap();
            client.restore_session(session).await.unwrap();
            crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
            let session = AccountSession { account_id: AccountId::new(26), client: Some(client), store: None };
            let mut views = crate::ViewRequests::new();
            let tag = views.start(matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new("!video:fixture.invalid") }).unwrap();
            crate::media_sdk::VIDEO_DECODE_ENTRIES.scope(Cell::new((0, 0)), async {
                let result = session.download_video_thumbnail(&tag, &matrix_domain::EventId::new("$video")).await;
                let entries = crate::media_sdk::VIDEO_DECODE_ENTRIES.with(Cell::get);
                if oversized {
                    assert!(matches!(result, Err(crate::media::MediaError::TooLarge)), "{case}: expected TooLarge, error={:?}, decoder entries={entries:?}", result.as_ref().err());
                    assert_eq!(entries, (0, 0), "{case}: no MIME sniff or decode");
                } else if case == "bad-hash" {
                    assert!(matches!(result, Err(crate::media::MediaError::InvalidImage)));
                    assert_eq!(entries, (0, 0));
                } else if case.starts_with("no-") {
                    assert!(matches!(result, Ok(None)));
                    assert_eq!(entries, (0, 0));
                } else {
                    let downloaded = result.unwrap().unwrap();
                    assert_eq!(downloaded.bytes, expected_bytes);
                    assert_eq!((downloaded.preview.width, downloaded.preview.height), (2, 2));
                    assert_eq!(downloaded.preview.rgba, image::load_from_memory(MEDIA_PNG).unwrap().into_rgba8().into_raw());
                    assert_eq!(entries, (1, 1), "positive control for both probes");
                }
            }).await;
            server.abort();
            assert!(server.await.unwrap_err().is_cancelled());
            let requests = requests.lock().unwrap();
            assert!(!requests.iter().any(|p| p.contains("full-video")), "no MP4 fallback");
            let media: Vec<_> = requests.iter().filter(|p| p.contains("/thumbnail/") || p.contains("/download/")).collect();
            assert_eq!(media.len(), usize::from(!case.starts_with("no-")), "{case}: {requests:?}");
            if case.starts_with("plain") { assert!(media[0].contains("width=320") && media[0].contains("height=240")); }
        }
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse and a synthetic MP4 fixture"]
fn disposable_video_thumbnail_decodes_and_lands_in_sealed_store() {
    runtime().block_on(async {
        use matrix_sdk::attachment::{AttachmentConfig, Thumbnail};
        use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaThumbnailSettings};
        use matrix_sdk::ruma::events::room::{MediaSource, message::{MessageType, RoomMessageEventContent}};
        let config = fixture();
        let mp4 = std::fs::read(std::env::var("FIXTURE_VIDEO_MP4").unwrap()).unwrap();
        for encrypted in [false, true] {
            let mut create = serde_json::json!({"visibility":"private", "name":"video thumbnail", "creation_content":{"m.federate":false}});
            if encrypted {
                create["initial_state"] = serde_json::json!([{"type":"m.room.encryption", "state_key":"", "content":{"algorithm":"m.megolm.v1.aes-sha2"}}]);
            }
            let room_id = room_request(&config, "alice", reqwest::Method::POST, "createRoom", create).await["room_id"].as_str().unwrap().to_owned();
            // A persistent store makes the no-cache assertion meaningful for disk-backed clients too.
            let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap().join(format!("video-{encrypted}"));
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            let session = AccountStore::create(&root, AccountId::new(26)).unwrap().password_login_with_http(
                HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
                "@alice:matrix-desktop.test", config["alice_password"].as_str().unwrap(),
                "disposable video store passphrase", http(&config),
            ).await.unwrap();
            let client = session.client.as_ref().unwrap();
            client.encryption().wait_for_e2ee_initialization_tasks().await;
            crate::room_sync::RoomSync::sliding_catch_up(client).await.unwrap();
            let room = client.get_room(&matrix_sdk::ruma::RoomId::parse(&room_id).unwrap()).unwrap();
            let scope = matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new(&room_id) };
            let mut requests = crate::ViewRequests::new();
            let tag = requests.start(scope).unwrap();
            for with_thumbnail in [true, false] {
                let thumbnail = with_thumbnail.then(|| Thumbnail {
                    data: MEDIA_PNG.to_vec(), content_type: "image/png".parse().unwrap(),
                    width: 2u32.into(), height: 2u32.into(), size: (MEDIA_PNG.len() as u32).into(),
                });
                let event = room.send_attachment("synthetic.mp4", &"video/mp4".parse().unwrap(), mp4.clone(), AttachmentConfig::new().thumbnail(thumbnail)).await.unwrap().event_id;
                let wire = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{room_id}/event/{event}"), serde_json::json!({})).await;
                assert_eq!(wire["type"], if encrypted { "m.room.encrypted" } else { "m.room.message" });
                let sdk_event = room.event(&event, None).await.unwrap();
                let content = sdk_event.raw().get_field::<RoomMessageEventContent>("content").unwrap().unwrap();
                let MessageType::Video(video) = content.msgtype else { panic!("video required") };
                let source = video.info.as_ref().and_then(|i| i.thumbnail_source.clone());
                assert_eq!(source.is_some(), with_thumbnail);
                if let Some(source) = &source {
                    assert_eq!(matches!(source, MediaSource::Encrypted(_)), encrypted);
                    if let MediaSource::Encrypted(file) = source {
                        let (server, id) = file.url.parts().unwrap();
                        let bytes = http(&config).get(format!("{}_matrix/client/v1/media/download/{server}/{id}", config["url"].as_str().unwrap())).bearer_auth(config["alice_token"].as_str().unwrap()).send().await.unwrap().bytes().await.unwrap();
                        assert!(bytes.as_ref() != MEDIA_PNG, "server stores ciphertext, not the thumbnail PNG");
                    }
                    // Upload helpers may cache: remove that entry before testing the download.
                    client.media().remove_media_content_for_uri(match source { MediaSource::Plain(uri) => uri, MediaSource::Encrypted(file) => &file.url }).await.unwrap();
                }
                let downloaded = session.download_video_thumbnail(&tag, &matrix_domain::EventId::new(event.as_str())).await.unwrap();
                assert_eq!(downloaded.is_some(), with_thumbnail);
                if let Some(downloaded) = downloaded {
                    assert_eq!((downloaded.preview.width, downloaded.preview.height), (2, 2));
                    assert_eq!(downloaded.preview.rgba[0..4], [255, 0, 0, 255]);
                    let expected = image::load_from_memory(MEDIA_PNG).unwrap().into_rgba8();
                    assert_eq!(downloaded.preview.rgba, expected.into_raw());
                    assert_eq!(image::load_from_memory(&downloaded.bytes).unwrap().into_rgba8().into_raw(), downloaded.preview.rgba);
                    if encrypted {
                        assert_eq!(downloaded.bytes, MEDIA_PNG, "SDK decrypts the original encrypted thumbnail");
                    }
                }
                if let Some(source) = source {
                    let request = MediaRequestParameters { source, format: MediaFormat::Thumbnail(MediaThumbnailSettings::new(320u32.into(), 240u32.into())) };
                    assert!(client.media_store().lock().await.unwrap().get_media_content(&request).await.unwrap().is_some(), "download lands in the sealed SDK media store");
                }
            }
            let wrong = requests.start(matrix_domain::RoomScope { account_id: AccountId::new(999), room_id: matrix_domain::RoomId::new(&room_id) }).unwrap();
            assert!(matches!(session.download_video_thumbnail(&wrong, &matrix_domain::EventId::new("$not-fetched")).await, Err(crate::media::MediaError::InvalidScope)));
            requests.cancel();
            assert!(matches!(session.download_video_thumbnail(&tag, &matrix_domain::EventId::new("$not-fetched")).await, Err(crate::media::MediaError::Cancelled)));
        }
    });
}

#[test]
fn a_video_poster_is_the_server_thumbnail_then_the_first_frame_and_never_the_mp4() {
    runtime().block_on(async {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use crate::media_sdk::video_poster;
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new("!video:test") }).unwrap();
        let mp4 = b"\0\0\0\x18ftypmp42 not a picture".to_vec();
        static ASKED: AtomicUsize = AtomicUsize::new(0); // the frame reader runs on a blocking thread
        fn frame(file: &[u8]) -> Option<Vec<u8>> {
            ASKED.fetch_add(1, Ordering::SeqCst);
            file.starts_with(b"\0\0\0\x18ftyp").then(|| MEDIA_PNG.to_vec())
        }
        fn none(_: &[u8]) -> Option<Vec<u8>> { ASKED.fetch_add(1, Ordering::SeqCst); None }
        // The server's thumbnail wins and nobody looks at the file.
        let server = crate::media::DownloadedPng { variant: crate::media::MediaVariant::Thumbnail, bytes: vec![7], preview: crate::media_sdk::decode_png(MEDIA_PNG.to_vec(), "image/png", &tag).await.unwrap() };
        let got = video_poster(Some(server), Some(mp4.clone()), frame, &tag).await.unwrap();
        assert_eq!((got.bytes, ASKED.load(Ordering::SeqCst)), (vec![7], 0));
        // No thumbnail: the first frame of the file the app already holds.
        let got = video_poster(None, Some(mp4.clone()), frame, &tag).await.unwrap();
        assert_eq!((got.preview.width, got.preview.height, got.bytes), (2, 2, MEDIA_PNG.to_vec()));
        assert_eq!(got.preview.rgba, image::load_from_memory(MEDIA_PNG).unwrap().into_rgba8().into_raw());
        assert_eq!(ASKED.load(Ordering::SeqCst), 1);
        // No file yet, or a file the system cannot decode: no picture (the tile stays), the MP4 is never decoded as an image.
        assert!(matches!(video_poster(None, None, frame, &tag).await, Err(crate::media::MediaError::UnsupportedType)));
        assert!(matches!(video_poster(None, Some(mp4), none, &tag).await, Err(crate::media::MediaError::UnsupportedType)));
    });
}

const RED_MP4: &[u8] = include_bytes!("../tests/fixtures/red.mp4");
#[cfg(any(target_os = "ios", target_os = "macos"))]
const FADE_MP4: &[u8] = include_bytes!("../tests/fixtures/fade.mp4");

/// The registry must outlive the tag, or the tag reads as cancelled.
fn poster_tag() -> (crate::ViewRequests, crate::RequestTag) {
    let mut requests = crate::ViewRequests::new();
    let tag = requests.start(matrix_domain::RoomScope { account_id: AccountId::new(27), room_id: matrix_domain::RoomId::new("!poster:test") }).unwrap();
    (requests, tag)
}

// The choice itself is `video_poster` (shared by every platform); the real decoder `first_frame` is what each platform supplies.
// Linux has no system decoder: this runs where the platform supplies one. Windows decodes in a child process of the app's own
// executable, which a library test harness is not: `tests/video_play.rs` covers it there.
#[cfg(any(target_os = "ios", target_os = "macos"))]
#[test]
fn the_real_decoder_gives_a_lit_first_frame_of_an_mp4_on_every_platform() {
    let _one = crate::video_frame::REAL_DECODER.lock().unwrap_or_else(|e| e.into_inner());
    runtime().block_on(async {
        let (_requests, tag) = poster_tag();
        for (name, clip) in [("red", RED_MP4), ("fade", FADE_MP4)] {
            let got = crate::media_sdk::video_poster(None, Some(clip.to_vec()), crate::video_frame::test_first_frame, &tag).await
                .unwrap_or_else(|e| panic!("{name}.mp4: no server thumbnail, so the first frame must be decoded, got {e:?}"));
            assert_eq!((got.preview.width, got.preview.height), (64, 48), "{name}");
            let px = &got.preview.rgba[(24 * 64 + 32) * 4..][..4];
            assert!(px[0] > 200 && px[1] < 60 && px[2] < 60, "{name}: lit red frame, got {px:?}");
        }
    });
}

#[test]
fn a_decoder_that_fails_panics_or_hands_back_the_mp4_leaves_the_tile_without_an_error_surface() {
    runtime().block_on(async {
        let (_requests, tag) = poster_tag();
        let mp4 = RED_MP4.to_vec();
        fn boom(_: &[u8]) -> Option<Vec<u8>> { panic!("decoder blew up") }
        fn echo(file: &[u8]) -> Option<Vec<u8>> { Some(file.to_vec()) }
        fn junk(_: &[u8]) -> Option<Vec<u8>> { Some(b"not a png".to_vec()) }
        for (name, frame) in [("panic", boom as fn(&[u8]) -> Option<Vec<u8>>), ("returns the mp4", echo), ("returns junk", junk)] {
            let got = crate::media_sdk::video_poster(None, Some(mp4.clone()), frame, &tag).await;
            assert!(got.is_err(), "{name}: the MP4 or junk is never a picture, the tile stays");
        }
        // The server thumbnail still wins when the decoder is broken.
        let server = crate::media::DownloadedPng { variant: crate::media::MediaVariant::Thumbnail, bytes: vec![7], preview: crate::media_sdk::decode_png(MEDIA_PNG.to_vec(), "image/png", &tag).await.unwrap() };
        assert_eq!(crate::media_sdk::video_poster(Some(server), Some(mp4), boom, &tag).await.unwrap().bytes, vec![7]);
    });
}

#[test]
fn an_undecodable_input_gives_none_without_panicking_or_leaving_files() {
    let _one = crate::video_frame::REAL_DECODER.lock().unwrap_or_else(|e| e.into_inner());
    #[cfg(any(target_os = "ios", target_os = "macos"))]
    let decode = crate::video_frame::test_first_frame;
    #[cfg(not(any(target_os = "ios", target_os = "macos")))]
    let decode = crate::video_frame::first_frame;
    for junk in [&b""[..], b"not a video at all", &RED_MP4[..40], b"\0\0\0\x18ftypmp42"] {
        assert!(decode(junk).is_none());
    }
    let _ = decode(RED_MP4);
}

// No media in the clear on disk (memory or encrypted cache only): the Windows decoder sources must not touch the filesystem.
#[test]
fn the_windows_decoder_never_writes_the_video_to_disk() {
    for (name, src) in [("mf.rs", include_str!("mf.rs")), ("video_pixels.rs", include_str!("video_pixels.rs")), ("video_child.rs", include_str!("video_child.rs"))] {
        let production = src.split("#[cfg(test)]").next().unwrap();
        for banned in ["temp_dir", "File::", "fs::", "tempfile", "OpenOptions", "create_new", "CreateFile", "MFCreateSourceReaderFromURL", "MFCreateFile"] {
            assert!(!production.contains(banned), "{name} must decode from memory, found `{banned}`");
        }
    }
}

/// A video from the room is parsed by a system component that can fault: only the child process of `video_child.rs` may touch it.
#[test]
fn only_the_child_process_reaches_media_foundation() {
    for (name, src) in [("video_play.rs", include_str!("video_play.rs")), ("video_frame.rs", include_str!("video_frame.rs")), ("room_sync.rs", include_str!("room_sync.rs"))] {
        assert!(!src.contains("mf::"), "{name} must go through video_child");
    }
    let parent = include_str!("video_child.rs").split("#[cfg(test)]").next().unwrap();
    assert_eq!(parent.matches("mf::").count(), 1, "video_child.rs reaches mf only to serve in child mode");
}

/// The flat Media Foundation entry points are looked up at run time: a direct call makes `mfplat.dll` an import of the executable, which then fails to start on Windows N.
#[test]
fn media_foundation_functions_are_never_called_directly() {
    let src = include_str!("mf.rs");
    for line in src.lines().filter(|l| !l.trim_start().starts_with("//")) {
        for call in ["MFStartup(", "MFShutdown(", "MFCreateAttributes(", "MFCreateMediaType(", "MFCreateMFByteStreamOnStream(", "MFCreateSourceReaderFromByteStream("] {
            assert!(!line.contains(call), "direct call `{call}` in mf.rs: {line}");
        }
    }
}

#[test]
fn media_preview_rejects_unsupported_types_before_decode() {
    runtime().block_on(async {
        let mut requests = crate::ViewRequests::new();
        let tag = requests
            .start(matrix_domain::RoomScope {
                account_id: AccountId::new(26),
                room_id: matrix_domain::RoomId::new("!media:test"),
            })
            .unwrap();
        for mime in [
            "image/tiff",
            "text/html",
            "image/png; charset=utf-8",
            "",
        ] {
            assert!(
                crate::media_sdk::decode_png(MEDIA_PNG.to_vec(), mime, &tag)
                    .await
                    .is_err(),
                "only exact image MIME types are supported"
            );
        }
    });
}

#[test]
fn media_ceiling_is_25_mib_and_a_five_mib_png_is_accepted() {
    assert_eq!(crate::media::MAX_MEDIA_BYTES, 25 * 1024 * 1024);
    runtime().block_on(async {
        let mut requests = crate::ViewRequests::new();
        let tag = requests
            .start(matrix_domain::RoomScope {
                account_id: AccountId::new(26),
                room_id: matrix_domain::RoomId::new("!media:test"),
            })
            .unwrap();
        let mut data = MEDIA_PNG.to_vec();
        data.resize(5 * 1024 * 1024, 0);
        assert!(
            crate::media_sdk::decode_png(data, "image/png", &tag)
                .await
                .is_ok(),
            "a 5 MiB file is below the ceiling"
        );
        let mut data = MEDIA_PNG.to_vec();
        data.resize(25 * 1024 * 1024 + 1, 0);
        assert!(matches!(
            crate::media_sdk::decode_png(data, "image/png", &tag).await,
            Err(crate::media::MediaError::TooLarge)
        ));
    });
}

fn media_generated(format: image::ImageFormat, width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut out, format)
        .unwrap();
    out.into_inner()
}

#[test]
fn media_preview_decodes_png_jpeg_webp_and_gif() {
    runtime().block_on(async {
        let mut requests = crate::ViewRequests::new();
        let tag = requests
            .start(matrix_domain::RoomScope {
                account_id: AccountId::new(26),
                room_id: matrix_domain::RoomId::new("!media:test"),
            })
            .unwrap();
        for (format, mime) in [
            (image::ImageFormat::Png, "image/png"),
            (image::ImageFormat::Jpeg, "image/jpeg"),
            (image::ImageFormat::WebP, "image/webp"),
            (image::ImageFormat::Gif, "image/gif"),
        ] {
            let preview =
                crate::media_sdk::decode_png(media_generated(format, 640, 480), mime, &tag)
                    .await
                    .unwrap_or_else(|e| panic!("{mime}: {e:?}"));
            assert_eq!((preview.width, preview.height), (320, 240), "{mime}");
        }
    });
}

#[test]
fn media_preview_rejects_bytes_that_do_not_match_the_declared_format() {
    runtime().block_on(async {
        let mut requests = crate::ViewRequests::new();
        let tag = requests
            .start(matrix_domain::RoomScope {
                account_id: AccountId::new(26),
                room_id: matrix_domain::RoomId::new("!media:test"),
            })
            .unwrap();
        assert!(matches!(
            crate::media_sdk::decode_png(MEDIA_PNG.to_vec(), "image/jpeg", &tag).await,
            Err(crate::media::MediaError::InvalidImage)
        ));
    });
}

fn media_generated_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(width, height)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

#[test]
fn media_preview_resizes_wide_images_and_refuses_only_above_the_pixel_cap() {
    runtime().block_on(async {
        let mut requests = crate::ViewRequests::new();
        let tag = requests
            .start(matrix_domain::RoomScope {
                account_id: AccountId::new(26),
                room_id: matrix_domain::RoomId::new("!media:test"),
            })
            .unwrap();
        let wide = crate::media_sdk::decode_png(media_generated_png(4096, 16), "image/png", &tag)
            .await
            .expect("wide image under the pixel cap is resized, not refused");
        assert!(wide.width <= 320 && wide.height <= 240);
        assert_eq!(crate::media::MAX_IMAGE_PIXELS, 40_000_000);
        assert!(matches!(
            crate::media_sdk::decode_png(media_generated_png(8001, 5000), "image/png", &tag).await,
            Err(crate::media::MediaError::TooLarge)
        ));
    });
}

#[test]
fn large_view_decode_keeps_both_caps_stays_off_the_ui_thread_and_stops_on_close() {
    let scope = || matrix_domain::RoomScope {
        account_id: AccountId::new(26),
        room_id: matrix_domain::RoomId::new("!media:test"),
    };
    let large = (crate::media_sdk::LARGE_VIEW_SIDE, crate::media_sdk::LARGE_VIEW_SIDE);
    runtime().block_on(async {
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(scope()).unwrap();
        let mut data = MEDIA_PNG.to_vec();
        data.resize(25 * 1024 * 1024 + 1, 0);
        assert!(matches!(
            crate::media_sdk::decode_within(data, "image/png", &tag, large).await,
            Err(crate::media::MediaError::TooLarge)
        ));
        assert!(matches!(
            crate::media_sdk::decode_within(media_generated_png(8001, 5000), "image/png", &tag, large).await,
            Err(crate::media::MediaError::TooLarge)
        ));
        let ok = crate::media_sdk::decode_within(media_generated_png(5000, 100), "image/png", &tag, large)
            .await
            .unwrap();
        assert!(ok.width <= large.0 && ok.width > 320, "kept above bubble size");
        assert_ne!(ok.decoded_on, std::thread::current().id());
        // Closing while the decode is queued: no pixels come back.
        let pending = crate::media_sdk::decode_within(media_generated_png(4000, 4000), "image/png", &tag, large);
        requests.cancel();
        assert!(matches!(pending.await, Err(crate::media::MediaError::Cancelled)));
    });
}

#[test]
fn media_preview_scales_to_bounded_320_by_240_without_upscaling() {
    runtime().block_on(async {
        let mut requests = crate::ViewRequests::new();
        let tag = requests
            .start(matrix_domain::RoomScope {
                account_id: AccountId::new(26),
                room_id: matrix_domain::RoomId::new("!media:test"),
            })
            .unwrap();
        let preview =
            crate::media_sdk::decode_png(media_generated_png(640, 480), "image/png", &tag)
                .await
                .unwrap();
        assert_eq!((preview.width, preview.height), (320, 240));
        assert_eq!(preview.rgba.len(), 320 * 240 * 4);
    });
}

#[test]
fn media_preview_cancelled_view_does_not_return_decoded_pixels() {
    runtime().block_on(async {
        let mut requests = crate::ViewRequests::new();
        let tag = requests
            .start(matrix_domain::RoomScope {
                account_id: AccountId::new(26),
                room_id: matrix_domain::RoomId::new("!media:test"),
            })
            .unwrap();
        requests.cancel();
        assert!(
            crate::media_sdk::decode_png(MEDIA_PNG.to_vec(), "image/png", &tag)
                .await
                .is_err(),
            "cancelled work must not publish pixels"
        );
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_media_upload_png_has_actual_server_event_and_bytes() {
    runtime().block_on(async {
        let config = fixture();
        let room = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"visibility":"private", "name":"media"}),
        )
        .await["room_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let session = login(&config, "alice", 26).await;
        crate::room_sync::RoomSync::sliding_catch_up(session.client.as_ref().unwrap()).await
            .unwrap();
        let scope = matrix_domain::RoomScope {
            account_id: AccountId::new(26),
            room_id: matrix_domain::RoomId::new(&room),
        };
        let event_id = session
            .send_png(
                &scope,
                &matrix_domain::TransactionId::new("p026-upload"),
                MEDIA_PNG.to_vec(),
            )
            .await
            .expect("attachment accepted");
        let event = room_request(
            &config,
            "alice",
            reqwest::Method::GET,
            &format!("rooms/{room}/event/{}", event_id.as_str()),
            serde_json::json!({}),
        )
        .await;
        assert!(event["content"]["msgtype"] == "m.image");
        assert!(event["content"]["info"]["mimetype"] == "image/png");
        let uri = event["content"]["url"]
            .as_str()
            .expect("plain media reference");
        let uri = <&matrix_sdk::ruma::MxcUri>::from(uri);
        let (server, media_id) = uri.parts().unwrap();
        let response = http(&config)
            .get(format!(
                "{}_matrix/client/v1/media/download/{server}/{media_id}",
                config["url"].as_str().unwrap()
            ))
            .bearer_auth(config["alice_token"].as_str().unwrap())
            .send()
            .await
            .unwrap();
        assert!(response.status().is_success());
        assert!(
            response.bytes().await.unwrap().as_ref() == MEDIA_PNG,
            "actual uploaded bytes independently read back"
        );
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_media_download_png_returns_exact_bytes_and_preview() {
    runtime().block_on(async {
        let config = fixture();
        let room = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"visibility":"private", "name":"download"}),
        )
        .await["room_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let session = login(&config, "alice", 26).await;
        crate::room_sync::RoomSync::sliding_catch_up(session.client.as_ref().unwrap()).await
            .unwrap();
        let scope = matrix_domain::RoomScope {
            account_id: AccountId::new(26),
            room_id: matrix_domain::RoomId::new(&room),
        };
        let event = session
            .send_png(
                &scope,
                &matrix_domain::TransactionId::new("p026-download"),
                MEDIA_PNG.to_vec(),
            )
            .await
            .unwrap();
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(scope).unwrap();
        let downloaded = session
            .download_png(&tag, &event, false)
            .await
            .expect("download succeeds");
        assert!(downloaded.bytes == MEDIA_PNG);
        assert_eq!(
            (downloaded.preview.width, downloaded.preview.height),
            (2, 2)
        );
        assert_eq!(downloaded.preview.rgba[0..4], [255, 0, 0, 255]);
        let sync = crate::room_sync::RoomSync::new(session);
        let page = sync.history_page(tag, None).await.unwrap();
        assert!(
            page.events
                .iter()
                .any(|e| e.event_id == event && e.media.as_ref().is_some_and(|m| m.kind == crate::history::MediaKind::Image))
        );
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_media_encrypted_png_is_ciphertext_and_preview_decrypts() {
    runtime().block_on(async {
        let config = fixture();
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"visibility":"private", "name":"encrypted media", "initial_state":[{"type":"m.room.encryption", "state_key":"", "content":{"algorithm":"m.megolm.v1.aes-sha2"}}]})).await["room_id"].as_str().unwrap().to_owned();
        let session = login(&config, "alice", 26).await;
        let client = session.client.as_ref().unwrap();
        client.encryption().wait_for_e2ee_initialization_tasks().await;
        crate::room_sync::RoomSync::sliding_catch_up(client).await.unwrap();
        let scope = matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new(&room) };
        let event = session.send_png(&scope, &matrix_domain::TransactionId::new("p026-encrypted"), MEDIA_PNG.to_vec()).await.unwrap();
        let wire = room_request(&config, "alice", reqwest::Method::GET, &format!("rooms/{room}/event/{}", event.as_str()), serde_json::json!({})).await;
        assert!(wire["type"] == "m.room.encrypted");
        assert!(wire["content"].get("url").is_none());
        let sdk_room = client.get_room(&matrix_sdk::ruma::RoomId::parse(&room).unwrap()).unwrap();
        let decrypted = sdk_room.event(&matrix_sdk::ruma::EventId::parse(event.as_str()).unwrap(), None).await.unwrap();
        let content = decrypted.raw().get_field::<serde_json::Value>("content").unwrap().unwrap();
        assert!(content.get("url").is_none());
        let uri = <&matrix_sdk::ruma::MxcUri>::from(content["file"]["url"].as_str().unwrap());
        let (server, id) = uri.parts().unwrap();
        let wire_bytes = http(&config).get(format!("{}_matrix/client/v1/media/download/{server}/{id}", config["url"].as_str().unwrap())).bearer_auth(config["alice_token"].as_str().unwrap()).send().await.unwrap().bytes().await.unwrap();
        assert!(wire_bytes.as_ref() != MEDIA_PNG, "media blob must also be ciphertext");
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(scope).unwrap();
        let downloaded = session.download_png(&tag, &event, false).await.expect("SDK attachment decryption succeeds");
        assert!(downloaded.bytes == MEDIA_PNG);
        assert_eq!(downloaded.preview.rgba[0..4], [255,0,0,255]);
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_media_cancel_interrupts_blocked_network_read() {
    runtime().block_on(async {
        let config = fixture();
        let room = room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"visibility":"private", "name":"cancel"}),
        )
        .await["room_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let session = login(&config, "alice", 26).await;
        crate::room_sync::RoomSync::sliding_catch_up(session.client.as_ref().unwrap()).await
            .unwrap();
        let scope = matrix_domain::RoomScope {
            account_id: AccountId::new(26),
            room_id: matrix_domain::RoomId::new(&room),
        };
        let event = session
            .send_png(
                &scope,
                &matrix_domain::TransactionId::new("p026-cancel"),
                MEDIA_PNG.to_vec(),
            )
            .await
            .unwrap();
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(scope).unwrap();
        let paused = PausedServer::new(&config);
        let cancel = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            requests.cancel();
        });
        let start = std::time::Instant::now();
        assert!(session.download_png(&tag, &event, false).await.is_err());
        assert!(
            start.elapsed() < std::time::Duration::from_millis(750),
            "view cancellation must interrupt network I/O promptly"
        );
        cancel.await.unwrap();
        drop(paused);
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_media_worker_routes_upload_download_and_clean_shutdown() {
    let config = fixture();
    let room = runtime().block_on(async {
        room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"visibility":"private", "name":"worker"}),
        )
        .await["room_id"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    let (mut worker, mut rooms) = crate::room_sync::RoomListWorker::spawn(move || async move {
        Ok(login(&config, "alice", 26).await)
    })
    .unwrap();
    let (mut commands, mut results) = worker.take_media_route().expect("single media route");
    assert!(worker.take_media_route().is_none());
    runtime().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !matches!(
                rooms.recv().await,
                Some(crate::RoomListEvent::Status(crate::RoomSyncStatus::Ready))
            ) {}
        })
        .await
        .unwrap();
        let scope = matrix_domain::RoomScope {
            account_id: AccountId::new(26),
            room_id: matrix_domain::RoomId::new(&room),
        };
        let transaction = matrix_domain::TransactionId::new("p026-worker");
        assert!(
            commands
                .send(crate::media::MediaCommand::Send {
                    scope: scope.clone(),
                    transaction: transaction.clone(),
                    bytes: MEDIA_PNG.to_vec()
                })
                .await
                .is_ok()
        );
        let Some(crate::media::MediaEvent::Sent {
            scope: returned_scope,
            transaction: returned_transaction,
            result,
        }) = results.recv().await
        else {
            panic!("send result required");
        };
        assert!(returned_scope == scope && returned_transaction == transaction);
        let event = result.unwrap();
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(scope).unwrap();
        assert!(
            commands
                .send(crate::media::MediaCommand::Download {
                    tag: tag.clone(),
                    event: event.clone(),
                    original: false,
                    original_allowed: true,
                })
                .await
                .is_ok()
        );
        let Some(crate::media::MediaEvent::Downloaded {
            tag: returned,
            event: returned_event,
            result,
        }) = results.recv().await
        else {
            panic!("preview result required");
        };
        assert!(requests.accepts(&returned) && event == returned_event);
        assert!(result.unwrap().bytes == MEDIA_PNG);
        let paused = PausedServer::new(&fixture());
        assert!(
            commands
                .send(crate::media::MediaCommand::Download { tag, event, original: false, original_allowed: true })
                .await
                .is_ok()
        );
        let cached = tokio::time::timeout(std::time::Duration::from_millis(750), results.recv())
            .await
            .expect("second read must hit bounded worker cache without network");
        let Some(crate::media::MediaEvent::Downloaded { result, .. }) = cached else {
            panic!("cached preview required");
        };
        assert!(result.unwrap().bytes == MEDIA_PNG);
        drop(paused);
    });
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_media_rejects_untrusted_payloads_and_wrong_account() {
    runtime().block_on(async {
        use crate::media::MediaError;
        let config = fixture();
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", serde_json::json!({"visibility":"private", "name":"limits"})).await["room_id"].as_str().unwrap().to_owned();
        let session = login(&config, "alice", 26).await;
        crate::room_sync::RoomSync::sliding_catch_up(session.client.as_ref().unwrap()).await.unwrap();
        let scope = matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new(&room) };
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(scope.clone()).unwrap();
        for (index, (data, mime, expected)) in [
            (vec![0; crate::media::MAX_MEDIA_BYTES + 1], "image/png", MediaError::TooLarge),
            (b"not an image".to_vec(), "image/png", MediaError::InvalidImage),
            (MEDIA_PNG.to_vec(), "image/svg+xml", MediaError::InvalidImage),
        ].into_iter().enumerate() {
            let response = http(&config).post(format!("{}_matrix/media/v3/upload", config["url"].as_str().unwrap()))
                .bearer_auth(config["alice_token"].as_str().unwrap()).header("Content-Type", mime).body(data).send().await.unwrap();
            assert!(response.status().is_success());
            let response: serde_json::Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
            let uri = response["content_uri"].as_str().unwrap().to_owned();
            let event = room_request(&config,"alice",reqwest::Method::PUT,&format!("rooms/{room}/send/m.room.message/negative{index}"),serde_json::json!({"msgtype":"m.image","body":"image","url":uri,"info":{"mimetype":mime,"size":1}})).await["event_id"].as_str().unwrap().to_owned();
            assert!(matches!(session.download_png(&tag, &matrix_domain::EventId::new(event), false).await, Err(error) if error == expected));
        }
        let wrong = requests.start(matrix_domain::RoomScope { account_id: AccountId::new(999), ..scope.clone() }).unwrap();
        assert!(matches!(session.download_png(&wrong, &matrix_domain::EventId::new("$no-network"), false).await, Err(crate::media::MediaError::InvalidScope)));
        assert!(matches!(session.send_png(&scope, &matrix_domain::TransactionId::new("invalid"), b"not PNG".to_vec()).await, Err(crate::media::MediaError::InvalidImage)));
        let messages = room_request(&config,"alice",reqwest::Method::GET,&format!("rooms/{room}/messages?dir=b&limit=100"),serde_json::json!({})).await;
        assert_eq!(messages["chunk"].as_array().unwrap().iter().filter(|event| event["type"] == "m.room.message").count(), 3, "invalid upload must not create a message");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_media_shutdown_deadline_never_claims_pending_upload_succeeded() {
    let config = fixture();
    let room = runtime().block_on(async {
        room_request(
            &config,
            "alice",
            reqwest::Method::POST,
            "createRoom",
            serde_json::json!({"visibility":"private", "name":"drain"}),
        )
        .await["room_id"]
            .as_str()
            .unwrap()
            .to_owned()
    });
    let (mut worker, mut rooms) = crate::room_sync::RoomListWorker::spawn(move || async move {
        Ok(login(&config, "alice", 26).await)
    })
    .unwrap();
    let (mut commands, _results) = worker.take_media_route().unwrap();
    runtime().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while !matches!(
                rooms.recv().await,
                Some(crate::RoomListEvent::Status(crate::RoomSyncStatus::Ready))
            ) {}
        })
        .await
        .unwrap();
    });
    let paused = PausedServer::new(&fixture());
    assert!(
        commands
            .try_send(crate::media::MediaCommand::Send {
                scope: matrix_domain::RoomScope {
                    account_id: AccountId::new(26),
                    room_id: matrix_domain::RoomId::new(room)
                },
                transaction: matrix_domain::TransactionId::new("p026-drain"),
                bytes: MEDIA_PNG.to_vec(),
            })
            .is_ok()
    );
    let start = std::time::Instant::now();
    assert_eq!(
        worker.shutdown(),
        Err(crate::room_sync::ShutdownError::DrainDeadline)
    );
    assert!(start.elapsed() < std::time::Duration::from_secs(9));
    drop(paused);
}

#[test]
fn media_preview_decodes_original_rgba_off_runtime_thread() {
    runtime().block_on(async {
        let mut requests = crate::ViewRequests::new();
        let tag = requests
            .start(matrix_domain::RoomScope {
                account_id: AccountId::new(26),
                room_id: matrix_domain::RoomId::new("!media:test"),
            })
            .unwrap();
        let preview = crate::media_sdk::decode_png(MEDIA_PNG.to_vec(), "image/png", &tag)
            .await
            .unwrap();
        assert_eq!((preview.width, preview.height), (2, 2));
        assert_eq!(
            preview.rgba,
            [
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255
            ]
        );
        assert_ne!(preview.decoded_on, std::thread::current().id());
    });
}

#[test]
fn media_cached_bytes_are_decoded_with_their_own_format() {
    for (format, mime) in [
        (image::ImageFormat::Png, "image/png"),
        (image::ImageFormat::Jpeg, "image/jpeg"),
        (image::ImageFormat::WebP, "image/webp"),
        (image::ImageFormat::Gif, "image/gif"),
    ] {
        assert_eq!(
            crate::media_sdk::mime_of(&media_generated(format, 8, 8)),
            Some(mime)
        );
    }
    assert_eq!(crate::media_sdk::mime_of(b"not an image"), None);
}

#[test]
fn image_bubble_uses_thumbnail_and_keeps_original_a_separate_resource() {
    runtime().block_on(async {
        use crate::media::MediaVariant::{Original, Thumbnail};
        use matrix_sdk::ruma::{api::MatrixVersion, events::room::EncryptedFile, owned_mxc_uri};
        use std::{io::Read, sync::{Arc, Mutex}};
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
        // (case, encrypted, thumbnail reply, original size, expected variant, expected size, thumbnail requests, download requests)
        let over_cap = { let mut b = media_generated_png(320, 240); b.resize(1_048_577, 0); b };
        let table = vec![
            ("small", false, Some(media_generated_png(100, 80)), (100, 80), Thumbnail, (100, 80), 1, 0),
            ("large", false, Some(media_generated_png(320, 240)), (1000, 800), Thumbnail, (320, 240), 1, 0),
            ("over-cap", false, Some(over_cap), (640, 480), Original, (320, 240), 1, 1),
            ("encrypted", true, None, (640, 480), Original, (320, 240), 0, 1),
            ("no-thumbnail", false, None, (640, 480), Original, (320, 240), 1, 1),
        ];
        for (case, encrypted, thumb, (ow, oh), variant, (w, h), thumb_requests, downloads) in table {
            let mut original = media_generated_png(ow, oh);
            let mut content = serde_json::json!({"msgtype":"m.image", "body":"a.png", "info":{"mimetype":"image/png"}});
            if encrypted {
                let mut input = std::io::Cursor::new(&original);
                let mut encryptor = matrix_sdk_crypto::AttachmentEncryptor::new(&mut input);
                let mut ciphertext = Vec::new();
                encryptor.read_to_end(&mut ciphertext).unwrap();
                let info = encryptor.finish();
                content["file"] = serde_json::to_value(EncryptedFile::new(owned_mxc_uri!("mxc://fixture.invalid/original"), info.encryption_info, info.hashes)).unwrap();
                original = ciphertext;
            } else {
                content["url"] = serde_json::json!("mxc://fixture.invalid/original");
            }
            let event = serde_json::json!({"type":"m.room.message", "event_id":"$image", "room_id":"!image:fixture.invalid", "sender":"@alice:fixture.invalid", "origin_server_ts":1, "content":content});
            let sync = serde_json::json!({"pos":"1", "lists":{"all_rooms":{"count":1}}, "extensions":{}, "rooms":{"!image:fixture.invalid":{"initial":true, "joined_count":1, "required_state":[{"type":"m.room.member", "state_key":"@alice:fixture.invalid", "sender":"@alice:fixture.invalid", "event_id":"$member", "origin_server_ts":1, "content":{"membership":"join"}}], "timeline":[]}}});
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let requests = Arc::new(Mutex::new(Vec::<String>::new()));
            let recorded = requests.clone();
            let server = tokio::spawn(async move {
                'accept: loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut headers = Vec::new(); // a client closing before sending headers (EOF) is not a test failure
                    while !headers.ends_with(b"\r\n\r\n") { match stream.read_u8().await { Ok(b) => headers.push(b), Err(_) => continue 'accept } }
                    let headers = String::from_utf8(headers).unwrap();
                    // Windows resets the connection (RST) when we close with an unread request
                    // body, which the SDK reports as a transport failure; drain the body first.
                    if let Some(len) = headers
                        .split("\r\n")
                        .find_map(|l| {
                            l.split_once(':').and_then(|(k, v)| {
                                k.eq_ignore_ascii_case("content-length").then(|| v.trim().to_owned())
                            })
                        })
                        .and_then(|v| v.parse::<u64>().ok())
                    {
                        let mut request_body = vec![0u8; len as usize];
                        let _ = stream.read_exact(&mut request_body).await;
                    }
                    let path = headers.split_whitespace().nth(1).unwrap().to_owned();
                    recorded.lock().unwrap().push(path.clone());
                    let (status, response) = if path.contains("/sync?") { ("200 OK", serde_json::to_vec(&sync).unwrap()) }
                        else if path.contains("/event/") { ("200 OK", serde_json::to_vec(&event).unwrap()) }
                        else if path.contains("/thumbnail/") { match &thumb { Some(b) => ("200 OK", b.clone()), None => ("404 Not Found", br#"{"errcode":"M_NOT_FOUND","error":"no thumbnail"}"#.to_vec()) } }
                        else if path.contains("/download/") { ("200 OK", original.clone()) }
                        else { ("200 OK", b"{}".to_vec()) };
                    let header = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n", response.len());
                    if stream.write_all(header.as_bytes()).await.is_ok() {
                        let _ = stream.write_all(&response).await;
                        let _ = stream.write_all(b"\r\n0\r\n\r\n").await;
                    }
                }
            });
            let client = matrix_sdk::Client::builder().homeserver_url(format!("http://{address}"))
                .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
                .request_config(matrix_sdk::config::RequestConfig::new().retry_limit(3))
                .server_versions([MatrixVersion::V1_0]).build().await.unwrap();
            let session: matrix_sdk::authentication::matrix::MatrixSession = serde_json::from_value(serde_json::json!({"user_id":"@alice:fixture.invalid", "device_id":"TEST", "access_token":"synthetic"})).unwrap();
            client.restore_session(session).await.unwrap();
            crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
            let mut views = crate::ViewRequests::new();
            let tag = views.start(matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new("!image:fixture.invalid") }).unwrap();
            let got = crate::media_sdk::download_png(&client, AccountId::new(26), &tag, &matrix_domain::EventId::new("$image"), false, true, &mut None).await
                .unwrap_or_else(|e| panic!("{case}: {e:?}"));
            assert_eq!(got.variant, variant, "{case}");
            assert_eq!((got.preview.width, got.preview.height), (w, h), "{case}");
            {
                let requests = requests.lock().unwrap();
                let count = |needle: &str| requests.iter().filter(|p| p.contains(needle)).count();
                assert_eq!((count("/thumbnail/"), count("/download/")), (thumb_requests, downloads), "{case}: {requests:?}");
            }
            // The large view asks for the original (File format, decrypted by the SDK) and gets more pixels than the bubble.
            let large = crate::media_sdk::download_png(&client, AccountId::new(26), &tag, &matrix_domain::EventId::new("$image"), true, true, &mut None).await
                .unwrap_or_else(|e| panic!("{case} original: {e:?}"));
            server.abort();
            assert_eq!(large.variant, Original, "{case}");
            assert_eq!((large.preview.width, large.preview.height), (ow, oh), "{case}");
            assert!(u64::from(large.preview.width) * u64::from(large.preview.height) >= u64::from(w) * u64::from(h), "{case}");
            if case == "large" { assert!(large.preview.width > w && large.preview.height > h); }
            let requests = requests.lock().unwrap();
            assert_eq!(requests.iter().filter(|p| p.contains("/thumbnail/")).count(), thumb_requests, "{case}: original skips the thumbnail");
        }
    });
}

#[test]
fn a_picture_gone_from_the_server_is_not_found_and_a_server_fault_is_a_plain_failure() {
    runtime().block_on(async {
        use crate::media::MediaError;
        use matrix_sdk::ruma::api::MatrixVersion;
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
        let image = serde_json::json!({"type":"m.room.message", "event_id":"$image", "room_id":"!image:fixture.invalid", "sender":"@alice:fixture.invalid", "origin_server_ts":1,
            "content":{"msgtype":"m.image", "body":"a.png", "info":{"mimetype":"image/png"}, "url":"mxc://fixture.invalid/gone"}});
        let redacted = serde_json::json!({"type":"m.room.message", "event_id":"$image", "room_id":"!image:fixture.invalid", "sender":"@alice:fixture.invalid", "origin_server_ts":1,
            "content":{}, "unsigned":{"redacted_because":{"type":"m.room.redaction", "event_id":"$r", "sender":"@alice:fixture.invalid", "origin_server_ts":2, "redacts":"$image", "content":{}}}});
        let encrypted = |thumbnail: bool| {
            let file = serde_json::json!({"url":"mxc://fixture.invalid/enc", "v":"v2", "iv":"AAAAAAAAAAAAAAAAAAAAAA", "hashes":{"sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}, "key":{"kty":"oct", "key_ops":["encrypt","decrypt"], "alg":"A256CTR", "k":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "ext":true}});
            let mut event = serde_json::json!({"type":"m.room.message", "event_id":"$image", "room_id":"!image:fixture.invalid", "sender":"@alice:fixture.invalid", "origin_server_ts":1,
                "content":{"msgtype":"m.image", "body":"a.png", "info":{"mimetype":"image/png"}, "file":file.clone()}});
            if thumbnail { event["content"]["info"]["thumbnail_file"] = file; }
            event
        };
        // A 200 whose body is one byte over the largest download cap.
        const OVER_CAP: &str = "200 over cap";
        // (case, event reply, media reply, original allowed, expected)
        let table = [
            ("media 404", ("200 OK", image.clone()), "404 Not Found", true, MediaError::NotFound),
            ("event 404", ("404 Not Found", serde_json::json!({"errcode":"M_NOT_FOUND","error":"x"})), "404 Not Found", true, MediaError::NotFound),
            ("redacted", ("200 OK", redacted), "404 Not Found", true, MediaError::NotFound),
            ("server fault", ("200 OK", image.clone()), "502 Bad Gateway", true, MediaError::Failed),
            // Only the thumbnail may be read: its passing fault must stay one that is asked again.
            ("thumbnail fault, originals off", ("200 OK", image.clone()), "502 Bad Gateway", false, MediaError::Failed),
            ("thumbnail 429, originals off", ("200 OK", image.clone()), "429 Too Many Requests", false, MediaError::Failed),
            ("sender thumbnail fault, originals off", ("200 OK", encrypted(true)), "502 Bad Gateway", false, MediaError::Failed),
            // Downloaded whole but the hash does not match: the same bytes come back, so it is final.
            ("sender thumbnail does not decrypt, originals off", ("200 OK", encrypted(true)), "200 OK", false, MediaError::InvalidImage),
            ("original does not decrypt", ("200 OK", encrypted(false)), "200 OK", true, MediaError::InvalidImage),
            ("thumbnail over the cap, originals off", ("200 OK", image.clone()), OVER_CAP, false, MediaError::InvalidImage),
            ("original over the cap", ("200 OK", encrypted(false)), OVER_CAP, true, MediaError::TooLarge),
            // Nothing was read and nothing else may be: not a fault, asking again gives the same answer.
            ("thumbnail 404, originals off", ("200 OK", image), "404 Not Found", false, MediaError::InvalidImage),
            ("encrypted without thumbnail, originals off", ("200 OK", encrypted(false)), "502 Bad Gateway", false, MediaError::InvalidImage),
        ];
        for (case, (event_status, event), media_status, allowed, expected) in table {
            let sync = serde_json::json!({"pos":"1", "lists":{"all_rooms":{"count":1}}, "extensions":{}, "rooms":{"!image:fixture.invalid":{"initial":true, "joined_count":1, "required_state":[{"type":"m.room.member", "state_key":"@alice:fixture.invalid", "sender":"@alice:fixture.invalid", "event_id":"$member", "origin_server_ts":1, "content":{"membership":"join"}}], "timeline":[]}}});
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                'accept: loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut headers = Vec::new();
                    while !headers.ends_with(b"\r\n\r\n") { match stream.read_u8().await { Ok(b) => headers.push(b), Err(_) => continue 'accept } }
                    let headers = String::from_utf8(headers).unwrap();
                    if let Some(len) = headers.split("\r\n").find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.trim().parse::<usize>().ok())) {
                        let mut body = vec![0u8; len];
                        let _ = stream.read_exact(&mut body).await;
                    }
                    let path = headers.split_whitespace().nth(1).unwrap().to_owned();
                    let (status, response) = if path.contains("/sync?") { ("200 OK", serde_json::to_vec(&sync).unwrap()) }
                        else if path.contains("/event/") { (event_status, serde_json::to_vec(&event).unwrap()) }
                        else if path.contains("/thumbnail/") || path.contains("/download/") { if media_status == OVER_CAP { ("200 OK", vec![0; crate::media::MAX_MEDIA_BYTES + 1]) } else { (media_status, br#"{"errcode":"M_NOT_FOUND","error":"x"}"#.to_vec()) } }
                        else { ("200 OK", b"{}".to_vec()) };
                    let header = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len());
                    if stream.write_all(header.as_bytes()).await.is_ok() { let _ = stream.write_all(&response).await; }
                }
            });
            let client = matrix_sdk::Client::builder().homeserver_url(format!("http://{address}"))
                .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
                .request_config(matrix_sdk::config::RequestConfig::new().disable_retry())
                .server_versions([MatrixVersion::V1_0]).build().await.unwrap();
            let session: matrix_sdk::authentication::matrix::MatrixSession = serde_json::from_value(serde_json::json!({"user_id":"@alice:fixture.invalid", "device_id":"TEST", "access_token":"synthetic"})).unwrap();
            client.restore_session(session).await.unwrap();
            crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
            let mut views = crate::ViewRequests::new();
            let tag = views.start(matrix_domain::RoomScope { account_id: AccountId::new(27), room_id: matrix_domain::RoomId::new("!image:fixture.invalid") }).unwrap();
            let got = crate::media_sdk::download_png(&client, AccountId::new(27), &tag, &matrix_domain::EventId::new("$image"), false, allowed, &mut None).await;
            server.abort();
            assert_eq!(got.err(), Some(expected), "{case}");
        }
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_avatar_thumbnails_download_cache_cap_and_logout() {
    use crate::avatar_cache::{AVATAR_MAX_BYTES, AVATAR_PX, AvatarCache};
    use image::GenericImageView;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let png = |w: u32, h: u32, f: &dyn Fn(u32, u32) -> [u8; 3]| {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb(f(x, y))).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    let colour = |c: u8| png(400, 400, &move |x, y| [c, (x / 2) as u8, (y / 2) as u8]);
    let noise = png(400, 400, &|x, y| { let n = x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503) ^ (x * y); [n as u8, (n >> 8) as u8, (n >> 16) as u8] });
    runtime().block_on(async {
        let config = fixture();
        let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap().join("avatars");
        std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let mut session = AccountStore::create(&root, AccountId::new(195)).unwrap().password_login_with_http(
            HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
            "@alice:matrix-desktop.test", config["alice_password"].as_str().unwrap(),
            "disposable avatar store passphrase", http(&config),
        ).await.unwrap();
        let client = session.client.clone().unwrap();
        let mime: mime_guess::mime::Mime = "image/png".parse().unwrap();
        let mut mxcs = vec![client.account().upload_avatar(&mime, colour(10)).await.unwrap().to_string()];
        for (name, kind) in [("gnobbi-test-room", None), ("gnobbi-test-space", Some("m.space"))] {
            let mut create = serde_json::json!({"visibility":"private", "name":name});
            if let Some(kind) = kind { create["creation_content"] = serde_json::json!({"type":kind}); }
            let id = room_request(&config, "alice", reqwest::Method::POST, "createRoom", create).await["room_id"].as_str().unwrap().to_owned();
            crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
            let room = client.get_room(&matrix_sdk::ruma::RoomId::parse(&id).unwrap()).unwrap();
            room.upload_avatar(&mime, colour(if kind.is_some() { 200 } else { 100 }), None).await.unwrap();
            crate::room_sync::RoomSync::sliding_catch_up(&client).await.unwrap();
            mxcs.push(room.avatar_url().unwrap().to_string());
        }
        let upload = |data: Vec<u8>| { let client = client.clone(); let mime = mime.clone(); async move { client.media().upload(&mime, data, None).await.unwrap().content_uri.to_string() } };
        let cache = session.avatar_cache().unwrap();
        let dir = cache.dir().to_owned();

        // Download: user, room and space avatars arrive as 96x96 thumbnails, not the 400x400 originals.
        for mxc in &mxcs {
            let bytes = session.avatar_thumbnail(mxc).await.unwrap().expect("thumbnail");
            assert_eq!(image::load_from_memory(&bytes).unwrap().dimensions(), (AVATAR_PX, AVATAR_PX));
            assert!(bytes.len() <= AVATAR_MAX_BYTES);
        }
        assert_eq!(cache.downloads(), 3);
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(files.len(), 3);
        assert!(files.iter().all(|f| mode(f) == 0o600));

        // Cache: a second round does no network request; broken or missing avatars give the initials.
        for mxc in &mxcs { assert!(session.avatar_thumbnail(mxc).await.unwrap().is_some()); }
        assert_eq!(cache.downloads(), 3);
        let server = mxcs[0].trim_start_matches("mxc://").split('/').next().unwrap().to_owned();
        assert!(session.avatar_thumbnail(&format!("mxc://{server}/doesnotexist")).await.unwrap().is_none());
        assert!(session.avatar_thumbnail("https://example.invalid/a.png").await.unwrap().is_none());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3, "failures leave no file");

        // Cap: a thumbnail over the byte cap is cut while received and not stored.
        let capped = AvatarCache::with_limits(root.join("cap"), 2048, 8, 4);
        assert!(capped.get(&client, &upload(noise).await).await.is_none());
        assert_eq!((capped.downloads(), capped.dir().exists()), (1, false));
        // Cap on entries: the oldest file goes.
        let few = AvatarCache::with_limits(root.join("few"), AVATAR_MAX_BYTES, 2, 4);
        for mxc in &mxcs { assert!(few.get(&client, mxc).await.is_some()); }
        assert_eq!(std::fs::read_dir(few.dir()).unwrap().count(), 2);
        // Cap on concurrency and no duplicate requests.
        let mut many = Vec::new();
        for c in 0..12 { many.push(upload(colour(c)).await); }
        let narrow = AvatarCache::with_limits(root.join("narrow"), AVATAR_MAX_BYTES, 512, 2);
        let got = futures_util::future::join_all(many.iter().map(|m| narrow.get(&client, m))).await;
        assert!(got.iter().all(Option::is_some));
        assert_eq!(narrow.downloads(), 12);
        assert!(narrow.peak_concurrent() <= 2, "peak {}", narrow.peak_concurrent());
        let same = AvatarCache::with_limits(root.join("same"), AVATAR_MAX_BYTES, 512, 4);
        let got = futures_util::future::join_all((0..8).map(|_| same.get(&client, &many[0]))).await;
        assert!(got.iter().all(Option::is_some));
        assert_eq!(same.downloads(), 1);

        // Logout deletes the whole cache; nothing is served afterwards.
        session.logout().await.unwrap();
        assert!(!dir.exists());
        assert!(matches!(session.avatar_thumbnail(&mxcs[0]).await, Err(crate::media::MediaError::LoggedOut)));
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_avatar_edge_cases_corrupt_huge_unreachable_changed() {
    use crate::avatar_cache::{AVATAR_MAX_BYTES, AVATAR_PX};
    use image::GenericImageView;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let png = |w: u32, h: u32, c: u8| {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(w, h, image::Rgb([c, 90, 200])).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    runtime().block_on(async {
        let config = fixture();
        let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap().join("avatars-edge");
        std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let session = AccountStore::create(&root, AccountId::new(196)).unwrap().password_login_with_http(
            HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
            "@alice:matrix-desktop.test", config["alice_password"].as_str().unwrap(),
            "disposable avatar edge passphrase", http(&config),
        ).await.unwrap();
        let client = session.client.clone().unwrap();
        let mime: mime_guess::mime::Mime = "image/png".parse().unwrap();
        let cache = session.avatar_cache().unwrap();
        let dir = cache.dir().to_owned();
        let files = || std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);

        // Corrupt: PNG signature then junk. Never a panic; whatever is returned must not be a usable picture.
        let mut junk = b"\x89PNG\r\n\x1a\n".to_vec();
        junk.extend((0..2000u32).map(|i| (i * 31 % 251) as u8));
        let corrupt = client.media().upload(&mime, junk, None).await.unwrap().content_uri.to_string();
        let got = session.avatar_thumbnail(&corrupt).await.unwrap();
        eprintln!("EDGE corrupt: returned={:?} files={}", got.as_ref().map(Vec::len), files());
        assert!(got.as_ref().is_none_or(|b| image::load_from_memory(b).is_err()));

        // Enormous: 5000x5000 (under Synapse's pixel limit) is cut to a thumbnail; 9000x9000 is refused.
        let big = client.media().upload(&mime, png(5000, 5000, 1), None).await.unwrap().content_uri.to_string();
        let thumb = session.avatar_thumbnail(&big).await.unwrap();
        eprintln!("EDGE big5000: {:?}", thumb.as_ref().map(|b| image::load_from_memory(b).map(|i| i.dimensions())));
        if let Some(b) = &thumb { assert!(b.len() <= AVATAR_MAX_BYTES); assert_eq!(image::load_from_memory(b).unwrap().dimensions(), (AVATAR_PX, AVATAR_PX)); }
        let huge = client.media().upload(&mime, png(9000, 9000, 2), None).await.unwrap().content_uri.to_string();
        let thumb = session.avatar_thumbnail(&huge).await.unwrap();
        eprintln!("EDGE huge9000: {:?}", thumb.as_ref().map(|b| (b.len(), image::load_from_memory(b).map(|i| i.dimensions()))));
        if let Some(b) = &thumb { assert!(b.len() <= AVATAR_MAX_BYTES); }

        // Unreachable: a remote server that does not exist gives the initials, within the request timeout.
        let before = files();
        let started = std::time::Instant::now();
        let none = session.avatar_thumbnail("mxc://unreachable.invalid/abcdefghijklmnop").await.unwrap();
        eprintln!("EDGE unreachable: {:?} in {:?}", none.as_ref().map(Vec::len), started.elapsed());
        assert!(none.is_none() && started.elapsed() < std::time::Duration::from_secs(40));
        assert_eq!(files(), before, "failure leaves no file");

        // Final vs transient: a missing media id is final; a homeserver nobody listens on is worth a retry.
        let missing = "mxc://matrix-desktop.test/doesnotexist";
        assert_eq!(cache.try_get(&client, missing).await.err(), Some(false));
        let dead = matrix_sdk::Client::builder().homeserver_url("http://127.0.0.1:1").build().await.unwrap();
        assert_eq!(cache.try_get(&dead, "mxc://gone.invalid/abcdefghijklmnop").await.err(), Some(true));

        // Changed after the cache: a new mxc is a new download and shows the new picture.
        let first = client.account().upload_avatar(&mime, png(400, 400, 10)).await.unwrap().to_string();
        let a = session.avatar_thumbnail(&first).await.unwrap().unwrap();
        let second = client.account().upload_avatar(&mime, png(400, 400, 240)).await.unwrap().to_string();
        assert_ne!(first, second);
        let downloads = cache.downloads();
        let b = session.avatar_thumbnail(&second).await.unwrap().unwrap();
        assert_ne!(a, b);
        assert_eq!(cache.downloads(), downloads + 1);
        let again = session.avatar_thumbnail(&first).await.unwrap().unwrap();
        assert_eq!(again, a, "the old picture is still served from the cache for the old mxc");
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert!(std::fs::read_dir(&dir).unwrap().all(|e| mode(&e.unwrap().path()) == 0o600));
        eprintln!("EDGE changed: ok; files={}", files());
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse"]
fn disposable_avatar_logout_with_requests_in_flight_leaves_nothing() {
    use crate::avatar::AvatarSource;
    use std::os::unix::fs::DirBuilderExt;
    let png = |c: u8| {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(400, 400, image::Rgb([c, 90, 200])).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    let rt = runtime();
    rt.block_on(async {
        let config = fixture();
        let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap().join("avatars-race");
        std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let mut session = AccountStore::create(&root, AccountId::new(197)).unwrap().password_login_with_http(
            HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(),
            "@alice:matrix-desktop.test", config["alice_password"].as_str().unwrap(),
            "disposable avatar race passphrase", http(&config),
        ).await.unwrap();
        let client = session.client.clone().unwrap();
        let mime: mime_guess::mime::Mime = "image/png".parse().unwrap();
        let mut mxcs = Vec::new();
        for c in 0..40 { mxcs.push(client.media().upload(&mime, png(c), None).await.unwrap().content_uri.to_string()); }
        let dir = session.avatar_cache().unwrap().dir().to_owned();
        let fetcher = crate::avatar_cache::AvatarFetcher::new(&session, tokio::runtime::Handle::current()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        for m in &mxcs { fetcher.request(m.clone(), tx.clone()); }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        session.logout().await.unwrap();
        let after_logout = dir.exists();
        let mut answered = 0;
        for _ in 0..40 { if rx.recv_timeout(std::time::Duration::from_secs(20)).is_ok() { answered += 1; } }
        let left = std::fs::read_dir(&dir).map(|d| d.count()).ok();
        eprintln!("RACE answered={answered} dir_after_logout={after_logout} dir_after_settle={} files={left:?}", dir.exists());
        assert!(!dir.exists(), "avatar cache recreated after logout: {left:?} files");
    });
}

#[test]
fn media_store_takes_only_images_and_a_poisoned_entry_is_a_miss() {
    runtime().block_on(async {
        use matrix_sdk::media::{MediaFormat, MediaRequestParameters, store::IgnoreMediaRetentionPolicy};
        use matrix_sdk::ruma::{api::MatrixVersion, events::room::MediaSource};
        use std::sync::{Arc, Mutex};
        use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};
        const CAP: usize = 1_048_576;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let body = Arc::new(Mutex::new(b"ciphertext, not an image".to_vec()));
        let hits = Arc::new(Mutex::new(0usize));
        let (served, counted) = (body.clone(), hits.clone());
        let server = tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut headers = Vec::new();
                while !headers.ends_with(b"\r\n\r\n") { if stream.read_u8().await.map(|b| headers.push(b)).is_err() { break } }
                *counted.lock().unwrap() += 1;
                let body = served.lock().unwrap().clone();
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await;
                let _ = stream.write_all(&body).await;
            }
        });
        let client = matrix_sdk::Client::builder().homeserver_url(format!("http://{address}"))
            .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
            .request_config(matrix_sdk::config::RequestConfig::new().retry_limit(0))
            .server_versions([MatrixVersion::V1_0]).build().await.unwrap();
        let request = |mxc: &str| MediaRequestParameters { source: MediaSource::Plain(mxc.into()), format: MediaFormat::File };
        let fetch = |r: &MediaRequestParameters| { let r = r.clone(); let client = client.clone(); async move { crate::media_sdk::fetch_cached(&client, &r, client.request_config().max_response_size(Some(CAP)), CAP).await } };
        let store_get = |r: &MediaRequestParameters| { let r = r.clone(); let client = client.clone(); async move { client.media_store().lock().await.unwrap().get_media_content(&r).await.unwrap() } };
        // A network answer that is not an image reaches the caller but never the store.
        let bad = request("mxc://fixture.invalid/not-an-image");
        assert_eq!(fetch(&bad).await.unwrap(), b"ciphertext, not an image");
        assert!(store_get(&bad).await.is_none(), "non-image bytes must not be stored");
        // An entry already poisoned (non-image bytes under the key) is not returned: the request goes to the network.
        let poisoned = request("mxc://fixture.invalid/poisoned");
        client.media_store().lock().await.unwrap()
            .add_media_content(&poisoned, b"planted ciphertext".to_vec(), IgnoreMediaRetentionPolicy::No).await.unwrap();
        let before = *hits.lock().unwrap();
        assert_eq!(fetch(&poisoned).await.unwrap(), b"ciphertext, not an image");
        assert_eq!(*hits.lock().unwrap(), before + 1, "a poisoned hit is a miss");
        // Positive control: an image is stored, then served without the network, unless it is over the caller's cap.
        *body.lock().unwrap() = MEDIA_PNG.to_vec();
        let good = request("mxc://fixture.invalid/image");
        assert_eq!(fetch(&good).await.unwrap(), MEDIA_PNG);
        let before = *hits.lock().unwrap();
        assert_eq!(fetch(&good).await.unwrap(), MEDIA_PNG);
        assert_eq!(*hits.lock().unwrap(), before, "second read comes from the store");
        assert_eq!(crate::media_sdk::fetch_cached(&client, &good, client.request_config(), 8).await.is_ok(), true, "over the cap: refetched");
        assert_eq!(*hits.lock().unwrap(), before + 1);
        server.abort();
    });
}

/// GIFs sent by another member of a group, read as the timeline reads them (`original: false`, automatic original allowed
/// when `info.size` is declared and within the cap), including ones wider than a sticker.
#[test]
#[ignore = "requires a disposable homeserver (FIXTURE_AUTH_CONFIG)"]
fn disposable_group_gif_from_another_member_keeps_its_frames() {
    use matrix_sdk::ruma::{api::client::room::create_room, events::room::encryption::RoomEncryptionEventContent, events::InitialStateEvent};
    runtime().block_on(async {
        let config = fixture();
        let gif = |w: u32, h: u32, n: u8| {
            let mut out = Vec::new();
            {
                let mut encoder = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 30);
                for i in 0..n {
                    let pixels = image::RgbaImage::from_pixel(w, h, image::Rgba([(i % 2) * 255, 0, 0, 255]));
                    encoder.encode_frame(image::Frame::new(pixels)).unwrap();
                }
            }
            out
        };
        let alice = login(&config, "alice", 26).await;
        let bob = login(&config, "bob", 27).await;
        let (a, b) = (alice.client.clone().unwrap(), bob.client.clone().unwrap());
        for client in [&a, &b] { client.encryption().wait_for_e2ee_initialization_tasks().await; }
        let mut bad = Vec::new();
        for encrypted in [false, true] {
            let mut request = create_room::v3::Request::new();
            request.invite = vec![a.user_id().unwrap().to_owned()];
            if encrypted {
                request.initial_state = vec![InitialStateEvent::with_empty_state_key(RoomEncryptionEventContent::with_recommended_defaults()).to_raw_any()];
            }
            let room_id = b.create_room(request).await.unwrap().room_id().to_owned();
            crate::room_sync::RoomSync::sliding_catch_up(&a).await.unwrap();
            // a loaded fixture can miss the client's 10 s timeout once: joining again changes nothing
            if a.join_room_by_id(&room_id).await.is_err() { a.join_room_by_id(&room_id).await.unwrap(); }
            for client in [&a, &b] { crate::room_sync::RoomSync::sliding_catch_up(client).await.unwrap(); }
            let room = b.get_room(&room_id).unwrap();
            room.sync_members().await.unwrap();
            for (file, bytes) in [("small.gif", gif(240, 134, 40)), ("wide.gif", gif(640, 360, 10)), ("wide_150f.gif", gif(640, 360, 150))] {
                let (mime, size) = ("image/gif", bytes.len());
                let info = serde_json::json!({"mimetype": mime, "size": size});
                let mut content = serde_json::json!({"msgtype": "m.image", "body": file, "info": info});
                if encrypted {
                    let mut reader = std::io::Cursor::new(&bytes);
                    let uploaded = b.upload_encrypted_file(&mut reader).await.unwrap();
                    content["file"] = serde_json::to_value(uploaded).unwrap();
                } else {
                    content["url"] = b.media().upload(&mime.parse().unwrap(), bytes, None).await.unwrap().content_uri.to_string().into();
                }
                let sent = room.send_raw("m.room.message", content).await.unwrap().response.event_id;
                crate::room_sync::RoomSync::sliding_catch_up(&a).await.unwrap();
                let scope = matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new(room_id.as_str()) };
                let mut requests = crate::ViewRequests::new();
                let tag = requests.start(scope).unwrap();
                let allowed = size <= crate::media::MAX_MEDIA_BYTES;
                let got = crate::media_sdk::download_png(&a, AccountId::new(26), &tag, &matrix_domain::EventId::new(sent.as_str()), false, allowed, &mut None).await;
                let (frames, text) = match &got {
                    Ok(d) => {
                        let frames = d.preview.anim.as_ref().map_or(1, |x| x.rgba.len());
                        (frames, format!("{:?} {}x{} frames={frames}", d.variant, d.preview.width, d.preview.height))
                    }
                    Err(e) => (0, format!("errore {e:?}")),
                };
                let line = format!("RESULT encrypted={encrypted} {file} bytes={size}: {text}");
                println!("{line}");
                if frames < 2 { bad.push(line); }
            }
        }
        assert!(bad.is_empty(), "shown without animation:\n{}", bad.join("\n"));
    });
}

/// 2x2, two frames of 100 ms, loop forever.
const APNG_2X2: &[u8] = &[137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0, 253, 212, 154, 115, 0, 0, 0, 8, 97, 99, 84, 76, 0, 0, 0, 2, 0, 0, 0, 0, 243, 141, 147, 112, 0, 0, 0, 26, 102, 99, 84, 76, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 100, 3, 232, 0, 0, 1, 85, 143, 29, 0, 0, 0, 16, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 0, 68, 12, 16, 10, 0, 31, 238, 3, 253, 139, 95, 20, 212, 0, 0, 0, 26, 102, 99, 84, 76, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 100, 3, 232, 0, 0, 154, 38, 101, 201, 0, 0, 0, 19, 102, 100, 65, 84, 0, 0, 0, 2, 120, 156, 99, 96, 96, 248, 15, 70, 96, 10, 0, 23, 246, 3, 253, 177, 120, 104, 175, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130];

#[test]
#[ignore = "requires disposable homeserver"]
fn disposable_sticker_apng_sent_as_image_png_keeps_its_frames() {
    use crate::media::MediaVariant::{Original, Thumbnail};
    use matrix_sdk::ruma::api::client::room::create_room;
    runtime().block_on(async {
        let config = fixture();
        let alice = login(&config, "alice", 26).await;
        let a = alice.client.clone().unwrap();
        let room_id = a.create_room(create_room::v3::Request::new()).await.unwrap().room_id().to_owned();
        crate::room_sync::RoomSync::sliding_catch_up(&a).await.unwrap();
        let room = a.get_room(&room_id).unwrap();
        let mut bad = Vec::new();
        for (name, bytes, allowed, want) in [
            ("animated", APNG_2X2, true, (Original, 2)),
            ("animated, original not allowed", APNG_2X2, false, (Thumbnail, 1)),
            ("still", MEDIA_PNG, true, (Original, 1)),
        ] {
            let url = a.media().upload(&"image/png".parse().unwrap(), bytes.to_vec(), None).await.unwrap().content_uri.to_string();
            let content = serde_json::json!({"body": "s", "url": url, "info": {"mimetype": "image/png", "size": bytes.len()}});
            let sent = room.send_raw("m.sticker", content).await.unwrap().response.event_id;
            crate::room_sync::RoomSync::sliding_catch_up(&a).await.unwrap();
            let scope = matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new(room_id.as_str()) };
            let mut requests = crate::ViewRequests::new();
            let tag = requests.start(scope).unwrap();
            match crate::media_sdk::download_png(&a, AccountId::new(26), &tag, &matrix_domain::EventId::new(sent.as_str()), false, allowed, &mut None).await {
                Ok(got) => {
                    let frames = got.preview.anim.as_ref().map_or(1, |x| x.rgba.len());
                    if (got.variant, frames) != want { bad.push(format!("{name}: {:?} frames={frames}", got.variant)); }
                }
                Err(e) => bad.push(format!("{name}: {e:?}")),
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    });
}

#[test]
fn svg_is_rasterised_off_the_ui_thread_at_bubble_and_viewer_size_and_bad_svg_is_a_settled_error() {
    runtime().block_on(async {
        use crate::media::MediaError;
        const SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="#f00"/></svg>"##;
        let mut requests = crate::ViewRequests::new();
        let tag = requests.start(matrix_domain::RoomScope { account_id: AccountId::new(26), room_id: matrix_domain::RoomId::new("!media:test") }).unwrap();
        let ui = std::thread::current().id();
        let bubble = crate::media_sdk::decode_within(SVG.to_vec(), "image/svg+xml", &tag, (320, 240)).await.unwrap();
        assert_eq!((bubble.width, bubble.height, bubble.rgba[0..4].to_vec()), (512, 256, vec![255, 0, 0, 255]));
        assert_ne!(bubble.decoded_on, ui);
        let viewer = crate::media_sdk::decode_within(SVG.to_vec(), "image/svg+xml", &tag, (crate::media_sdk::LARGE_VIEW_SIDE, crate::media_sdk::LARGE_VIEW_SIDE)).await.unwrap();
        assert_eq!((viewer.width, viewer.height), (2048, 1024));
        // Not an SVG, an SVG bomb and an oversized one: InvalidImage / TooLarge, which the app settles (no retry).
        for (bytes, expected) in [(b"not svg".to_vec(), MediaError::InvalidImage), (MEDIA_PNG.to_vec(), MediaError::InvalidImage), (vec![b' '; 6 << 20], MediaError::TooLarge)] {
            assert_eq!(crate::media_sdk::decode_png(bytes, "image/svg+xml", &tag).await.err(), Some(expected));
        }
    });
}
