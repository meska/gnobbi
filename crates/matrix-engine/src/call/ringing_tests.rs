//! `call_blocker` against a fake homeserver: what `/versions` declares decides whether the transports are asked for.
use super::call_blocker;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// `call_blocker` on a server that declares `features` and answers the transports with `status`; also how often they were asked.
async fn ask(features: &[&str], status: &'static str) -> (Result<Option<&'static str>, matrix_sdk::HttpError>, usize) {
    ask_after(None, features, status).await
}

/// [`ask`] on a client that already cached what the server declared before (`cached`).
async fn ask_after(cached: Option<&[&str]>, features: &[&str], status: &'static str) -> (Result<Option<&'static str>, matrix_sdk::HttpError>, usize) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let body = |features: &[&str]| {
        let flags: serde_json::Map<_, _> = features.iter().map(|f| ((*f).to_owned(), true.into())).collect();
        serde_json::json!({ "versions": ["v1.11"], "unstable_features": flags }).to_string()
    };
    let declared = Arc::new(Mutex::new(body(cached.unwrap_or(features))));
    let versions = declared.clone();
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let read = stream.read(&mut request).await.unwrap_or(0);
            let served;
            let (status, body) = if String::from_utf8_lossy(&request[..read]).contains("/rtc/transports") {
                *count.lock().unwrap() += 1;
                (status, r#"{"errcode":"M_UNRECOGNIZED","error":"no"}"#)
            } else {
                served = versions.lock().unwrap().clone();
                ("200 OK", served.as_str())
            };
            let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    let client = matrix_sdk::Client::builder()
        .homeserver_url(format!("http://{address}"))
        .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
        .request_config(matrix_sdk::config::RequestConfig::new().retry_limit(0))
        .build()
        .await
        .unwrap();
    let session: matrix_sdk::authentication::matrix::MatrixSession = serde_json::from_value(serde_json::json!({
        "user_id": "@a:fixture.invalid", "device_id": "DEVICE", "access_token": "fixture"
    }))
    .unwrap();
    client.restore_session(session).await.unwrap();
    if cached.is_some() {
        client.unstable_features().await.unwrap();
        *declared.lock().unwrap() = body(features);
    }
    let answer = call_blocker(&client).await;
    server.abort();
    let asked = *asked.lock().unwrap();
    (answer, asked)
}

const STICKY: &str = "org.matrix.msc4354";
const DELAYED: &str = "org.matrix.msc4140";

#[tokio::test]
async fn transports_are_asked_for_only_when_the_server_declares_them() {
    let (answer, asked) = ask(&[STICKY, DELAYED], "500 Internal Server Error").await;
    assert!(matches!(answer, Ok(Some(_))), "{answer:?}");
    assert_eq!(asked, 0);
    let (answer, asked) = ask(&[STICKY, DELAYED, "org.matrix.msc4143"], "404 Not Found").await;
    assert!(matches!(answer, Ok(Some(_))), "{answer:?}");
    assert_eq!(asked, 1);
    let (answer, asked) = ask(&[STICKY, DELAYED, "org.matrix.msc4143"], "500 Internal Server Error").await;
    assert!(answer.is_err(), "{answer:?}");
    assert!(asked > 0);
}

/// The server turned the features on after this client cached `/versions` without them.
#[tokio::test]
async fn a_stale_versions_cache_does_not_hide_calls() {
    let (answer, asked) = ask_after(Some(&[DELAYED]), &[STICKY, DELAYED, "org.matrix.msc4143"], "404 Not Found").await;
    assert_eq!(asked, 1, "the transports were not asked: {answer:?}");
    // Also when only the flag behind the transports is missing from the cache.
    let (answer, asked) = ask_after(Some(&[STICKY, DELAYED]), &[STICKY, DELAYED, "org.matrix.msc4143"], "404 Not Found").await;
    assert_eq!(asked, 1, "the transports were not asked: {answer:?}");
}
