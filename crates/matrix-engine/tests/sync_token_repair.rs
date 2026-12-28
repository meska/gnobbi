//! A crypto store whose `next_batch_token` is a classic `/sync` token (written by the classic sync of
//! older builds) must heal itself when sliding sync uses it as `to_device.since`: same session, same
//! keys, pending to-device messages still delivered.
//! Run: the ct script 'cargo test --locked -p matrix-engine --features sdk --test sync_token_repair'
//! Live (ignored): a disposable Synapse with users alice and bob, password `pw`, at
//! `GNOBBI_SYNAPSE_URL`; add `-- --include-ignored`.
#![recursion_limit = "512"]
#[path = "support/fake_homeserver.rs"]
mod fake_homeserver;

use fake_homeserver::Fake;
use futures_util::StreamExt;
use matrix_engine::sdk::{
    Client,
    config::SyncSettings,
    ruma::{
        api::client::{room::create_room, sync::sync_events::msc4186 as http},
        assign,
        events::{InitialStateEvent, room::{encryption::RoomEncryptionEventContent, message::RoomMessageEventContent}},
    },
    sliding_sync::{Version, VersionBuilder},
};
use std::{path::{Path, PathBuf}, time::Duration};

async fn client(url: &str, store: Option<&Path>) -> Client {
    let mut builder = Client::builder().homeserver_url(url).sliding_sync_version_builder(VersionBuilder::None);
    if let Some(store) = store {
        builder = builder.sqlite_store(store, None);
    }
    builder.build().await.unwrap()
}

fn store_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gnobbi-token-repair-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One classic `/sync`: what stores the `s…` token in the crypto store.
async fn classic_sync(client: &Client) {
    client.sync_once(SyncSettings::new().timeout(Duration::ZERO)).await.unwrap();
}

/// One pass of the sliding sync for to-device and E2EE: the `sync()` stream as in the app
/// (`EncryptionSyncService`), or a single `sync_once()` as in the iOS extension.
async fn encryption_sync(client: &Client, stream: bool) -> Result<(), matrix_engine::sdk::Error> {
    client.set_sliding_sync_version(Version::Unstable);
    let sync = client
        .sliding_sync("encryption")?
        .with_to_device_extension(assign!(http::request::ToDevice::default(), { enabled: true }))
        .with_e2ee_extension(assign!(http::request::E2EE::default(), { enabled: true }))
        .poll_timeout(Duration::ZERO)
        .build()
        .await?;
    if stream {
        std::pin::pin!(sync.sync()).next().await.expect("the stream ended")?;
    } else {
        sync.sync_once().await?;
    }
    Ok(())
}

const OLD_WORDING: &str = "1 validation error for SlidingSyncBody\nextensions -> to_device -> since\n  Value error, 'extensions.to_device.since' is invalid (should look like an int)";
/// Synapse releases that condense pydantic errors (seen on 1.167.1).
const NEW_WORDING: &str = "'extensions.to_device.since' is invalid (should look like an int)";

async fn heals_on_fake(message: &'static str, stream: bool) {
    let name = format!("{stream}-{}", message.len());
    let fake = Fake::start().await;
    fake.refuse_classic_token(message);
    let store = store_dir(&name);
    let alice = client(&fake.url, Some(&store)).await;
    alice.matrix_auth().login_username("@a:fake.test", "x").send().await.unwrap();
    classic_sync(&alice).await;
    encryption_sync(&alice, stream).await.expect(&name);
    encryption_sync(&alice, stream).await.expect(&name);
    assert_eq!(fake.count("sliding -> 400"), 1, "{name}: {:?}", fake.log());
    let _ = std::fs::remove_dir_all(store);
}

#[tokio::test]
async fn app_heals_with_the_old_wording() {
    heals_on_fake(OLD_WORDING, true).await;
}

#[tokio::test]
async fn app_heals_with_the_new_wording() {
    heals_on_fake(NEW_WORDING, true).await;
}

#[tokio::test]
async fn a_single_pass_heals_too() {
    heals_on_fake(NEW_WORDING, false).await;
}

#[tokio::test]
#[ignore = "needs a disposable Synapse (GNOBBI_SYNAPSE_URL)"]
async fn a_ruined_store_heals_on_synapse_without_losing_keys_or_messages() {
    let url = std::env::var("GNOBBI_SYNAPSE_URL").expect("GNOBBI_SYNAPSE_URL");
    let store = store_dir("live");
    let alice = client(&url, Some(&store)).await;
    alice.matrix_auth().login_username("alice", "pw").send().await.unwrap();
    let bob = client(&url, None).await;
    bob.matrix_auth().login_username("bob", "pw").send().await.unwrap();
    classic_sync(&alice).await;
    classic_sync(&bob).await;

    let request = assign!(create_room::v3::Request::new(), {
        invite: vec![bob.user_id().unwrap().to_owned()],
        initial_state: vec![InitialStateEvent::with_empty_state_key(RoomEncryptionEventContent::with_recommended_defaults()).to_raw_any()],
    });
    let room = alice.create_room(request).await.unwrap().room_id().to_owned();
    classic_sync(&bob).await;
    bob.join_room_by_id(&room).await.unwrap();
    classic_sync(&bob).await;
    classic_sync(&alice).await;
    let before = alice.get_room(&room).unwrap().send(RoomMessageEventContent::text_plain("before")).await.unwrap().response.event_id;
    // Last classic sync of the old build: the crypto store now holds its `s…` token.
    classic_sync(&alice).await;
    let session = alice.matrix_auth().session().unwrap();
    let identity = alice.encryption().ed25519_key().await.unwrap();
    drop(alice);

    // Sent while alice is away: its room key waits in her to-device inbox.
    classic_sync(&bob).await;
    let after = bob.get_room(&room).unwrap().send(RoomMessageEventContent::text_plain("after")).await.unwrap().response.event_id;

    let alice = client(&url, Some(&store)).await;
    alice.restore_session(session).await.unwrap();
    encryption_sync(&alice, true).await.expect("sliding sync must heal the store");
    encryption_sync(&alice, false).await.expect("and stay healed");

    assert_eq!(alice.encryption().ed25519_key().await.unwrap(), identity, "same device keys");
    for (id, body) in [(&before, "before"), (&after, "after")] {
        let event = alice.get_room(&room).unwrap().event(id, None).await.unwrap();
        let json = event.raw().json().get();
        assert!(json.contains(&format!(r#""body":"{body}""#)), "{body} not decrypted: {json}");
    }
    // The classic sync, which never reads that token, still works.
    classic_sync(&alice).await;
    let _ = std::fs::remove_dir_all(store);
}
