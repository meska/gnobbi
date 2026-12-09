use crate::identity_reset::{ResetAuth, ResetError, ResetStart};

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
        assert!(matches!(wrong, Err(ResetError::WrongPassword)));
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
