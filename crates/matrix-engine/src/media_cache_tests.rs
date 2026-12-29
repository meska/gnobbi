// Thumbnail cache (SDK media store) on a disposable Synapse, plain and encrypted room. The client talks to the
// server through a byte-counting TCP relay (TLS passes through untouched), so «no network» is a measured zero.
// Run: python3 tools/auth_smoke.py --filter disposable_media_cache   (on the CT)

/// Loopback relay to the disposable server: counts the bytes that cross it in each direction.
struct CountingRelay {
    port: u16,
    down: std::sync::Arc<std::sync::atomic::AtomicU64>,
    up: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// While set, new connections are dropped: the homeserver is unreachable.
    offline: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl CountingRelay {
    async fn start(server_url: &str) -> Self {
        use std::sync::{Arc, atomic::{AtomicU64, Ordering}};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let upstream = reqwest::Url::parse(server_url).unwrap().port().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (down, up) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let counters = (down.clone(), up.clone());
        let offline = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gate = offline.clone();
        tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else { return };
                if gate.load(Ordering::Relaxed) { continue }
                let Ok(server) = tokio::net::TcpStream::connect(("localhost", upstream)).await else { continue };
                let (cr, cw) = client.into_split();
                let (sr, sw) = server.into_split();
                let (d, u) = counters.clone();
                let pipe = |mut from: tokio::net::tcp::OwnedReadHalf, mut to: tokio::net::tcp::OwnedWriteHalf, n: Arc<AtomicU64>| async move {
                    let mut buf = vec![0u8; 16 * 1024];
                    while let Ok(len) = from.read(&mut buf).await {
                        if len == 0 || to.write_all(&buf[..len]).await.is_err() { break; }
                        n.fetch_add(len as u64, Ordering::Relaxed);
                    }
                    let _ = to.shutdown().await;
                };
                tokio::spawn(pipe(cr, sw, u));
                tokio::spawn(pipe(sr, cw, d));
            }
        });
        Self { port, down, up, offline }
    }

    fn url(&self) -> String {
        format!("https://localhost:{}/", self.port)
    }

    /// Bytes seen in both directions so far.
    fn total(&self) -> u64 {
        use std::sync::atomic::Ordering::Relaxed;
        self.down.load(Relaxed) + self.up.load(Relaxed)
    }
}

