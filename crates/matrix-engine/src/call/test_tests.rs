use std::io::{BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex};

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::RequestConfig;
use matrix_sdk::store::RoomLoadSettings;
use serde_json::{Value, json};

use super::*;

const STICKY: &str = "org.matrix.msc4354";
const DELAYED: &str = "org.matrix.msc4140";
/// Without it the SDK does not ask for the transports.
const TRANSPORTS: &str = "org.matrix.msc4143";

/// A homeserver with the given features, transports and answer to a token request; it keeps
/// every request line and body.
fn server(
    features: &[&str],
    transports: Value,
    token: (u16, Value),
    rooms: bool,
) -> (String, Arc<Mutex<Vec<(String, String)>>>) {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let features: serde_json::Map<_, _> = features
        .iter()
        .map(|f| (f.to_string(), true.into()))
        .collect();
    let versions = json!({"versions": ["v1.11"], "unstable_features": features});
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().map_while(Result::ok) {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut first, mut line, mut length) = (String::new(), String::new(), 0);
            reader.read_line(&mut first).unwrap();
            while reader.read_line(&mut line).unwrap() > 2 {
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                line.clear();
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            log.lock()
                .unwrap()
                .push((first.clone(), String::from_utf8_lossy(&body).into_owned()));
            let (status, body) = if first.contains("/versions") {
                (200, versions.clone())
            } else if first.contains("/rtc/transports") {
                (200, json!({"rtc_transports": transports.clone()}))
            } else if first.contains("/get_token") {
                token.clone()
            } else if first.contains("/sync") {
                let join = if rooms {
                    json!({"!room:test": {}})
                } else {
                    json!({})
                };
                (200, json!({"next_batch": "s1", "rooms": {"join": join}}))
            } else {
                (404, json!({"errcode": "M_UNRECOGNIZED", "error": ""}))
            };
            let body = body.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, seen)
}

async fn client(url: String) -> Client {
    let client = Client::builder()
        .homeserver_url(url)
        .request_config(RequestConfig::new().disable_retry())
        .build()
        .await
        .unwrap();
    let session: MatrixSession = serde_json::from_value(
        json!({"user_id": "@a:test", "device_id": "D", "access_token": "t"}),
    )
    .unwrap();
    client
        .matrix_auth()
        .restore_session(session, RoomLoadSettings::default())
        .await
        .unwrap();
    client.sync_once(Default::default()).await.unwrap();
    client
}

fn livekit() -> Value {
    json!([{"type": "m.livekit", "url": "ws://sfu.test"}])
}

async fn outcome(
    features: &[&str],
    transports: Value,
    token: (u16, Value),
    rooms: bool,
) -> Result<TestAccess, TestFailure> {
    let (url, _) = server(features, transports, token, rooms);
    test_access(&client(url).await).await
}

#[tokio::test]
async fn each_missing_piece_is_named() {
    let ok = || (200, json!({"jwt": "j", "url": "ws://sfu.test"}));
    let all = [STICKY, DELAYED, TRANSPORTS];
    for (features, transports, token, rooms, want) in [
        (&[DELAYED, TRANSPORTS][..], livekit(), ok(), true, TestFailure::Sticky),
        (&[STICKY, TRANSPORTS][..], livekit(), ok(), true, TestFailure::Delayed),
        (&all[..], json!([]), ok(), true, TestFailure::Transport),
        (&all[..], livekit(), ok(), false, TestFailure::NoRoom),
        (
            &all[..],
            livekit(),
            (403, json!({"errcode": "M_FORBIDDEN", "error": "no"})),
            true,
            TestFailure::Token,
        ),
    ] {
        assert_eq!(
            outcome(features, transports, token, rooms).await.err(),
            Some(want)
        );
    }
}

#[tokio::test]
async fn a_homeserver_out_of_reach_is_said_so() {
    // Signed in while it answered, gone at the time of the test.
    let client = Client::builder()
        .homeserver_url("http://127.0.0.1:1")
        .request_config(RequestConfig::new().disable_retry())
        .build()
        .await
        .unwrap();
    assert_eq!(
        test_access(&client).await.err(),
        Some(TestFailure::Unreachable)
    );
}

/// Two members of one slot that is not the room's call, and no event sent.
#[tokio::test]
async fn the_test_stays_out_of_the_room_and_of_its_call() {
    let (url, seen) = server(
        &[STICKY, DELAYED, TRANSPORTS],
        livekit(),
        (200, json!({"jwt": "j", "url": "ws://sfu.test"})),
        true,
    );
    let access = test_access(&client(url).await).await.ok().unwrap();
    assert_eq!(access.sfu_url, "ws://sfu.test");
    let seen = seen.lock().unwrap();
    let asked: Vec<Value> = seen
        .iter()
        .filter(|(line, _)| line.contains("/get_token"))
        .map(|(_, body)| serde_json::from_str(body).unwrap())
        .collect();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0]["slot_id"], asked[1]["slot_id"]);
    assert!(
        asked[0]["slot_id"]
            .as_str()
            .unwrap()
            .starts_with("m.call#test-"),
        "{}",
        asked[0]
    );
    assert_ne!(asked[0], asked[1], "two different members");
    assert!(
        !seen.iter().any(|(line, _)| line.contains("/send/")),
        "{seen:?}"
    );
}

/// Tuwunel with LiveKit down answers 502, which the SDK goes on retrying past any patience.
#[tokio::test]
async fn a_token_that_keeps_failing_is_not_a_silent_homeserver() {
    let (url, _) = server(
        &[STICKY, DELAYED, TRANSPORTS],
        livekit(),
        (502, json!({"errcode": "M_UNKNOWN", "error": "LiveKit"})),
        true,
    );
    let client = Client::builder().homeserver_url(url).build().await.unwrap();
    let session: MatrixSession = serde_json::from_value(
        json!({"user_id": "@a:test", "device_id": "D", "access_token": "t"}),
    )
    .unwrap();
    client
        .matrix_auth()
        .restore_session(session, RoomLoadSettings::default())
        .await
        .unwrap();
    client.sync_once(Default::default()).await.unwrap();
    assert_eq!(
        access(&client, Duration::from_secs(2)).await.err(),
        Some(TestFailure::Token)
    );
}
