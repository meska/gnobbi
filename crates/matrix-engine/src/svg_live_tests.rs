// SVG pictures end to end on a disposable homeserver: bob sends, alice (the app's session) receives, rasterises in memory.
// Run: `python3 tools/auth_smoke.py --filter disposable_svg [--server tuwunel]`
const SVG_RED: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="#f00"/></svg>"##;

/// One attachment from bob through the SDK (encrypts in an encrypted room); the event ID the server gave.
async fn svg_send(bob: &matrix_sdk::Client, room: &str, name: &str, mime: &str, data: &[u8]) -> String {
    let room = bob.get_room(&matrix_sdk::ruma::RoomId::parse(room).unwrap()).expect("bob knows the room");
    let sent = room.send_attachment(name, &mime.parse().unwrap(), data.to_vec(), matrix_sdk::attachment::AttachmentConfig::new()).await.expect("bob sends");
    sent.event_id.to_string()
}

/// Alice's side: wait until the row of `event` is in her history, then ask for its picture like the bubble does.
async fn svg_receive(
    sync: &mut crate::room_sync::RoomSync, client: &matrix_sdk::Client, scope: &matrix_domain::RoomScope, event: &str, original: bool,
) -> (crate::history::Media, Result<crate::media::DownloadedPng, crate::media::MediaError>) {
    let mut views = crate::ViewRequests::new(); // dropping it cancels its tags
    let (mut media, mut last) = (None, String::new());
    for _ in 0..12 {
        let round = sync.sliding_round().await.map(|_| ());
        last = format!("round={round:?}");
        let tag = views.start(scope.clone()).unwrap();
        let page = sync.history_page(tag, None).await;
        if let Err(e) = &page { last.push_str(&format!(" history={e:?}")); }
        if let Ok(page) = page {
            let row = page.events.iter().find(|e| e.event_id.as_str() == event);
            last.push_str(&format!(" row={:?} rows={}", row.map(|e| (&e.body, e.media.is_some())), page.events.len()));
            media = row.and_then(|e| e.media.clone());
            if media.is_some() { break; }
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    let media = media.unwrap_or_else(|| panic!("{event} never became a media row: {last}"));
    let tag = views.start(scope.clone()).unwrap();
    let got = crate::media_sdk::download_png(client, scope.account_id, &tag, &matrix_domain::EventId::new(event), original, true, &mut None).await;
    (media, got)
}

/// Everything the bubble needs, in one room: m.image and m.file(.svg) rasterised, the large view, bad input settles as an error,
/// hrefs touch no network and show nothing, PNG and JPEG still decode, and no SVG or PNG reaches the media store.
async fn svg_scenarios(config: &serde_json::Value, room: &str, bob: &matrix_sdk::Client, sync: &mut crate::room_sync::RoomSync, account: u64, encrypted: bool) {
    use crate::{history::MediaKind, media::MediaError, media_sdk::MediaVariant};
    let (alice, _) = sync.live_handles_for_test();
    let scope = matrix_domain::RoomScope { account_id: AccountId::new(account), room_id: matrix_domain::RoomId::new(room) };
    // Anything on this port is a request to a URL the SVG named: nothing may come.
    let trap = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let href = format!("http://{}/leak.png", trap.local_addr().unwrap());
    let with_href = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="40" height="40"><image xlink:href="{href}" width="40" height="40"/><image href="file:///etc/passwd" width="40" height="40"/></svg>"#);

    let by_image = svg_send(bob, room, "red.svg", "image/svg+xml", SVG_RED).await;
    let by_file = svg_send(bob, room, "Logo vespa.svg", "application/octet-stream", SVG_RED).await;
    let ok = [("m.image image/svg+xml", &by_image, "m.image"), ("m.file named .svg", &by_file, "m.file")];
    for (label, id, msgtype) in ok {
        let wire = room_request(config, "bob", reqwest::Method::GET, &format!("rooms/{room}/event/{id}"), serde_json::json!({})).await;
        if encrypted {
            assert_eq!(wire["type"], "m.room.encrypted", "{label}: ciphertext on the server");
            assert!(!wire.to_string().contains("svg"), "{label}: nothing readable on the wire: {wire}");
        } else {
            assert_eq!(wire["content"]["msgtype"], msgtype, "{label}: wire msgtype");
        }
        let (media, got) = svg_receive(sync, &alice, &scope, id, false).await;
        let got = got.unwrap_or_else(|e| panic!("{label}: {e:?}"));
        println!("SVG {label} encrypted={encrypted} kind={:?} thumb={:?} preview={}x{} variant={:?}", media.kind, media.thumb.is_some(), got.preview.width, got.preview.height, got.variant);
        assert_eq!((media.kind, media.thumb.is_some(), media.encrypted), (MediaKind::Image, true, encrypted), "{label}: a picture row, not a file card");
        assert_eq!(got.variant, MediaVariant::Original, "an SVG is never a server thumbnail");
        assert_eq!((got.preview.width, got.preview.height), (512, 256), "{label}: bubble size");
        assert_eq!(got.preview.rgba[0..4], [255, 0, 0, 255], "{label}: really painted, not an empty frame");
        assert_eq!(got.bytes, SVG_RED, "{label}: the exact bytes (decrypted by the SDK when encrypted)");
        let (_, big) = svg_receive(sync, &alice, &scope, id, true).await;
        let big = big.unwrap();
        assert_eq!((big.preview.width, big.preview.height), (2048, 1024), "{label}: viewer size");
        // Neither the SVG nor a PNG of it is kept in the media store (only sniffed raster pictures are, and sealed).
        let store = alice.media_store().lock().await.unwrap();
        for format in [matrix_sdk::media::MediaFormat::File, matrix_sdk::media::MediaFormat::Thumbnail(matrix_sdk::media::MediaThumbnailSettings::new(400u32.into(), 400u32.into()))] {
            let source = alice.get_room(&matrix_sdk::ruma::RoomId::parse(room).unwrap()).unwrap().event(&matrix_sdk::ruma::EventId::parse(id).unwrap(), None).await.unwrap();
            let content = source.raw().get_field::<serde_json::Value>("content").unwrap().unwrap();
            let source = if encrypted { matrix_sdk::ruma::events::room::MediaSource::Encrypted(Box::new(serde_json::from_value(content["file"].clone()).unwrap())) }
                else { matrix_sdk::ruma::events::room::MediaSource::Plain(content["url"].as_str().unwrap().into()) };
            let hit = store.get_media_content(&matrix_sdk::media::MediaRequestParameters { source, format }).await.unwrap();
            assert!(hit.is_none(), "{label}: nothing of the SVG in the media store");
        }
    }

    // Bad input: a settled error (the UI falls back to the file card with its chip), never a panic or a hang.
    for (label, name, mime, data) in [
        ("truncated m.image", "broken.svg", "image/svg+xml", &b"<svg xmlns='http://www.w3.org/2000/svg' width='10'"[..]),
        ("not xml m.file .svg", "notes.svg", "application/octet-stream", &b"definitely not a picture"[..]),
        ("PNG bytes called svg", "fake.svg", "image/svg+xml", MEDIA_PNG),
    ] {
        let id = svg_send(bob, room, name, mime, data).await;
        let (media, got) = svg_receive(sync, &alice, &scope, &id, false).await;
        println!("SVG {label} encrypted={encrypted} kind={:?} -> {:?}", media.kind, got.as_ref().err());
        assert_eq!(got.err(), Some(MediaError::InvalidImage), "{label}: settled error, bubble falls back to the file card");
    }

    // hrefs (http to a local trap, file:) are never loaded: nothing is requested, the result has nothing drawn.
    let id = svg_send(bob, room, "links.svg", "image/svg+xml", with_href.as_bytes()).await;
    let (_, got) = svg_receive(sync, &alice, &scope, &id, false).await;
    match got {
        Ok(p) => assert!(p.preview.rgba.chunks(4).all(|px| px[3] == 0), "an image href draws nothing"),
        Err(e) => assert_eq!(e, MediaError::InvalidImage),
    }
    assert!(tokio::time::timeout(std::time::Duration::from_millis(500), trap.accept()).await.is_err(), "the SVG's href was requested");

    // Control: the other pictures still go the usual way.
    let png = svg_send(bob, room, "p.png", "image/png", MEDIA_PNG).await;
    let (media, got) = svg_receive(sync, &alice, &scope, &png, false).await;
    let got = got.expect("PNG still previews");
    assert_eq!((media.kind, got.preview.width, got.preview.height, got.preview.rgba[0..4].to_vec()), (MediaKind::Image, 2, 2, vec![255, 0, 0, 255]));
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 4, image::Rgb([0, 0, 255]))).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
    let id = svg_send(bob, room, "p.jpg", "image/jpeg", &jpeg).await;
    let (_, got) = svg_receive(sync, &alice, &scope, &id, false).await;
    let got = got.expect("JPEG still previews");
    assert_eq!((got.preview.width, got.preview.height), (8, 4));
    assert!(got.preview.rgba[2] > 200 && got.preview.rgba[0] < 60, "blue JPEG");
}

