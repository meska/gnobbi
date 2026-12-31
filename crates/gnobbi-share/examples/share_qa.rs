//! Test fixture (host only) for the share extension on a TEST homeserver: two synthetic accounts A and B, each with two devices.
//! `seed <out> <homeserver> <userA> <passA> <userB> <passB> <store_pass>`: the extension's devices are `<out>/accounts/1/account-1` (A, tag
//!   `1:1:accounts/1`) and `<out>/accounts/2/account-2` (B, tag `2:2:accounts/2`); the checking devices are `<out>/va` and `<out>/vb`. Four ENCRYPTED rooms
//!   (`m.federate: false`): `...-1` and `...-alpha` made by B (A's extension joins), `...-2` and `...-beta` made by A (B's extension joins). Writes
//!   `<out>/share-index.json` the way the app does (`gnobbi_share::write_index`, invented timestamps) and prints the room ids as JSON.
//! `verify <out> <1|2> <room> <sha256-hex> [store_pass]`: the checking device of the OTHER account (1 = B reads, 2 = A reads) reads the newest event
//!   of the room, downloads and decrypts its file and compares the SHA-256. Prints true/false lines, never content.
//! `leave <out> <store_pass>`: every device of both accounts leaves and forgets all `gnobbi-test-share-ios*` rooms.
use gnobbi_share::{IndexAccount, write_index};
use matrix_domain::{AccountId, RoomId as DomainRoomId, RoomScope};
use matrix_engine::{RoomInfo, RoomSummary};
use matrix_sdk::{
    Client,
    authentication::matrix::MatrixSession,
    config::SyncSettings,
    media::{MediaFormat, MediaRequestParameters},
    ruma::{
        RoomId,
        api::client::room::create_room::v3::Request as Create,
        events::{InitialStateEvent, room::{MediaSource, encryption::RoomEncryptionEventContent}},
        serde::Raw,
    },
};
use matrix_sdk_store_encryption::StoreCipher;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::{Path, PathBuf}, time::Duration};

async fn login(dir: &Path, hs: &str, user: &str, pw: &str, store_pass: &str) -> Client {
    std::fs::create_dir_all(dir).unwrap();
    let c = Client::builder().homeserver_url(hs).sqlite_store(dir, Some(store_pass)).build().await.unwrap();
    c.matrix_auth().login_username(user, pw).initial_device_display_name("gnobbi-share-test").await.unwrap();
    let session = c.matrix_auth().session().unwrap();
    let cipher = StoreCipher::new().unwrap();
    let payload = cipher.encrypt_value(&json!({"account": 1, "value": {"homeserver": hs, "session": session}})).unwrap();
    std::fs::write(dir.join("session.sealed"), serde_json::to_vec(&json!({"version": 1, "cipher": cipher.export(store_pass).unwrap(), "payload": payload})).unwrap()).unwrap();
    std::fs::write(dir.join("session.plain.json"), serde_json::to_vec(&json!({"hs": hs, "session": session})).unwrap()).unwrap();
    c
}

async fn restore(dir: &Path, store_pass: &str) -> Client {
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join("session.plain.json")).unwrap()).unwrap();
    let c = Client::builder().homeserver_url(v["hs"].as_str().unwrap()).sqlite_store(dir, Some(store_pass)).build().await.unwrap();
    c.restore_session(serde_json::from_value::<MatrixSession>(v["session"].clone()).unwrap()).await.unwrap();
    c
}

async fn sync(c: &Client) {
    c.sync_once(SyncSettings::new().timeout(Duration::from_millis(500))).await.unwrap();
}

