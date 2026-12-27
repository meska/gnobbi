//! Per-homeserver courtesy of the SDK transport: the wait after a 429 and the cap on parallel reads.
#![cfg(all(feature = "sdk", not(target_family = "wasm")))]

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use matrix_engine::sdk::{
    Client,
    config::RequestConfig,
    media::{MediaFormat, MediaRequestParameters},
    ruma::{
        api::{MatrixVersion, client::discovery::get_supported_versions, client::room::get_room_event},
        events::room::MediaSource,
        owned_event_id, owned_room_id,
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// What the server answers to request number `n` (from 0); `None` never answers.
type Script = fn(usize, &str) -> Option<String>;

struct Server {
    address: SocketAddr,
    seen: Arc<Mutex<Vec<(String, Instant)>>>,
}

impl Server {
    async fn start(script: Script) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let log = log.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut buffer = [0; 4096];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&buffer[..n]),
                        }
                    }
                    let line = String::from_utf8_lossy(&head).lines().next().unwrap().to_owned();
                    let n = {
                        let mut log = log.lock().unwrap();
                        log.push((line.clone(), Instant::now()));
                        log.len() - 1
                    };
                    match script(n, &line) {
                        Some(response) => {
                            let _ = stream.write_all(response.as_bytes()).await;
                            let _ = stream.shutdown().await;
                        }
                        None => tokio::time::sleep(Duration::from_secs(60)).await,
                    }
                });
            }
        });
        Self { address, seen }
    }

    fn times(&self, part: &str) -> Vec<Instant> {
        self.seen.lock().unwrap().iter().filter(|(line, _)| line.contains(part)).map(|(_, at)| *at).collect()
    }
}

