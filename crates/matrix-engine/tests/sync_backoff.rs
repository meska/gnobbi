//! A sliding sync the server keeps refusing with a 400 is re-sent with a growing, capped delay.
//! Real clock (the SDK's offline check times out on a paused one), about two minutes.
//! Run: the ct script 'cargo test --locked -p matrix-engine --features sdk --test sync_backoff -- --nocapture'
#[path = "support/fake_homeserver.rs"]
mod fake_homeserver;

use fake_homeserver::Fake;
use matrix_engine::sdk::{
    Client,
    sliding_sync::{Version, VersionBuilder},
};
use matrix_engine::sdk_ui::sync_service::SyncService;
use std::time::Duration;

/// Times of the encryption sync requests whose log line contains `what`.
fn times(fake: &Fake, what: &str) -> Vec<f64> {
    fake.log()
        .iter()
        .filter(|(_, l)| l.contains(what))
        .map(|(at, _)| at.as_secs_f64())
        .collect()
}

async fn wait_for(fake: &Fake, what: &str, count: usize) -> Vec<f64> {
    tokio::time::timeout(Duration::from_secs(150), async {
        while times(fake, what).len() < count {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{count} x {what} not seen: {:?}", times(fake, what)));
    times(fake, what)
}

#[tokio::test(flavor = "current_thread")]
async fn a_repeated_400_backs_off_up_to_a_cap_and_resets_on_success() {
    let fake = Fake::start().await;
    let client = Client::builder()
        .homeserver_url(&fake.url)
        .sliding_sync_version_builder(VersionBuilder::None)
        .build()
        .await
        .unwrap();
    client
        .matrix_auth()
        .login_username("@a:fake.test", "x")
        .send()
        .await
        .unwrap();
    client.set_sliding_sync_version(Version::Unstable);
    fake.reject_encryption(Some("M_UNKNOWN"));
    let service = SyncService::builder(client)
        .with_offline_mode()
        .build()
        .await
        .unwrap();
    service.start().await;

    // The room list keeps succeeding meanwhile: that must not reset the encryption sync's delay.
    let refused = wait_for(&fake, "rejected M_UNKNOWN", 8).await;
    let gaps: Vec<f64> = refused.windows(2).map(|w| w[1] - w[0]).collect();
    println!("gaps while refused: {gaps:.2?}");
    for (gap, want) in gaps.iter().zip([1.0, 2.0, 4.0, 8.0, 16.0, 30.0, 30.0]) {
        assert!((want..want + 1.5).contains(gap), "want {want} s: {gaps:.2?}");
    }

    fake.reject_encryption(None);
    wait_for(&fake, "encryption accepted", 2).await;
    fake.reject_encryption(Some("M_UNKNOWN"));
    let again = wait_for(&fake, "rejected M_UNKNOWN", 10).await;
    let gap = again[9] - again[8];
    println!("gap after a success: {gap:.2}");
    assert!((1.0..2.5).contains(&gap), "not reset: {gap:.2}");

    // An expired `pos` is a 400 too, and stays immediate.
    fake.reject_encryption(Some("M_UNKNOWN_POS"));
    let expired = wait_for(&fake, "rejected M_UNKNOWN_POS", 4).await;
    assert!(expired[3] - expired[0] < 2.0, "{expired:.2?}");
    service.stop().await;
}
