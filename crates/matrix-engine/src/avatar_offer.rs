//! The one-time proposal of a gnome avatar: at most once per account, over updates, restarts and devices.
use matrix_sdk::{Client, ruma::{events::GlobalAccountDataEventType, serde::Raw}};
use std::{path::Path, time::Duration};

/// Global account data that tells the account's other devices it was already asked.
const KIND: &str = "net.meskatech.gnobbi.avatar_offer";
/// The same on this device, in the account's store directory.
const MARKER: &str = "avatar-offered";
const DEADLINE: Duration = Duration::from_secs(30);

/// Whether to propose a gnome now, asked once the profile is known. A yes is recorded before it is returned,
/// so a proposal ignored until the app closes does not come back. Unreadable account data is a no, retried at the next start.
pub(crate) async fn claim(client: &Client, dir: &Path, has_avatar: bool) -> bool {
    let marker = dir.join(MARKER);
    if marker.exists() {
        return false;
    }
    let record = || std::fs::write(&marker, []).is_ok();
    if has_avatar {
        record();
        return false;
    }
    let account = client.account();
    let kind = GlobalAccountDataEventType::from(KIND);
    match tokio::time::timeout(DEADLINE, account.fetch_account_data(kind.clone())).await {
        Ok(Ok(Some(_))) => {
            record();
            false
        }
        // Without the local record it would come back at every start: then not at all.
        Ok(Ok(None)) if record() => {
            let content = serde_json::value::RawValue::from_string(r#"{"done":true}"#.into()).expect("static JSON");
            // Best effort: without it only another device could ask once more.
            let _ = tokio::time::timeout(DEADLINE, account.set_account_data_raw(kind, Raw::from_json(content))).await;
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verification::{VerificationCommand, VerificationEvent};
    use matrix_domain::AccountId;
    use std::sync::{Arc, Mutex};
    use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::TcpListener};

    /// A homeserver with one account data slot: `status` answers its read, `writes` counts the PUTs.
    #[derive(Clone)]
    struct Server {
        url: String,
        status: Arc<Mutex<u16>>,
        writes: Arc<Mutex<usize>>,
        /// Own display name and picture.
        profile: Arc<Mutex<(&'static str, bool)>>,
    }

    impl Server {
        async fn start(status: u16) -> Server {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let server = Server { url: format!("http://{}", listener.local_addr().unwrap()), status: Arc::new(Mutex::new(status)), writes: Arc::default(), profile: Arc::new(Mutex::new(("A", false))) };
            let s = server.clone();
            tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let s = s.clone();
                    tokio::spawn(async move {
                        let mut buf = vec![0u8; 8192];
                        let n = socket.read(&mut buf).await.unwrap_or(0);
                        let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                        let (name, avatar) = *s.profile.lock().unwrap();
                        let name = format!(r#"{{"displayname":"{name}"}}"#);
                        let (status, body) = if head.contains("/login") {
                            (200, r#"{"user_id":"@a:fake.test","access_token":"t","device_id":"D"}"#)
                        } else if head.contains("/versions") {
                            (200, r#"{"versions":["v1.11"],"unstable_features":{}}"#)
                        } else if head.contains("/displayname") {
                            (200, name.as_str())
                        } else if head.contains("/avatar_url") {
                            (200, if avatar { r#"{"avatar_url":"mxc://fake.test/a"}"# } else { "{}" })
                        } else if head.starts_with("PUT") && head.contains(KIND) {
                            *s.writes.lock().unwrap() += 1;
                            *s.status.lock().unwrap() = 200;
                            (200, "{}")
                        } else {
                            match *s.status.lock().unwrap() {
                                200 => (200, r#"{"done":true}"#),
                                404 => (404, r#"{"errcode":"M_NOT_FOUND","error":"x"}"#),
                                other => (other, r#"{"errcode":"M_UNKNOWN","error":"x"}"#),
                            }
                        };
                        let reply = format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                        let _ = socket.write_all(reply.as_bytes()).await;
                        let _ = socket.shutdown().await;
                    });
                }
            });
            server
        }

        async fn client(&self) -> Client {
            let client = Client::builder().homeserver_url(&self.url).request_config(matrix_sdk::config::RequestConfig::new().disable_retry()).build().await.unwrap();
            client.matrix_auth().login_username("a", "b").await.unwrap();
            client
        }

        fn writes(&self) -> usize {
            *self.writes.lock().unwrap()
        }
    }

    fn store(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gnobbi-avatar-offer-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn without_avatar_is_asked_once_and_recorded() {
        let (server, dir) = (Server::start(404).await, store("once"));
        let client = server.client().await;
        assert!(claim(&client, &dir, false).await);
        assert_eq!(server.writes(), 1);
        assert!(!claim(&client, &dir, false).await, "closed or ignored: not again");
    }

    #[tokio::test]
    async fn with_avatar_is_never_asked_even_after_removing_it() {
        let (server, dir) = (Server::start(404).await, store("avatar"));
        let client = server.client().await;
        assert!(!claim(&client, &dir, true).await);
        assert!(!claim(&client, &dir, false).await);
        assert_eq!(server.writes(), 0);
    }

    #[tokio::test]
    async fn already_asked_on_another_device_or_before_an_update() {
        // Another device: only the account data says so.
        let (server, dir) = (Server::start(200).await, store("other-device"));
        let client = server.client().await;
        assert!(!claim(&client, &dir, false).await);
        // After an update or a restart, a new client on the same store: the local record is enough.
        let fresh = Server::start(404).await;
        assert!(!claim(&fresh.client().await, &dir, false).await);
        assert_eq!(fresh.writes(), 0);
    }

    #[tokio::test]
    async fn unreadable_account_data_asks_nothing_and_retries_later() {
        let (server, dir) = (Server::start(500).await, store("unreadable"));
        let client = server.client().await;
        assert!(!claim(&client, &dir, false).await);
        assert_eq!(server.writes(), 0);
        *server.status.lock().unwrap() = 404;
        assert!(claim(&client, &dir, false).await);
    }

    /// `run_service` as the app runs it, with an account directory.
    struct Service {
        commands: crate::Sender<VerificationCommand>,
        events: crate::Receiver<VerificationEvent>,
    }

    impl Service {
        async fn start(server: &Server, dir: std::path::PathBuf) -> Service {
            let (commands, command_rx) = crate::bounded(std::num::NonZeroUsize::new(8).unwrap());
            let (event_tx, events) = crate::bounded(std::num::NonZeroUsize::new(64).unwrap());
            tokio::spawn(crate::verification::run_service(server.client().await, AccountId::new(1), command_rx, event_tx, Some(dir)));
            Service { commands, events }
        }

        async fn next(&mut self) -> VerificationEvent {
            tokio::time::timeout(Duration::from_secs(20), self.events.recv()).await.expect("event in time").expect("service alive")
        }

        /// The events about the profile and the offer from the next profile read to the end of it:
        /// a command is served only after the read, offer included, is over.
        async fn profile_read(&mut self) -> Vec<String> {
            let mut seen = Vec::new();
            loop {
                match self.next().await {
                    VerificationEvent::Profile { display_name, .. } => seen.push(format!("profile {}", display_name.unwrap())),
                    VerificationEvent::ProfileCapabilities { .. } => break,
                    VerificationEvent::AvatarOffer { .. } => seen.push("offer".into()),
                    _ => (),
                }
            }
            assert!(self.commands.send(VerificationCommand::List { account_id: AccountId::new(1) }).await.is_ok());
            loop {
                match self.next().await {
                    VerificationEvent::AvatarOffer { .. } => seen.push("offer".into()),
                    VerificationEvent::Devices { .. } | VerificationEvent::Error { .. } => return seen,
                    _ => (),
                }
            }
        }

        /// The name changes on the server and the next periodic read picks it up.
        async fn renamed(&mut self, server: &Server) -> Vec<String> {
            server.profile.lock().unwrap().0 = "B";
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(60)).await;
            tokio::time::resume();
            self.profile_read().await
        }
    }

    #[tokio::test]
    async fn service_offers_once_after_the_profile_without_avatar() {
        let (server, dir) = (Server::start(404).await, store("service-once"));
        let mut service = Service::start(&server, dir).await;
        assert_eq!(service.profile_read().await, ["profile A", "offer"]);
        assert_eq!(service.renamed(&server).await, ["profile B"]);
    }

    #[tokio::test]
    async fn service_offers_nothing_with_an_avatar() {
        let (server, dir) = (Server::start(404).await, store("service-avatar"));
        server.profile.lock().unwrap().1 = true;
        let mut service = Service::start(&server, dir).await;
        assert_eq!(service.profile_read().await, ["profile A"]);
        assert_eq!(server.writes(), 0);
    }

    /// Unreadable account data at the first profile leaves no local record: only the next start retries.
    #[tokio::test]
    async fn service_decides_only_at_the_first_profile() {
        let (server, dir) = (Server::start(500).await, store("service-first"));
        let mut service = Service::start(&server, dir).await;
        assert_eq!(service.profile_read().await, ["profile A"]);
        *server.status.lock().unwrap() = 404;
        assert_eq!(service.renamed(&server).await, ["profile B"]);
    }
}
