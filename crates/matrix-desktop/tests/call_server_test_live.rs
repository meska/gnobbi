//! The call test of Settings against a disposable MatrixRTC server, signed in as one of its users.
//!
//! CALL_CREDS=<creds.json> [CALL_EXPECT=Sticky] \
//!   cargo test -p matrix-desktop --features calls --test call_server_test_live -- --ignored --nocapture

// The SDK sync future is deeper than the default limit.
#![recursion_limit = "256"]

use matrix_desktop::{call, call_test};
use matrix_engine::sdk::Client;

#[tokio::test]
#[ignore = "needs a MatrixRTC server"]
async fn call_server_test_live() {
    call::install_crypto_provider();
    tracing_subscriber::fmt()
        .with_env_filter("matrix_engine=info,matrix_call=info,matrix_desktop=info")
        .init();
    let creds = std::fs::read_to_string(std::env::var("CALL_CREDS").expect("CALL_CREDS")).unwrap();
    let creds: serde_json::Value = serde_json::from_str(&creds).unwrap();
    let client = Client::builder()
        .homeserver_url(creds["homeserver_url"].as_str().unwrap())
        .disable_well_known_lookup(true)
        .build()
        .await
        .unwrap();
    let password = creds["users"]["alice"]["password"].as_str().unwrap();
    client
        .matrix_auth()
        .login_username("alice", password)
        .send()
        .await
        .unwrap();
    client.sync_once(Default::default()).await.unwrap();

    let result = call_test::run(client.clone()).await;
    let shown = format!("{result:?}");
    println!("call test: {shown}");
    client.matrix_auth().logout().await.unwrap();
    let want =
        std::env::var("CALL_EXPECT").map_or_else(|_| "Ok(())".to_owned(), |f| format!("Err({f})"));
    assert_eq!(shown, want);
}