#[test]
#[ignore = "requires disposable Synapse; run with tools/auth_smoke.py"]
fn disposable_svg_preview_plain_room() {
    runtime().block_on(async {
        let config = fixture();
        let room = fwd_room(&config, "svg-plain", false).await;
        let mut sync = crate::room_sync::RoomSync::new(login(&config, "alice", 81).await);
        let bob = login(&config, "bob", 82).await.client.unwrap();
        bob.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        svg_scenarios(&config, &room, &bob, &mut sync, 81, false).await;
    });
}

#[test]
#[ignore = "requires disposable Synapse; run with tools/auth_smoke.py"]
fn disposable_svg_preview_encrypted_room() {
    runtime().block_on(async {
        let config = fixture();
        let (room, mut sync, bob) = encrypted_pair(&config).await;
        // Alice speaks first, as in the other encrypted tests: bob then knows her device and shares his room key with it.
        let scope = matrix_domain::RoomScope { account_id: AccountId::new(23), room_id: matrix_domain::RoomId::new(&room) };
        let hello = crate::sending::SendRequest { sticker: None, scope, transaction_id: matrix_domain::TransactionId::new("svg-hello"), body: "hello".into(), attachment: None, poll: None, mentions: Vec::new() };
        sync.send_text(&hello).await.unwrap();
        bob.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        svg_scenarios(&config, &room, &bob, &mut sync, 23, true).await;
    });
}
