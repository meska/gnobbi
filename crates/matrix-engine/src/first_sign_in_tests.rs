//! An account without a picture signing in for the first time is not proposed a gnome.
use crate::verification::{VerificationCommand, VerificationEvent};
use matrix_domain::AccountId;
use matrix_sdk::Client;
use std::{sync::{Arc, Mutex}, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

/// A homeserver whose account has a name and no picture; returns its address and the request lines it got.
async fn server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or_default().to_owned();
                let (status, body) = if line.contains("/login") {
                    (200, r#"{"user_id":"@a:fake.test","access_token":"t","device_id":"D"}"#)
                } else if line.contains("/versions") {
                    (200, r#"{"versions":["v1.11"],"unstable_features":{}}"#)
                } else if line.contains("/displayname") {
                    (200, r#"{"displayname":"A"}"#)
                } else if line.contains("/avatar_url") {
                    (200, "{}")
                } else {
                    (404, r#"{"errcode":"M_NOT_FOUND","error":"x"}"#)
                };
                log.lock().unwrap().push(line);
                let reply = format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (url, seen)
}

#[tokio::test]
async fn first_sign_in_without_avatar_proposes_no_gnome() {
    let (url, seen) = server().await;
    let client = Client::builder().homeserver_url(&url).request_config(matrix_sdk::config::RequestConfig::new().disable_retry()).build().await.unwrap();
    client.matrix_auth().login_username("a", "b").await.unwrap();
    let dir = std::env::temp_dir().join(format!("gnobbi-first-sign-in-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mut commands, command_rx) = crate::bounded(std::num::NonZeroUsize::new(8).unwrap());
    let (event_tx, mut events) = crate::bounded(std::num::NonZeroUsize::new(64).unwrap());
    tokio::spawn(crate::verification::run_service(client, AccountId::new(1), command_rx, event_tx, Some(dir.clone())));
    // A command is served only once the first profile read, and whatever follows it, is over.
    let mut asked = false;
    loop {
        match tokio::time::timeout(Duration::from_secs(20), events.recv()).await.expect("event in time").expect("service alive") {
            VerificationEvent::ProfileCapabilities { .. } if !asked => {
                asked = true;
                assert!(commands.send(VerificationCommand::List { account_id: AccountId::new(1) }).await.is_ok());
            }
            VerificationEvent::Devices { .. } | VerificationEvent::Error { .. } if asked => break,
            _ => (),
        }
    }
    let seen = seen.lock().unwrap();
    assert!(seen.iter().any(|l| l.contains("/avatar_url")), "the profile was read: {seen:?}");
    assert!(!seen.iter().any(|l| l.contains("avatar_offer")), "no proposal asked or recorded: {seen:?}");
    assert!(!dir.join("avatar-offered").exists());
    std::fs::remove_dir_all(dir).unwrap();
}