async fn make(creator: &Client, other: &Client, name: &str) -> String {
    let mut req = Create::new();
    req.name = Some(name.into());
    req.invite = vec![other.user_id().unwrap().to_owned()];
    req.creation_content = Some(Raw::new(&json!({"m.federate": false})).unwrap().cast_unchecked());
    req.initial_state = vec![Raw::new(&InitialStateEvent::with_empty_state_key(RoomEncryptionEventContent::with_recommended_defaults())).unwrap().cast_unchecked()];
    let room = creator.create_room(req).await.unwrap().room_id().to_owned();
    sync(other).await;
    other.get_room(&room).expect("invite").join().await.unwrap();
    room.to_string()
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let out = PathBuf::from(&a[2]);
    match a[1].as_str() {
        "seed" => {
            let sp = &a[8];
            let (ea, eb) = (login(&out.join("accounts/1/account-1"), &a[3], &a[4], &a[5], sp).await, login(&out.join("accounts/2/account-2"), &a[3], &a[6], &a[7], sp).await);
            let (va, vb) = (login(&out.join("va"), &a[3], &a[4], &a[5], sp).await, login(&out.join("vb"), &a[3], &a[6], &a[7], sp).await);
            for c in [&ea, &eb, &va, &vb] { sync(c).await; }
            let r1 = make(&vb, &ea, "gnobbi-test-share-ios-1").await;
            let ra = make(&vb, &ea, "gnobbi-test-share-ios-alpha").await;
            let r2 = make(&va, &eb, "gnobbi-test-share-ios-2").await;
            let rb = make(&va, &eb, "gnobbi-test-share-ios-beta").await;
            for c in [&ea, &eb, &va, &vb] { sync(c).await; }
            let sum = |id: &str, name: &str, ts: u64| RoomSummary { scope: RoomScope { account_id: AccountId::new(1), room_id: DomainRoomId::new(id) }, name: name.into(), unread: 0, info: RoomInfo { last_event_ts: Some(ts), ..Default::default() } };
            let (ra_rooms, rb_rooms) = ([sum(&r1, "gnobbi-test-share-ios-1", 3000), sum(&ra, "gnobbi-test-share-ios-alpha", 1000)], [sum(&r2, "gnobbi-test-share-ios-2", 4000), sum(&rb, "gnobbi-test-share-ios-beta", 2000)]);
            write_index(&out, &[IndexAccount { tag: "1:1:accounts/1", label: "@gnobbi-test-a", rooms: &ra_rooms, loaded: true, secret: Some(sp), avatar: None }, IndexAccount { tag: "2:2:accounts/2", label: "@gnobbi-test-b", rooms: &rb_rooms, loaded: true, secret: Some(sp), avatar: None }], true, &Default::default()).unwrap();
            println!("{}", json!({"r1": r1, "alpha": ra, "r2": r2, "beta": rb}));
        }
        "verify" => {
            let (who, room, sha) = (&a[3], RoomId::parse(&a[4]).unwrap(), a[5].to_lowercase());
            let c = restore(&out.join(if who == "1" { "vb" } else { "va" }), a.get(6).map_or("p", String::as_str)).await;
            sync(&c).await;
            sync(&c).await;
            let room = c.get_room(&room).expect("room");
            let page = room.messages(matrix_sdk::room::MessagesOptions::backward()).await.expect("messages");
            let ev = room.event(page.chunk.first().and_then(|e| e.event_id()).expect("no events"), None).await.expect("event");
            let raw: Value = serde_json::from_str(ev.raw().json().get()).unwrap();
            let content = &raw["content"];
            println!("decrypted={} msgtype={} sender={}", raw["type"] == "m.room.message", content["msgtype"].as_str().unwrap_or("?"), raw["sender"].as_str().unwrap_or("?"));
            println!("file_encrypted={} caption={}", content["file"]["key"].is_object(), content["filename"].is_string() && content["body"] != content["filename"]);
            let src = MediaSource::Encrypted(Box::new(serde_json::from_value(content["file"].clone()).unwrap()));
            let bytes = c.media().get_media_content(&MediaRequestParameters { source: src, format: MediaFormat::File }, false).await.expect("media");
            println!("sha_match={} len={}", format!("{:x}", Sha256::digest(&bytes)) == sha, bytes.len());
        }
        "leave" => {
            let sp = a.get(3).map_or("p", String::as_str);
            for d in ["va", "vb", "accounts/1/account-1", "accounts/2/account-2"] {
                let c = restore(&out.join(d), sp).await;
                sync(&c).await;
                for r in c.joined_rooms() {
                    if r.name().is_some_and(|n| n.starts_with("gnobbi-test-share-ios")) {
                        r.leave().await.unwrap();
                        r.forget().await.unwrap();
                    }
                }
            }
        }
        _ => panic!("seed|verify|leave"),
    }
}
