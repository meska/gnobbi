#![cfg(all(feature = "linux-vault", target_os = "linux"))]
#![recursion_limit = "256"]
//! Encrypted history across real client restarts, for a vault-protected profile
//! (alice) and a legacy local-phrase profile (bob), both with local account 1.
//! One phase per process, so a phase boundary is a genuine restart. Driven by
//! the vault_e2e script inside a private namespace; disposable accounts only.
use futures_util::FutureExt;
use matrix_domain::{RoomId, RoomScope, TransactionId};
use matrix_engine::{
    RoomListEvent, RoomSyncStatus, ViewRequests,
    auth::AccountSession,
    room_sync::RoomSync,
    sending::SendRequest,
    signin::{Secret, SignInError, SignInProfile, VaultError},
    vault::SecretService,
};
use std::path::PathBuf;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} required"))
}

struct Who {
    key: &'static str,
    peer: &'static str,
    name: &'static str,
    vault: bool,
}
fn opt(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn who() -> Who {
    let mut who = who_base();
    who.vault &= opt("DIME_E2E_SUFFIX").is_empty();
    who
}

fn who_base() -> Who {
    match env("DIME_E2E_WHO").as_str() {
        "v" => Who {
            key: "v",
            peer: "l",
            name: "alice",
            vault: true,
        },
        "l" => Who {
            key: "l",
            peer: "v",
            name: "bob",
            vault: false,
        },
        other => panic!("unknown profile {other}"),
    }
}

async fn identity(session: &AccountSession) -> String {
    let who = session.whoami().await.unwrap();
    let key = session.ed25519_key().await.unwrap();
    format!("{}\n{}\n{}", who.user_id(), who.device_id(), key)
}

async fn open(
    profile: &mut SignInProfile,
    who: &Who,
    ca: Vec<u8>,
) -> Result<AccountSession, SignInError> {
    if who.vault {
        profile.unlock_vault(&SecretService, Some(ca)).await
    } else {
        profile
            .unlock(Secret::new(env("DIME_E2E_PHRASE"))?, Some(ca))
            .await
    }
}

/// Runs the live sliding path until its first Ready (keys uploaded, rooms and members synced).
async fn sync_twice(sync: &mut RoomSync) {
    let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(256).unwrap());
    let run = matrix_engine::sliding::run(sync, &mut tx, || {});
    tokio::pin!(run);
    let ready = async {
        while let Some(event) = rx.recv().await {
            if matches!(event, RoomListEvent::Status(RoomSyncStatus::Ready)) {
                return;
            }
        }
        panic!("sync stream closed before Ready");
    };
    tokio::select! {
        _ = &mut run => panic!("sync ended before Ready"),
        () = tokio::time::timeout(std::time::Duration::from_secs(60), ready).map(|r| r.expect("never Ready")) => {}
    }
}

fn scope(session: &AccountSession, room: &str) -> RoomScope {
    RoomScope {
        account_id: session.account_id(),
        room_id: RoomId::new(room),
    }
}

