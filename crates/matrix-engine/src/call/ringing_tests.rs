//! `can_call` against a fake homeserver: what `/versions` declares decides whether the transports are asked for.
use super::can_call;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// `can_call` on a server that declares `features` and answers the transports with `status`; also how often they were asked.
async fn ask(
    features: &[&str],
    status: &'static str,
) -> (Result<bool, matrix_sdk::HttpError>, usize) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let flags: serde_json::Map<_, _> = features
        .iter()
        .map(|f| ((*f).to_owned(), true.into()))
        .collect();
    let versions =
        serde_json::json!({ "versions": ["v1.11"], "unstable_features": flags }).to_string();
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let read = stream.read(&mut request).await.unwrap_or(0);
            let (status, body) =
                if String::from_utf8_lossy(&request[..read]).contains("/rtc/transports") {
                    *count.lock().unwrap() += 1;
                    (status, r#"{"errcode":"M_UNRECOGNIZED","error":"no"}"#)
                } else {
                    ("200 OK", versions.as_str())
                };
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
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
    let session: matrix_sdk::authentication::matrix::MatrixSession =
        serde_json::from_value(serde_json::json!({
            "user_id": "@a:fixture.invalid", "device_id": "DEVICE", "access_token": "fixture"
        }))
        .unwrap();
    client.restore_session(session).await.unwrap();
    let answer = can_call(&client).await;
    server.abort();
    let asked = *asked.lock().unwrap();
    (answer, asked)
}

const STICKY: &str = "org.matrix.msc4354";
const DELAYED: &str = "org.matrix.msc4140";

#[tokio::test]
async fn transports_are_asked_for_only_when_the_server_declares_them() {
    let (answer, asked) = ask(&[STICKY, DELAYED], "500 Internal Server Error").await;
    assert!(matches!(answer, Ok(false)), "{answer:?}");
    assert_eq!(asked, 0);
    let (answer, asked) = ask(&[STICKY, DELAYED, "org.matrix.msc4143"], "404 Not Found").await;
    assert!(matches!(answer, Ok(false)), "{answer:?}");
    assert_eq!(asked, 1);
    let (answer, asked) = ask(
        &[STICKY, DELAYED, "org.matrix.msc4143"],
        "500 Internal Server Error",
    )
    .await;
    assert!(answer.is_err(), "{answer:?}");
    assert!(asked > 0);
}

#[test]
fn small_rooms_ring_and_large_ones_are_only_told() {
    let others = [matrix_sdk::ruma::owned_user_id!("@b:x")];
    let small = super::ring_content(super::RING_MAX_MEMBERS, &others);
    assert_eq!(small["notification_type"], "ring");
    assert_eq!(
        small["m.mentions"],
        serde_json::json!({ "user_ids": ["@b:x"] })
    );
    let large = super::ring_content(super::RING_MAX_MEMBERS + 1, &others);
    assert_eq!(large["notification_type"], "notification");
    assert_eq!(large["m.mentions"], serde_json::json!({ "room": true }));
}
