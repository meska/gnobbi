use crate::identity_reset::{ResetAuth, ResetError as IdentityResetError, ResetStart};

async fn ir_start(session: &AccountSession) -> ((String, String), Box<crate::identity_reset::IdentityReset>) {
    let client = session.client.as_ref().unwrap();
    client.encryption().wait_for_e2ee_initialization_tasks().await;
    client.encryption().bootstrap_cross_signing(None).await.unwrap();
    let before = ir_state(client).await;
    match session.start_identity_reset().await {
        Ok(ResetStart::Pending(reset)) => {
            assert_eq!(reset.auth(), &ResetAuth::Password);
            (before, reset)
        }
        _ => panic!("the server must ask for the password"),
    }
}

/// Private keys of this device and the public master key of the server, as strings that can be compared.
async fn ir_state(client: &matrix_sdk::Client) -> (String, String) {
    let secrets = serde_json::to_string(&client.encryption().export_secrets_bundle().await.unwrap().cross_signing).unwrap();
    let user = client.user_id().unwrap();
    let identity = client.encryption().request_user_identity(user).await.unwrap().unwrap();
    (secrets, serde_json::to_string(identity.master_key()).unwrap())
}

async fn ir_complete(client: &matrix_sdk::Client) -> bool {
    let s = client.encryption().cross_signing_status().await.unwrap();
    s.has_master && s.has_self_signing && s.has_user_signing
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_identity_reset_abandoned_or_wrong_password_keeps_the_old_identity() {
    runtime().block_on(async {
        let config = fixture();
        let session = login(&config, "alice", 25).await;
        let client = session.client.as_ref().unwrap().clone();
        let (before, reset) = ir_start(&session).await;
        let wrong = reset.confirm(Some(crate::verification::DevicePassword::new("not-the-password".into()))).await;
        assert!(matches!(wrong, Err(IdentityResetError::WrongPassword)));
        reset.abandon().await;
        assert!(ir_state(&client).await == before, "same private and public master as before the start");
        assert!(ir_complete(&client).await);
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_identity_reset_cancel_after_the_password_still_delivers_the_new_key() {
    runtime().block_on(async {
        let config = fixture();
        let session = login(&config, "alice", 25).await;
        let client = session.client.as_ref().unwrap().clone();
        let (before, reset) = ir_start(&session).await;
        let password = crate::verification::DevicePassword::new(config["alice_password"].as_str().unwrap().into());
        // The flag goes up while the password is on its way (SDK 0.20 sends nothing once cancelled; 0.19 still sent it):
        // the server takes the password, the reset happened, so the key must come out.
        let (key, ()) = tokio::join!(reset.confirm(Some(password)), async {
            tokio::task::yield_now().await;
            reset.cancel().await;
        });
        let key = key.expect("accepted by the server: new backup and key");
        assert!(!key.expose().is_empty());
        let after = ir_state(&client).await;
        assert_ne!(after.1, before.1, "the server has a new master key");
        assert!(ir_complete(&client).await);
        assert!(client.encryption().backups().fetch_exists_on_server().await.unwrap());
    });
}

// ---- QA of the whole flow (disposable Synapse, one fresh server per contract; `tools/auth_smoke.py --filter identity_reset_qa`) ----
// Only booleans and "changed / unchanged" are printed: no key, password or token.

/// Public cross-signing keys and room-key backup version the server holds for this client's user.
async fn qa_server_view(config: &serde_json::Value, client: &matrix_sdk::Client) -> (String, String) {
    let (user, token) = (client.user_id().unwrap().to_string(), client.access_token().unwrap());
    let base = config["url"].as_str().unwrap().to_owned();
    let post = http(config)
        .post(format!("{base}_matrix/client/v3/keys/query"))
        .bearer_auth(&token)
        .header("content-type", "application/json")
        .body(serde_json::json!({"device_keys": {user.clone(): []}}).to_string());
    let keys: serde_json::Value = serde_json::from_str(&post.send().await.unwrap().text().await.unwrap()).unwrap();
    let part = |k: &str| keys[k][&user]["keys"].to_string();
    let version = http(config).get(format!("{base}_matrix/client/v3/room_keys/version")).bearer_auth(token).send().await.unwrap();
    let version: serde_json::Value = serde_json::from_str(&version.text().await.unwrap()).unwrap();
    (format!("{}|{}|{}", part("master_keys"), part("self_signing_keys"), part("user_signing_keys")), version["version"].to_string())
}

/// The account has identity, backup and recovery key on a first device; then every device and the recovery key are gone.
async fn qa_lost_everything(config: &serde_json::Value, name: &str, account: u64) -> AccountSession {
    let first = login(config, name, account).await;
    let client = first.client.as_ref().unwrap().clone();
    client.encryption().wait_for_e2ee_initialization_tasks().await;
    client.encryption().bootstrap_cross_signing(None).await.unwrap();
    drop(client.encryption().recovery().enable().await.unwrap());
    client.logout().await.unwrap();
    login(config, name, account + 1).await
}

fn qa_password(config: &serde_json::Value, name: &str) -> crate::verification::DevicePassword {
    crate::verification::DevicePassword::new(config[format!("{name}_password")].as_str().unwrap().into())
}

async fn qa_pending(session: &AccountSession) -> Box<crate::identity_reset::IdentityReset> {
    match session.start_identity_reset().await {
        Ok(ResetStart::Pending(reset)) => reset,
        _ => panic!("the server must ask for the password"),
    }
}

/// A TCP relay to the fixture that can be cut: open connections drop and the port refuses (= homeserver stopped / network gone).
async fn qa_relay(upstream: u16) -> (u16, tokio::sync::watch::Sender<bool>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (cut, rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        let mut stop = rx.clone();
        loop {
            tokio::select! {
                _ = stop.changed() => return,
                Ok((mut inbound, _)) = listener.accept() => {
                    let mut rx = rx.clone();
                    tokio::spawn(async move {
                        let Ok(mut out) = tokio::net::TcpStream::connect(("127.0.0.1", upstream)).await else { return };
                        tokio::select! { _ = rx.changed() => {}, _ = tokio::io::copy_bidirectional(&mut inbound, &mut out) => {} }
                    });
                }
            }
        }
    });
    (port, cut)
}

fn qa_upstream(config: &serde_json::Value) -> u16 {
    config["url"].as_str().unwrap().trim_end_matches('/').rsplit(':').next().unwrap().parse().unwrap()
}

fn qa_via_relay(config: &serde_json::Value, port: u16) -> serde_json::Value {
    let mut through = config.clone();
    through["url"] = format!("https://localhost:{port}/").into();
    through
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_identity_reset_qa_lost_everything_full_reset_and_bob_sees_it() {
    use matrix_sdk::encryption::recovery::RecoveryState;
    runtime().block_on(async {
        let config = fixture();
        let alice = qa_lost_everything(&config, "alice", 30).await;
        let client = alice.client.as_ref().unwrap().clone();
        let bob = login(&config, "bob", 40).await;
        let bob_client = bob.client.as_ref().unwrap().clone();
        bob_client.encryption().wait_for_e2ee_initialization_tasks().await;
        bob_client.encryption().bootstrap_cross_signing(None).await.unwrap();
        let a_id = client.user_id().unwrap().to_owned();
        let seen = bob_client.encryption().request_user_identity(&a_id).await.unwrap().expect("bob sees alice");
        seen.verify().await.unwrap();
        assert!(bob_client.encryption().request_user_identity(&a_id).await.unwrap().unwrap().is_verified(), "precondition: bob verified alice");

        let (keys_before, backup_before) = qa_server_view(&config, &client).await;
        assert!(!client.encryption().cross_signing_status().await.is_some_and(|s| s.has_master), "this device holds no identity: all lost");
        let key = qa_pending(&alice).await.confirm(Some(qa_password(&config, "alice"))).await.expect("reset by password");
        let (keys_after, backup_after) = qa_server_view(&config, &client).await;
        let (m, s) = (keys_before.split('|').collect::<Vec<_>>(), keys_after.split('|').collect::<Vec<_>>());
        println!("QA master changed={} self_signing changed={} user_signing changed={}", m[0] != s[0], m[1] != s[1], m[2] != s[2]);
        println!("QA backup version changed={} (before exists={})", backup_before != backup_after, backup_before != "null");
        assert!(m[0] != s[0] && m[1] != s[1] && m[2] != s[2], "all three keys are new");
        assert!(backup_after != "null" && backup_before != backup_after, "a new backup exists");
        assert!(client.encryption().backups().fetch_exists_on_server().await.unwrap());
        println!("QA recovery state enabled={} key shown len_ok={}", client.encryption().recovery().state() == RecoveryState::Enabled, key.expose().len() > 40);
        assert!(client.encryption().recovery().state() == RecoveryState::Enabled && key.expose().len() > 40);
        assert!(ir_complete(&client).await, "this device holds the new identity");
        let after = bob_client.encryption().request_user_identity(&a_id).await.unwrap().unwrap();
        println!("QA bob sees alice: verified={} verification_violation={}", after.is_verified(), after.has_verification_violation());
        assert!(!after.is_verified() && after.has_verification_violation(), "bob must be told the identity changed");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_identity_reset_qa_wrong_password_keeps_everything_then_the_right_one_works() {
    runtime().block_on(async {
        let config = fixture();
        let alice = qa_lost_everything(&config, "alice", 30).await;
        let client = alice.client.as_ref().unwrap().clone();
        let before = qa_server_view(&config, &client).await;
        let reset = qa_pending(&alice).await;
        for _ in 0..2 {
            let wrong = reset.confirm(Some(crate::verification::DevicePassword::new("not-the-password".into()))).await;
            println!("QA wrong password -> {:?}; server unchanged={}", wrong.as_ref().err(), qa_server_view(&config, &client).await == before);
            assert!(matches!(wrong, Err(IdentityResetError::WrongPassword)));
            assert!(qa_server_view(&config, &client).await == before, "nothing changed on the server");
        }
        reset.confirm(Some(qa_password(&config, "alice"))).await.expect("the right password after two wrong ones");
        assert!(qa_server_view(&config, &client).await != before);
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_identity_reset_qa_cancel_midway_keeps_the_identity_and_a_new_start_works() {
    runtime().block_on(async {
        let config = fixture();
        let alice = qa_lost_everything(&config, "alice", 30).await;
        let client = alice.client.as_ref().unwrap().clone();
        let before = qa_server_view(&config, &client).await;
        qa_pending(&alice).await.abandon().await;
        println!("QA cancel at the password step: server unchanged={}", qa_server_view(&config, &client).await == before);
        assert!(qa_server_view(&config, &client).await == before);
        // Dropped without an outcome (window closed, new start) must leave the server alone too.
        drop(qa_pending(&alice).await);
        assert!(qa_server_view(&config, &client).await == before);
        qa_pending(&alice).await.confirm(Some(qa_password(&config, "alice"))).await.expect("a new start after the cancel");
        assert!(qa_server_view(&config, &client).await != before);
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_identity_reset_qa_network_cut_keeps_the_identity_on_both_sides() {
    runtime().block_on(async {
        let config = fixture();
        let (port, cut) = qa_relay(qa_upstream(&config)).await;
        let through = qa_via_relay(&config, port);
        // A device that still has its secrets, behind the relay: the old private keys must survive the failure.
        let alice = login(&through, "alice", 30).await;
        let client = alice.client.as_ref().unwrap().clone();
        client.encryption().wait_for_e2ee_initialization_tasks().await;
        client.encryption().bootstrap_cross_signing(None).await.unwrap();
        drop(client.encryption().recovery().enable().await.unwrap());
        let before = ir_state(&client).await;
        let direct = http(&config).get(format!("{}_matrix/client/v3/account/whoami", config["url"].as_str().unwrap())).bearer_auth(client.access_token().unwrap()).send().await.unwrap();
        assert!(direct.status().is_success(), "the server itself stays up");
        let server_before = qa_server_view(&config, &client).await;

        let reset = qa_pending(&alice).await;
        cut.send(true).unwrap();
        let result = reset.confirm(Some(qa_password(&config, "alice"))).await;
        println!("QA network cut during confirm -> {:?}", result.as_ref().err());
        assert!(matches!(result, Err(IdentityResetError::Transport | IdentityResetError::Deadline)), "an error the UI can show: {:?}", result.as_ref().err());
        // The relay is dead: the server is asked directly with the same token.
        assert!(qa_server_view(&config, &client).await == server_before, "server: same identity and backup");
        let secrets = serde_json::to_string(&client.encryption().export_secrets_bundle().await.unwrap().cross_signing).unwrap();
        println!("QA after network error: server unchanged=true device private keys unchanged={}", secrets == before.0);
        assert!(secrets == before.0, "the old private keys are back on the device");
    });
}

#[test]
#[ignore = "requires disposable Synapse; needs the external test harness (not in this repo)"]
fn disposable_identity_reset_qa_network_down_before_the_start_is_an_error_not_a_change() {
    runtime().block_on(async {
        let config = fixture();
        let (port, cut) = qa_relay(qa_upstream(&config)).await;
        let through = qa_via_relay(&config, port);
        let alice = qa_lost_everything(&through, "alice", 30).await;
        let client = alice.client.as_ref().unwrap().clone();
        let before = qa_server_view(&through, &client).await;
        cut.send(true).unwrap();
        let started = alice.start_identity_reset().await;
        println!("QA network down before start -> {:?}", started.as_ref().err());
        assert!(matches!(started, Err(IdentityResetError::Transport | IdentityResetError::Deadline)));
        assert!(qa_server_view(&config, &client).await == before);
    });
}