#[test]
#[ignore = "requires the vault_e2e script e2ee"]
fn phase() {
    let who = who();
    let dir = PathBuf::from(env("DIME_E2E_DIR"));
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(env("FIXTURE_AUTH_CONFIG")).unwrap()).unwrap();
    let url = config["url"].as_str().unwrap().to_owned();
    let ca = std::fs::read(config["ca"].as_str().unwrap()).unwrap();
    let password = config[format!("{}_password", who.name)]
        .as_str()
        .unwrap()
        .to_owned();
    let user = format!("@{}:matrix-desktop.test", who.name);
    let expected_identity = dir.join(format!("{}-identity{}.txt", who.key, opt("DIME_E2E_SUFFIX")));
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut profile = SignInProfile::open(PathBuf::from(env("DIME_E2E_ROOT"))).unwrap();
    let phase = env("DIME_E2E_PHASE");
    // The SDK client must be dropped inside the live runtime.
    rt.block_on(async {
        match phase.as_str() {
            "login" => {
                let session = if who.vault {
                    profile
                        .password_login_vault(
                            &SecretService,
                            url,
                            user,
                            Secret::new(password).unwrap(),
                            Some(ca),
                        )
                        .await
                } else {
                    profile
                        .password_login(
                            url,
                            user,
                            Secret::new(password).unwrap(),
                            Secret::new(env("DIME_E2E_PHRASE")).unwrap(),
                            Some(ca),
                        )
                        .await
                }
                .unwrap();
                assert_eq!(session.account_id().as_u64(), 1);
                std::fs::write(&expected_identity, identity(&session).await).unwrap();
                sync_twice(&mut RoomSync::new(session)).await;
            }
            "setup" => {
                // Secret storage, backup and cross-signing created by whichever SDK built this binary.
                let mut session = open(&mut profile, &who, ca).await.unwrap();
                let key = session.setup_recovery().await.expect("setup recovery");
                std::fs::write(dir.join(format!("{}-recovery.txt", who.key)), key.expose()).unwrap();
                assert!(session.keys_recovered().await);
            }
            "settle" => {
                // Wait until the keys of the messages sent so far are in the backup.
                let mut session = open(&mut profile, &who, ca).await.unwrap();
                session.upload_key_backup().await.expect("backup steady");
            }
            "recover" => {
                // Second device: secrets from the recovery key, then every listed message decrypts.
                let mut session = open(&mut profile, &who, ca).await.unwrap();
                let key = std::fs::read_to_string(dir.join(format!("{}-recovery.txt", who.key))).unwrap();
                session.recover_secrets(&key).await.expect("recover secrets");
                let room = std::fs::read_to_string(dir.join("room.txt")).unwrap();
                let scope = scope(&session, &room);
                let mut sync = RoomSync::new(session);
                sync_twice(&mut sync).await;
                let mut views = ViewRequests::default();
                let mut missing = Vec::new();
                for t in env("DIME_E2E_TAGS").split(',') {
                    let n = if t == "-" { "" } else { t };
                    for (k, body) in [(who.peer, env(&format!("DIME_E2E_PEER_BODY{n}"))), (who.key, env(&format!("DIME_E2E_OWN_BODY{n}")))] {
                        let id = std::fs::read_to_string(dir.join(format!("{k}-sent{n}.txt"))).unwrap();
                        // The history page fetches missing keys from the backup on first decryption failure: poll briefly.
                        let mut ok = false;
                        for _ in 0..15 {
                            let tag = views.start(scope.clone()).unwrap();
                            let page = sync.history_page(tag, None).await.unwrap();
                            ok = page.events.iter().any(|e| e.event_id.as_str() == id && e.body == body);
                            if ok { break; }
                            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                        }
                        if !ok { missing.push(format!("{k}{n}")); }
                    }
                }
                assert!(missing.is_empty(), "not decrypted: {missing:?}");
            }
            "send" | "read" => {
                let session = open(&mut profile, &who, ca).await.unwrap();
                // Same account/device/Ed25519 key as the original login, not a new device.
                assert_eq!(
                    identity(&session).await,
                    std::fs::read_to_string(&expected_identity).unwrap()
                );
                if opt("DIME_E2E_KEYS") == "1" {
                    assert!(session.keys_recovered().await, "backup and cross-signing kept");
                }
                let room = std::fs::read_to_string(dir.join("room.txt")).unwrap();
                let scope = scope(&session, &room);
                let mut sync = RoomSync::new(session);
                if phase == "send" || env("DIME_E2E_SYNC") == "1" {
                    sync_twice(&mut sync).await;
                }
                if phase == "send" {
                    // A send right after Ready is sometimes refused with Transport, on 0.19.1 too: retry.
                    let mut tries = 0;
                    let id = loop {
                        let request = SendRequest {
                            sticker: None,
                            scope: scope.clone(),
                            transaction_id: TransactionId::new(format!("vault-e2ee-{}{}", who.key, opt("DIME_E2E_TAG"))),
                            body: env(&format!("DIME_E2E_OWN_BODY{}", opt("DIME_E2E_TAG"))),
                            attachment: None, poll: None,
                            mentions: Vec::new(),
                        };
                        match sync.send_text(&request).await {
                            Err(e) if tries < 4 => {
                                tries += 1;
                                eprintln!("send attempt {tries} failed: {e:?}");
                                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                            }
                            other => break other.unwrap(),
                        }
                    };
                    std::fs::write(dir.join(format!("{}-sent{}.txt", who.key, opt("DIME_E2E_TAG"))), id.as_str()).unwrap();
                } else {
                    let mut views = ViewRequests::default();
                    let tag = views.start(scope).unwrap();
                    let page = sync.history_page(tag, None).await.unwrap();
                    for (key, body, outgoing) in [
                        (who.peer, env(&format!("DIME_E2E_PEER_BODY{}", opt("DIME_E2E_TAG"))), false),
                        (who.key, env(&format!("DIME_E2E_OWN_BODY{}", opt("DIME_E2E_TAG"))), true),
                    ] {
                        let id =
                            std::fs::read_to_string(dir.join(format!("{key}-sent{}.txt", opt("DIME_E2E_TAG")))).unwrap();
                        let event = page
                            .events
                            .iter()
                            .find(|e| e.event_id.as_str() == id)
                            .expect("encrypted event present");
                        assert_eq!(event.body, body, "decrypted plaintext");
                        assert_eq!(event.outgoing, outgoing);
                    }
                }
            }
            "fail" => {
                let result = match env("DIME_E2E_EXPECT").as_str() {
                    "vault-on-legacy" | "missing" | "unavailable" | "locked" => {
                        profile.unlock_vault(&SecretService, Some(ca)).await
                    }
                    "phrase-on-vault" | "wrong-phrase" | "recovery-material" => {
                        profile
                            .unlock(Secret::new(env("DIME_E2E_SECRET")).unwrap(), Some(ca))
                            .await
                    }
                    other => panic!("unknown expectation {other}"),
                };
                let error = result.err().expect("unlock must fail");
                match env("DIME_E2E_EXPECT").as_str() {
                    "vault-on-legacy" | "phrase-on-vault" => {
                        assert_eq!(error, SignInError::ProtectionMismatch)
                    }
                    "missing" => assert_eq!(error, SignInError::Vault(VaultError::Missing)),
                    "unavailable" => assert_eq!(error, SignInError::Vault(VaultError::Unavailable)),
                    "locked" => assert_eq!(error, SignInError::Vault(VaultError::Locked)),
                    _ => assert!(!matches!(error, SignInError::ProtectionMismatch)),
                }
            }
            other => panic!("unknown phase {other}"),
        }
    });
}