/// Pseudo-random picture: it does not compress, so the download weighs about what the pixels weigh.
fn media_cache_png(width: u32, height: u32) -> Vec<u8> {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let image = image::RgbImage::from_fn(width, height, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        image::Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// Media requests the homeserver itself has logged so far (its access log is the harness's request counter).
async fn media_requests(config: &serde_json::Value) -> usize {
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let log = std::fs::read_to_string(config["request_log"].as_str().unwrap()).unwrap_or_default();
    log.lines().filter(|l| l.contains("/media/") && !l.contains("/upload")).count()
}

fn files_under(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() { files_under(&path, out) } else { out.push(path) }
    }
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; run with tools/auth_smoke.py"]
fn disposable_media_cache_second_open_restart_cap_and_logout() {
    use matrix_domain::{RoomId, RoomScope, TransactionId};
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap();
    let phrase = "media cache fixture passphrase";
    runtime().block_on(async {
        let relay = CountingRelay::start(config["url"].as_str().unwrap()).await;
        let url = relay.url();
        let png = media_cache_png(300, 200);
        for (encrypted, id) in [(false, 281u64), (true, 282u64)] {
            let label = if encrypted { "encrypted" } else { "plain" };
            let mut body = serde_json::json!({"visibility":"private", "name": format!("media-cache-{label}")});
            if encrypted {
                body["initial_state"] = serde_json::json!([{"type":"m.room.encryption", "state_key":"", "content":{"algorithm":"m.megolm.v1.aes-sha2"}}]);
            }
            let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", body).await["room_id"].as_str().unwrap().to_owned();
            let scope = RoomScope { account_id: AccountId::new(id), room_id: RoomId::new(&room) };

            // First run of the app: login, send one picture, fetch its thumbnail (control: this one uses the network).
            let session = AccountStore::create(root, AccountId::new(id)).unwrap()
                .password_login_with_http(HomeserverUrl::parse(&url).unwrap(), "@alice:matrix-desktop.test",
                    config["alice_password"].as_str().unwrap(), phrase, http(&config)).await.unwrap();
            let client = session.client.as_ref().unwrap();
            client.encryption().wait_for_e2ee_initialization_tasks().await;
            crate::room_sync::RoomSync::sliding_catch_up(client).await.unwrap();
            let event = session.send_png(&scope, &TransactionId::new(&format!("cache-{label}")), png.clone()).await.unwrap();
            let mut views = crate::ViewRequests::new();
            let tag = views.start(scope.clone()).unwrap();
            // The send queue may keep the bytes it uploaded (encrypted rooms do): empty the store so the first fetch is a real miss.
            let sent = client.get_room(&matrix_sdk::ruma::RoomId::parse(&room).unwrap()).unwrap()
                .event(&matrix_sdk::ruma::EventId::parse(event.as_str()).unwrap(), None).await.unwrap();
            let content = sent.raw().get_field::<serde_json::Value>("content").unwrap().unwrap();
            let mxc = content["url"].as_str().or(content["file"]["url"].as_str()).unwrap().to_owned();
            client.media_store().lock().await.unwrap().remove_media_content_for_uri(<&matrix_sdk::ruma::MxcUri>::from(mxc.as_str())).await.unwrap();
            let before = relay.down.load(std::sync::atomic::Ordering::Relaxed);
            let first = session.download_png(&tag, &event, false).await.unwrap();
            let first_cost = relay.down.load(std::sync::atomic::Ordering::Relaxed) - before;
            assert!(first_cost > 1000, "{label}: the first fetch must use the network ({first_cost} B)");

            // Second opening of the room, same app: the same bytes, no request at all.
            let (mark, media_mark) = (relay.total(), media_requests(&config).await);
            assert!(media_mark >= 1, "{label}: the request log must show the first fetch (log format changed?)");
            let second = session.download_png(&tag, &event, false).await.unwrap();
            println!("CACHE {label} first_fetch_down={first_cost} second_open_traffic={} B (event lookup only)", relay.total() - mark);
            assert_eq!(second.bytes, first.bytes, "{label}");
            assert_eq!(media_requests(&config).await, media_mark, "{label}: second open asked the server for media");

            // The media store is sealed: the picture never sits in a file as plaintext.
            drop(session);
            let mut files = Vec::new();
            files_under(&root.join(format!("account-{id}")), &mut files); // the server's own media dir is also under root
            assert!(!files.is_empty());
            let magic = &first.bytes[..first.bytes.len().min(64)];
            assert!(!files.iter().any(|f| std::fs::read(f).is_ok_and(|b| b.windows(magic.len()).any(|w| w == magic))), "{label}: plaintext picture on disk");

            // App restart: a new client on the same store. The thumbnail comes from the disk, nothing crosses the relay.
            let session = AccountStore::open(root, AccountId::new(id)).unwrap().restore_with_http(phrase, http(&config)).await.unwrap();
            let (mark, media_mark) = (relay.total(), media_requests(&config).await);
            let third = session.download_png(&tag, &event, false).await.unwrap();
            println!("CACHE {label} after_restart_traffic={} B", relay.total() - mark);
            assert_eq!(third.bytes, first.bytes, "{label}");
            assert_eq!(media_requests(&config).await, media_mark, "{label}: restart asked the server for media");

            // Cap on one limited download (25 MB) with the cache on: refused while received, twice, and never stored.
            if !encrypted {
                use matrix_sdk::attachment::{AttachmentConfig, AttachmentInfo, BaseImageInfo};
                let sdk_room = session.client.as_ref().unwrap().get_room(&matrix_sdk::ruma::RoomId::parse(&room).unwrap()).unwrap();
                let big = vec![7u8; crate::media::MAX_MEDIA_BYTES + 1024];
                let sent = sdk_room.send_attachment("big.png", &"image/png".parse().unwrap(), big,
                    AttachmentConfig::new().info(AttachmentInfo::Image(BaseImageInfo::default()))).await.unwrap();
                let big_event = matrix_domain::EventId::new(sent.event_id.as_str());
                let mut views = crate::ViewRequests::new();
                let big_tag = views.start(scope.clone()).unwrap();
                for attempt in 1..=2 {
                    let got = session.download_png(&big_tag, &big_event, true).await;
                    assert!(matches!(got, Err(crate::media::MediaError::TooLarge)), "{label} attempt {attempt}: {:?}", got.map(|d| d.bytes.len()));
                }
                // Limited download that fits: still served from the cache afterwards.
                let media_mark = media_requests(&config).await;
                assert_eq!(session.download_png(&tag, &event, false).await.unwrap().bytes, first.bytes);
                assert_eq!(media_requests(&config).await, media_mark, "{label}: cap path broke the cache hit");
            }

            // LRU: the store keeps to its cap and drops the least recently used first.
            {
                use matrix_sdk::media::{MediaFormat, MediaRequestParameters, MediaRetentionPolicy, store::IgnoreMediaRetentionPolicy};
                let client = session.client.as_ref().unwrap();
                let request = |name: &str| MediaRequestParameters {
                    source: matrix_sdk::ruma::events::room::MediaSource::Plain(format!("mxc://lru.invalid/{label}{name}").as_str().into()),
                    format: MediaFormat::File,
                };
                let stored = |name: &'static str| {
                    let client = client.clone();
                    let request = request(name);
                    async move { client.media_store().lock().await.unwrap().get_media_content(&request).await.unwrap().is_some() }
                };
                let policy = MediaRetentionPolicy::new().with_max_cache_size(Some(250_000)).with_max_file_size(None).with_last_access_expiry(None);
                client.media().set_media_retention_policy(policy).await.unwrap();
                for name in ["a", "b", "c"] {
                    client.media_store().lock().await.unwrap().add_media_content(&request(name), vec![1u8; 100_000], IgnoreMediaRetentionPolicy::No).await.unwrap();
                    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
                }
                assert!(stored("a").await); // `a` is now the most recently used
                tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
                client.media_store().lock().await.unwrap().add_media_content(&request("d"), vec![1u8; 100_000], IgnoreMediaRetentionPolicy::No).await.unwrap();
                client.media().clean().await.unwrap();
                let kept = [stored("a").await, stored("b").await, stored("c").await, stored("d").await];
                println!("CACHE {label} lru_kept(a,b,c,d)={kept:?}");
                assert_eq!(kept, [true, false, false, true], "{label}: 400 kB in a 250 kB store");
            }

            // Logout: the whole account directory (media store included) is gone.
            let mut session = session;
            session.logout().await.unwrap();
            drop(session);
            let mut left = Vec::new();
            files_under(&root.join(format!("account-{id}")), &mut left);
            assert!(left.iter().all(|f| f.file_name().unwrap() == ".lock"), "{label}: left after logout: {left:?}");
        }
    });
}

// After a restart with the homeserver unreachable, a stored thumbnail still shows: the store is read before the network.
#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; run with tools/auth_smoke.py"]
fn disposable_media_cache_restart_offline_shows_the_stored_thumbnail() {
    use matrix_domain::{RoomId, RoomScope, TransactionId};
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap();
    let phrase = "media cache fixture passphrase";
    runtime().block_on(async {
        let relay = CountingRelay::start(config["url"].as_str().unwrap()).await;
        let png = media_cache_png(300, 200);
        for (encrypted, id) in [(false, 291u64), (true, 292u64)] {
            let label = if encrypted { "encrypted" } else { "plain" };
            let mut body = serde_json::json!({"visibility":"private", "name": format!("media-offline-{label}")});
            if encrypted {
                body["initial_state"] = serde_json::json!([{"type":"m.room.encryption", "state_key":"", "content":{"algorithm":"m.megolm.v1.aes-sha2"}}]);
            }
            let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", body).await["room_id"].as_str().unwrap().to_owned();
            let scope = RoomScope { account_id: AccountId::new(id), room_id: RoomId::new(&room) };
            let session = AccountStore::create(root, AccountId::new(id)).unwrap()
                .password_login_with_http(HomeserverUrl::parse(&relay.url()).unwrap(), "@alice:matrix-desktop.test",
                    config["alice_password"].as_str().unwrap(), phrase, http(&config)).await.unwrap();
            let client = session.client.as_ref().unwrap();
            client.encryption().wait_for_e2ee_initialization_tasks().await;
            crate::room_sync::RoomSync::sliding_catch_up(client).await.unwrap();
            let event = session.send_png(&scope, &TransactionId::new(&format!("offline-{label}")), png.clone()).await.unwrap();
            let mut views = crate::ViewRequests::new();
            let tag = views.start(scope.clone()).unwrap();
            let first = session.download_png(&tag, &event, false).await.unwrap();
            drop(session);

            // Restart with no network at all.
            relay.offline.store(true, std::sync::atomic::Ordering::Relaxed);
            let session = AccountStore::open(root, AccountId::new(id)).unwrap().restore_with_http(phrase, http(&config)).await.unwrap();
            let shown = session.download_png(&tag, &event, false).await;
            relay.offline.store(false, std::sync::atomic::Ordering::Relaxed);
            assert!(shown.as_ref().is_ok_and(|d| d.bytes == first.bytes), "{label}: offline restart must show the stored thumbnail, got {:?}", shown.map(|d| d.bytes.len()));
        }
    });
}

#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; run with tools/auth_smoke.py"]
fn disposable_media_cache_plain_event_with_an_encrypted_mxc_does_not_poison_the_real_one() {
    use matrix_domain::{RoomId, RoomScope, TransactionId};
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap();
    let phrase = "media cache fixture passphrase";
    runtime().block_on(async {
        let png = media_cache_png(120, 80);
        let body = serde_json::json!({"visibility":"private", "name":"poison", "initial_state":[{"type":"m.room.encryption", "state_key":"", "content":{"algorithm":"m.megolm.v1.aes-sha2"}}]});
        let room = room_request(&config, "alice", reqwest::Method::POST, "createRoom", body).await["room_id"].as_str().unwrap().to_owned();
        let scope = RoomScope { account_id: AccountId::new(283), room_id: RoomId::new(&room) };
        let session = AccountStore::create(root, AccountId::new(283)).unwrap()
            .password_login_with_http(HomeserverUrl::parse(config["url"].as_str().unwrap()).unwrap(), "@alice:matrix-desktop.test",
                config["alice_password"].as_str().unwrap(), phrase, http(&config)).await.unwrap();
        let client = session.client.as_ref().unwrap();
        client.encryption().wait_for_e2ee_initialization_tasks().await;
        crate::room_sync::RoomSync::sliding_catch_up(client).await.unwrap();
        let real = session.send_png(&scope, &TransactionId::new("poison-real"), png.clone()).await.unwrap();
        let sdk_room = client.get_room(&matrix_sdk::ruma::RoomId::parse(&room).unwrap()).unwrap();
        let sent = sdk_room.event(&matrix_sdk::ruma::EventId::parse(real.as_str()).unwrap(), None).await.unwrap();
        let content = sent.raw().get_field::<serde_json::Value>("content").unwrap().unwrap();
        let mxc = content["file"]["url"].as_str().unwrap().to_owned();
        client.media_store().lock().await.unwrap().remove_media_content_for_uri(<&matrix_sdk::ruma::MxcUri>::from(mxc.as_str())).await.unwrap();
        // The hostile event: an image in the clear that points at the encrypted picture's MXC.
        let hostile = sdk_room.send_raw("m.room.message", serde_json::json!({"msgtype":"m.image", "body":"x.png", "url": mxc, "info":{"mimetype":"image/png"}})).await.unwrap();
        let hostile = matrix_domain::EventId::new(hostile.response.event_id.as_str());
        let mut views = crate::ViewRequests::new();
        let tag = views.start(scope.clone()).unwrap();
        let _ = session.download_png(&tag, &hostile, false).await; // may fail: that is fine, it must not leave a trace
        let shown = session.download_png(&tag, &real, false).await.expect("the real encrypted event must still show");
        assert_eq!(shown.bytes, png, "same session: served ciphertext instead of the picture");
        drop(session);
        let session = AccountStore::open(root, AccountId::new(283)).unwrap().restore_with_http(phrase, http(&config)).await.unwrap();
        let shown = session.download_png(&tag, &real, false).await.expect("the real encrypted event must still show after a restart");
        assert_eq!(shown.bytes, png, "after restart: served ciphertext instead of the picture");
    });
}

/// Pseudo-random bytes behind an MP4 header: nothing decodes them here, and any run of them in a file is the video in the clear.
fn media_cache_mp4(len: usize) -> Vec<u8> {
    let mut out = b"\0\0\0\x18ftypmp42".to_vec();
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    while out.len() < len {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        out.extend_from_slice(&seed.to_le_bytes());
    }
    out
}

/// Login on a fresh store, an encrypted or plain room with one video in it, its store entries removed: the next read is a real miss.
async fn media_cache_video_room(config: &serde_json::Value, root: &std::path::Path, id: u64, url: &str, encrypted: bool, video: &[u8])
    -> (crate::auth::AccountSession, matrix_domain::RoomScope, matrix_domain::EventId, String) {
    use matrix_domain::{RoomId, RoomScope};
    let mut body = serde_json::json!({"visibility":"private", "name": format!("video-cache-{id}")});
    if encrypted {
        body["initial_state"] = serde_json::json!([{"type":"m.room.encryption", "state_key":"", "content":{"algorithm":"m.megolm.v1.aes-sha2"}}]);
    }
    let room_id = room_request(config, "alice", reqwest::Method::POST, "createRoom", body).await["room_id"].as_str().unwrap().to_owned();
    let scope = RoomScope { account_id: AccountId::new(id), room_id: RoomId::new(&room_id) };
    let session = AccountStore::create(root, AccountId::new(id)).unwrap()
        .password_login_with_http(HomeserverUrl::parse(url).unwrap(), "@alice:matrix-desktop.test",
            config["alice_password"].as_str().unwrap(), "media cache fixture passphrase", http(config)).await.unwrap();
    let client = session.client.as_ref().unwrap();
    client.encryption().wait_for_e2ee_initialization_tasks().await;
    crate::room_sync::RoomSync::sliding_catch_up(client).await.unwrap();
    let room = client.get_room(&matrix_sdk::ruma::RoomId::parse(&room_id).unwrap()).unwrap();
    let timeline = matrix_sdk_ui::timeline::RoomExt::timeline(&room).await.unwrap();
    let event = crate::sending::queue_attachment_waiting(client, &room, &timeline, ("v.mp4".into(), video.to_vec()),
        "video/mp4".parse().unwrap(), Default::default(), None).await.unwrap();
    let sent = room.event(&matrix_sdk::ruma::EventId::parse(event.as_str()).unwrap(), None).await.unwrap();
    let content = sent.raw().get_field::<serde_json::Value>("content").unwrap().unwrap();
    let mxc = content["url"].as_str().or(content["file"]["url"].as_str()).unwrap().to_owned();
    client.media_store().lock().await.unwrap().remove_media_content_for_uri(<&matrix_sdk::ruma::MxcUri>::from(mxc.as_str())).await.unwrap();
    (session, scope, event, mxc)
}

async fn media_cache_video(session: &crate::auth::AccountSession, tag: &crate::RequestTag, event: &matrix_domain::EventId) -> Result<std::sync::Arc<[u8]>, crate::media::MediaError> {
    crate::video_file::video_bytes(session.client.as_ref().unwrap(), session.account_id, tag, event, crate::video_file::MAX_VIDEO_BYTES, |_, _| ()).await
}

// A video read once is never asked for again: not after the background (the memory caches are dropped with the workers)
// and not after a restart, with the homeserver unreachable. Nothing of it is on disk in the clear.
#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; run with tools/auth_smoke.py"]
fn disposable_media_cache_video_reopens_without_the_network_after_background_and_restart() {
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap();
    runtime().block_on(async {
        let relay = CountingRelay::start(config["url"].as_str().unwrap()).await;
        let video = media_cache_mp4(3 * 1024 * 1024);
        for (encrypted, id) in [(false, 301u64), (true, 302u64)] {
            let label = if encrypted { "encrypted" } else { "plain" };
            let (session, scope, event, _) = media_cache_video_room(&config, root, id, &relay.url(), encrypted, &video).await;
            let mut views = crate::ViewRequests::new();
            let tag = views.start(scope.clone()).unwrap();
            let down = || relay.down.load(std::sync::atomic::Ordering::Relaxed);
            let mark = down();
            assert!(*media_cache_video(&session, &tag, &event).await.unwrap() == *video.as_slice(), "{label}");
            assert!(down() - mark > video.len() as u64, "{label}: control: the first read downloads");

            // Background: the workers end and take the in-memory caches with them.
            crate::media::auto_clear(session.account_id);
            let mark = relay.total();
            assert!(*media_cache_video(&session, &tag, &event).await.unwrap() == *video.as_slice(), "{label}");
            assert_eq!(relay.total(), mark, "{label}: after background the video was asked to the server again");

            drop(session);
            let mut files = Vec::new();
            files_under(&root.join(format!("account-{id}")), &mut files);
            assert!(!files.is_empty());
            let chunks = [&video[..64], &video[video.len() / 2..][..64], &video[video.len() - 64..]];
            assert!(!files.iter().any(|f| std::fs::read(f).is_ok_and(|b| chunks.iter().any(|c| b.windows(c.len()).any(|w| w == *c)))), "{label}: plaintext video on disk");

            // Restart with no network at all.
            let mark = relay.total();
            relay.offline.store(true, std::sync::atomic::Ordering::Relaxed);
            let session = AccountStore::open(root, AccountId::new(id)).unwrap().restore_with_http("media cache fixture passphrase", http(&config)).await.unwrap();
            let shown = media_cache_video(&session, &tag, &event).await;
            // Auto download and the system player read the same copy.
            let profile = root.join(format!("video-profile-{id}"));
            std::fs::create_dir_all(&profile).unwrap();
            let client = session.client.as_ref().unwrap();
            let fetched = crate::video_file::prefetch_attachment(client, session.account_id, &tag, &event, video.len(), |_, _| ()).await;
            crate::media::auto_clear(session.account_id);
            let opened = crate::video_file::download_video(client, session.account_id, &tag, &event, &profile, video.len(), |_, _| ()).await;
            assert!(shown.is_ok_and(|b| *b == *video.as_slice()), "{label}: restart");
            assert_eq!(fetched, Ok(()), "{label}: restart, auto download");
            assert!(std::fs::read(opened.expect("restart, system player").path()).unwrap() == video, "{label}");
            assert_eq!(relay.total(), mark, "{label}: something crossed the relay after the restart");

            relay.offline.store(false, std::sync::atomic::Ordering::Relaxed);

            // The receive cap still holds on a stored copy.
            crate::media::auto_clear(session.account_id);
            let capped = crate::video_file::download_video(client, session.account_id, &tag, &event, &profile, video.len() - 1, |_, _| ()).await;
            assert!(matches!(capped, Err(crate::media::MediaError::TooLarge)), "{label}: {:?}", capped.map(|_| ()));

            // Logout: the store goes with the account.
            let mut session = session;
            session.logout().await.unwrap();
            drop(session);
            let mut left = Vec::new();
            files_under(&root.join(format!("account-{id}")), &mut left);
            assert!(left.iter().all(|f| f.file_name().unwrap() == ".lock"), "{label}: left after logout: {left:?}");
        }
    });
}

// A plain `m.video` naming the MXC of an encrypted one must neither plant ciphertext under the real video's copy
// nor be handed the real video's plaintext.
#[cfg(unix)]
#[test]
#[ignore = "requires disposable Synapse; run with tools/auth_smoke.py"]
fn disposable_media_cache_plain_video_naming_an_encrypted_mxc_neither_poisons_nor_reads_it() {
    let config = fixture();
    let root = std::path::Path::new(config["ca"].as_str().unwrap()).parent().unwrap();
    runtime().block_on(async {
        let video = media_cache_mp4(64 * 1024);
        // Hostile read first (planting), then real first (reading).
        for (hostile_first, id) in [(true, 303u64), (false, 304u64)] {
            let (session, scope, real, mxc) = media_cache_video_room(&config, root, id, config["url"].as_str().unwrap(), true, &video).await;
            let room = session.client.as_ref().unwrap().get_room(&matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).unwrap()).unwrap();
            let hostile = room.send_raw("m.room.message", serde_json::json!({"msgtype":"m.video", "body":"x.mp4", "url": mxc, "info":{"mimetype":"video/mp4"}})).await.unwrap();
            let hostile = matrix_domain::EventId::new(hostile.response.event_id.as_str());
            let mut views = crate::ViewRequests::new();
            let tag = views.start(scope.clone()).unwrap();
            if !hostile_first {
                assert_eq!(media_cache_video(&session, &tag, &real).await.unwrap().as_ref(), video.as_slice());
            }
            let got = media_cache_video(&session, &tag, &hostile).await;
            assert!(!got.is_ok_and(|b| b.as_ref() == video.as_slice()), "the hostile event read the decrypted video");
            crate::media::auto_clear(session.account_id);
            assert!(*media_cache_video(&session, &tag, &real).await.unwrap() == *video.as_slice(), "hostile_first={hostile_first}: served ciphertext instead of the video");
            drop(session);
            let session = AccountStore::open(root, AccountId::new(id)).unwrap().restore_with_http("media cache fixture passphrase", http(&config)).await.unwrap();
            crate::media::auto_clear(session.account_id);
            assert!(*media_cache_video(&session, &tag, &real).await.unwrap() == *video.as_slice(), "hostile_first={hostile_first}: after restart");
        }
    });
}