fn reply(status: &str, headers: &str, body: &str) -> Option<String> {
    Some(format!("HTTP/1.1 {status}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()))
}

fn ok() -> Option<String> {
    reply("200 OK", "", r#"{"versions":["v1.11"],"event_id":"$e"}"#)
}

fn limited(extra: &str) -> Option<String> {
    reply("429 Too Many Requests", "", &format!(r#"{{"errcode":"M_LIMIT_EXCEEDED","error":"slow"{extra}}}"#))
}

async fn client(server: &Server) -> Client {
    Client::builder()
        .homeserver_url(format!("http://{}", server.address))
        .sliding_sync_version_builder(matrix_engine::sdk::sliding_sync::VersionBuilder::None)
        .server_versions([MatrixVersion::V1_11])
        // As the app: no SDK retry.
        .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(20)))
        .build()
        .await
        .unwrap()
}

/// A plain GET without authentication.
async fn read(client: &Client) -> bool {
    client.send(get_supported_versions::Request::new()).await.is_ok()
}

fn media(client: &Client, id: usize) -> impl std::future::Future<Output = ()> + Send + 'static {
    let client = client.clone();
    async move {
        let request = MediaRequestParameters {
            source: MediaSource::Plain(format!("mxc://fixture.invalid/{id}").into()),
            format: MediaFormat::File,
        };
        let _ = client.media().get_media_content(&request, false).await;
    }
}

struct Sink(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_429_waits_the_time_the_server_asked() {
    let server = Server::start(|n, _| if n == 0 { limited(r#","retry_after_ms":1500"#) } else { ok() }).await;
    let client = client(&server).await;
    // What the app's error log receives: one warning, without address or token.
    let log = Arc::new(Mutex::new(Vec::new()));
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing_subscriber::filter::LevelFilter::WARN)
        .with_ansi(false)
        .with_writer(move || Sink(writer.clone()))
        .finish();
    // Global: a thread-local subscriber races the callsite cache of the tests running beside this one.
    tracing::subscriber::set_global_default(subscriber).unwrap();
    assert!(read(&client).await, "the read is sent again after the wait");
    assert!(client.is_throttled(), "callers can tell a pause from a failure");
    let log = String::from_utf8(log.lock().unwrap().clone()).unwrap();
    let line = log.lines().find(|l| l.contains("429 from a homeserver")).expect("the 429 is logged");
    assert!(!line.contains("127.0.0.1") && !line.contains("_matrix"), "{line}");
    let seen = server.times("versions");
    assert_eq!(seen.len(), 2);
    assert!(seen[1] - seen[0] >= Duration::from_millis(1500), "{:?}", seen[1] - seen[0]);
}

#[tokio::test]
async fn the_retry_after_header_is_respected_without_a_json_body() {
    let server = Server::start(|n, _| if n == 0 { reply("429 Too Many Requests", "Retry-After: 2\r\n", "<html>") } else { ok() }).await;
    assert!(read(&client(&server).await).await);
    let seen = server.times("versions");
    assert!(seen[1] - seen[0] >= Duration::from_secs(2), "{:?}", seen[1] - seen[0]);
}

#[tokio::test]
async fn without_an_indication_the_wait_grows() {
    let server = Server::start(|_, _| limited("")).await;
    assert!(!read(&client(&server).await).await, "gives up after a few attempts");
    let seen = server.times("versions");
    assert_eq!(seen.len(), 3);
    assert!(seen[1] - seen[0] >= Duration::from_secs(2), "{:?}", seen[1] - seen[0]);
    assert!(seen[2] - seen[1] >= Duration::from_secs(4), "{:?}", seen[2] - seen[1]);
}

#[tokio::test]
async fn a_request_the_sdk_retries_is_not_sent_again_by_the_transport_too() {
    let server = Server::start(|_, _| limited(r#","retry_after_ms":100"#)).await;
    let client = Client::builder()
        .homeserver_url(format!("http://{}", server.address))
        .sliding_sync_version_builder(matrix_engine::sdk::sliding_sync::VersionBuilder::None)
        .server_versions([MatrixVersion::V1_11])
        // As the SDK's own `short_retry()` calls: three attempts in all.
        .request_config(RequestConfig::new().retry_limit(3))
        .build()
        .await
        .unwrap();
    assert!(!read(&client).await);
    let seen = server.times("versions");
    assert_eq!(seen.len(), 3, "the SDK's attempts, not multiplied");
    assert!(seen[1] - seen[0] >= Duration::from_millis(100), "{:?}", seen[1] - seen[0]);
}

#[tokio::test]
async fn only_that_server_waits_and_its_accounts_wait_together() {
    let slow = Server::start(|n, _| if n == 0 { limited(r#","retry_after_ms":2000"#) } else { ok() }).await;
    let other = Server::start(|_, _| ok()).await;
    let (first, second, third) = (client(&slow).await, client(&slow).await, client(&other).await);
    let waiting = tokio::spawn(async move { read(&first).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let began = Instant::now();
    assert!(read(&third).await);
    assert!(began.elapsed() < Duration::from_millis(500), "another server is not slowed: {:?}", began.elapsed());
    assert!(read(&second).await);
    assert!(began.elapsed() >= Duration::from_millis(1600), "same server, same pause: {:?}", began.elapsed());
    assert!(waiting.await.unwrap());
}

#[tokio::test]
async fn no_burst_when_the_pause_ends() {
    let server = Server::start(|n, _| if n == 0 { limited(r#","retry_after_ms":1000"#) } else { ok() }).await;
    let client = client(&server).await;
    let mut tasks = Vec::new();
    for i in 0..8 {
        let client = client.clone();
        tasks.push(tokio::spawn(async move { read(&client).await }));
        if i == 0 {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
    for task in tasks {
        assert!(task.await.unwrap());
    }
    let seen = server.times("versions");
    assert_eq!(seen.len(), 9, "one refusal, then each request once");
    assert!(seen[1] - seen[0] >= Duration::from_millis(1000));
    for pair in seen[1..].windows(2) {
        assert!(pair[1] - pair[0] >= Duration::from_millis(150), "burst: {:?}", pair[1] - pair[0]);
    }
}

#[tokio::test]
async fn an_absurd_or_unreadable_wait_neither_breaks_nor_forgets_the_pause() {
    // Huge (capped, so no overflow), then still waiting.
    let huge = Server::start(|_, _| limited(r#","retry_after_ms":9007199254740991"#)).await;
    let header = Server::start(|_, _| reply("429 Too Many Requests", "Retry-After: 999999999999\r\n", "")).await;
    for server in [&huge, &header] {
        let client = client(server).await;
        assert!(tokio::time::timeout(Duration::from_secs(3), read(&client)).await.is_err());
        assert!(client.is_throttled());
        assert_eq!(server.times("versions").len(), 1, "nothing is sent during the pause");
    }
    // Unreadable values count as no indication: the backoff applies.
    let text = Server::start(|n, _| if n == 0 { limited(r#","retry_after_ms":"soon""#) } else { ok() }).await;
    let negative = Server::start(|n, _| if n == 0 { reply("429 Too Many Requests", "Retry-After: -5\r\n", "not json") } else { ok() }).await;
    for server in [&text, &negative] {
        assert!(read(&client(server).await).await);
        let seen = server.times("versions");
        assert!(seen[1] - seen[0] >= Duration::from_secs(2), "{:?}", seen[1] - seen[0]);
    }
    // A date already past asks for no wait.
    let past = Server::start(|n, _| if n == 0 { reply("429 Too Many Requests", "Retry-After: Wed, 21 Oct 2015 07:28:00 GMT\r\n", "") } else { ok() }).await;
    let began = Instant::now();
    assert!(read(&client(&past).await).await);
    assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
}

#[tokio::test]
async fn cancelled_waiters_and_downloads_free_their_place() {
    // The first six downloads never answer; a read is refused once.
    let server = Server::start(|n, line| {
        if line.contains("/media/") { None } else if n == 6 { limited(r#","retry_after_ms":1000"#) } else { ok() }
    })
    .await;
    let client = client(&server).await;
    client.matrix_auth().restore_session(session(), Default::default()).await.unwrap();
    let downloads: Vec<_> = (0..12).map(|i| tokio::spawn(media(&client, i))).collect();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.times("/media/").len(), 6);
    let first = client.clone();
    let first = tokio::spawn(async move { read(&first).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let second = client.clone();
    let second = tokio::spawn(async move { read(&second).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    // The one holding the turn goes away during the pause, and so do the running downloads.
    first.abort();
    downloads.iter().for_each(|task| task.abort());
    assert!(tokio::time::timeout(Duration::from_secs(3), second).await.expect("the turn is free").unwrap());
    tokio::spawn(media(&client, 99));
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(server.times("/media/").len(), 7, "the permits are free");
}

#[tokio::test]
async fn downloads_are_capped_and_do_not_hold_up_sync_or_send() {
    // Media never answers; everything else does.
    let server = Server::start(|_, line| if line.contains("/media/") { None } else { ok() }).await;
    let client = client(&server).await;
    client.matrix_auth().restore_session(session(), Default::default()).await.unwrap();
    for i in 0..20 {
        tokio::spawn(media(&client, i));
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(server.times("/media/").len(), 6, "parallel downloads from one server");
    // Sliding sync is a POST, sending an event a PUT, `/sync` a long poll: none of them queues behind the downloads.
    let began = Instant::now();
    let typing = matrix_engine::sdk::ruma::api::client::typing::create_typing_event::v3::Request::new(
        "@a:fixture.invalid".try_into().unwrap(),
        owned_room_id!("!r:fixture.invalid"),
        matrix_engine::sdk::ruma::api::client::typing::create_typing_event::v3::Typing::No,
    );
    let _ = client.send(typing).await;
    let _ = client.send(matrix_engine::sdk::ruma::api::client::sync::sync_events::v3::Request::new()).await;
    assert!(began.elapsed() < Duration::from_secs(2), "{:?}", began.elapsed());
    assert_eq!((server.times("/typing/").len(), server.times("/sync").len()), (1, 1));
    // Other reads have their own lane.
    let _ = client.send(get_room_event::v3::Request::new(owned_room_id!("!r:fixture.invalid"), owned_event_id!("$e"))).await;
    assert_eq!(server.times("/event/").len(), 1);
}

#[tokio::test]
async fn a_per_action_limit_does_not_pause_the_server() {
    let server = Server::start(|_, line| if line.contains("/presence/") { limited(r#","retry_after_ms":10000"#) } else { ok() }).await;
    let client = client(&server).await;
    let presence = matrix_engine::sdk::ruma::api::client::presence::get_presence::v3::Request::new("@a:fixture.invalid".try_into().unwrap());
    client.matrix_auth().restore_session(session(), Default::default()).await.unwrap();
    assert!(client.send(presence).await.is_err());
    assert_eq!(server.times("/presence/").len(), 1);
    assert!(!client.is_throttled());
}

fn session() -> matrix_engine::sdk::authentication::matrix::MatrixSession {
    matrix_engine::sdk::authentication::matrix::MatrixSession {
        meta: matrix_engine::sdk::SessionMeta { user_id: "@a:fixture.invalid".try_into().unwrap(), device_id: "D".into() },
        tokens: matrix_engine::sdk::SessionTokens { access_token: "x".into(), refresh_token: None },
    }
}
