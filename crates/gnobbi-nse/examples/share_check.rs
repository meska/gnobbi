//! Test fixture (host only) for the share extension spike, two synthetic accounts on a TEST homeserver.
//! `seed <out> <homeserver> <userA> <passA> <userB> <passB> <store_pass>`: A = the extension's account (store in `<out>/accounts/1/account-1`,
//!   tag `1:1:accounts/1`), B = the second client (store + session in `<out>/b`); B creates an ENCRYPTED room and A joins. Prints {room}.
//! `verify <out> <room> <event|-> <sha256-hex of the file sent> [store_pass]`: B syncs, reads the event (must be a decrypted m.image with an
//!   encrypted file), downloads and decrypts the file and compares its SHA-256. Prints true/false lines, never content.
//! `leave <out> <room>`: both accounts leave and forget the room.
use matrix_sdk::{
    Client,
    authentication::matrix::MatrixSession,
    config::SyncSettings,
    media::{MediaFormat, MediaRequestParameters},
    ruma::{
        EventId, RoomId,
        api::client::room::create_room::v3::Request as Create,
        events::{
            InitialStateEvent,
            room::{encryption::RoomEncryptionEventContent, MediaSource},
        },
        serde::Raw,
    },
};
use matrix_sdk_store_encryption::StoreCipher;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, time::Duration};

async fn login(dir: &PathBuf, hs: &str, user: &str, pw: &str, store_pass: &str) -> Client {
    std::fs::create_dir_all(dir).unwrap();
    let c = Client::builder().homeserver_url(hs).sqlite_store(dir, Some(store_pass)).build().await.unwrap();
    c.matrix_auth().login_username(user, pw).initial_device_display_name("gnobbi-share-test").await.unwrap();
    let session = c.matrix_auth().session().unwrap();
    let cipher = StoreCipher::new().unwrap();
    let payload = cipher.encrypt_value(&json!({"account": 1, "value": {"homeserver": hs, "session": session}})).unwrap();
    let record = json!({"version": 1, "cipher": cipher.export(store_pass).unwrap(), "payload": payload});
    std::fs::write(dir.join("session.sealed"), serde_json::to_vec(&record).unwrap()).unwrap();
    std::fs::write(dir.join("session.plain.json"), serde_json::to_vec(&json!({"hs": hs, "session": session})).unwrap()).unwrap();
    c
}

async fn sync(c: &Client) {
    c.sync_once(SyncSettings::new().timeout(Duration::from_millis(500))).await.unwrap();
}

async fn restore(dir: &PathBuf, store_pass: &str) -> Client {
    let v: Value = serde_json::from_slice(&std::fs::read(dir.join("session.plain.json")).unwrap()).unwrap();
    let c = Client::builder().homeserver_url(v["hs"].as_str().unwrap()).sqlite_store(dir, Some(store_pass)).build().await.unwrap();
    c.restore_session(serde_json::from_value::<MatrixSession>(v["session"].clone()).unwrap()).await.unwrap();
    c
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let out = PathBuf::from(&a[2]);
    match a[1].as_str() {
        "seed" => {
            let ca = login(&out.join("accounts/1/account-1"), &a[3], &a[4], &a[5], &a[8]).await;
            let cb = login(&out.join("b"), &a[3], &a[6], &a[7], &a[8]).await;
            sync(&ca).await;
            sync(&cb).await;
            let mut req = Create::new();
            req.name = Some("gnobbi-test-share-ios".into());
            req.invite = vec![ca.user_id().unwrap().to_owned()];
            req.initial_state = vec![Raw::new(&InitialStateEvent::with_empty_state_key(RoomEncryptionEventContent::with_recommended_defaults())).unwrap().cast_unchecked()];
            let room = cb.create_room(req).await.unwrap().room_id().to_owned();
            sync(&ca).await;
            ca.get_room(&room).expect("invite").join().await.unwrap();
            sync(&ca).await;
            sync(&cb).await;
            sync(&cb).await;
            println!("{}", json!({"room": room}));
        }
        "verify" => {
            let (room, sha) = (RoomId::parse(&a[3]).unwrap(), a[5].to_lowercase());
            let cb = restore(&out.join("b"), a.get(6).map_or("p", String::as_str)).await;
            sync(&cb).await;
            sync(&cb).await;
            let room = cb.get_room(&room).expect("room");
            // `-` = the newest event of the room (the extension does not report the event id).
            let event = if a[4] == "-" {
                let page = room.messages(matrix_sdk::room::MessagesOptions::backward()).await.expect("messages");
                page.chunk.first().and_then(|e| e.event_id()).expect("no events").to_owned()
            } else {
                EventId::parse(&a[4]).unwrap()
            };
            let ev = room.event(&event, None).await.expect("event");
            let raw: Value = serde_json::from_str(ev.raw().json().get()).unwrap();
            println!("decrypted={}", raw["type"] == "m.room.message");
            let content = &raw["content"];
            println!("msgtype_image={} file_encrypted={}", content["msgtype"] == "m.image", content["file"]["key"].is_object());
            println!("caption={}", content["filename"].is_string() && content["body"] != content["filename"]);
            let src = MediaSource::Encrypted(Box::new(serde_json::from_value(content["file"].clone()).unwrap()));
            let bytes = cb.media().get_media_content(&MediaRequestParameters { source: src, format: MediaFormat::File }, false).await.expect("media");
            println!("sha_match={} len={}", format!("{:x}", Sha256::digest(&bytes)) == sha, bytes.len());
        }
        "leave" => {
            let room = RoomId::parse(&a[3]).unwrap();
            for d in ["b", "accounts/1/account-1"] {
                let c = restore(&out.join(d), a.get(4).map_or("p", String::as_str)).await;
                sync(&c).await;
                if let Some(r) = c.get_room(&room) {
                    r.leave().await.unwrap();
                    r.forget().await.unwrap();
                }
            }
        }
        "hold" => {
            // hold <out> <holder> <secs> [store_pass]: takes the crypto-store lock like another process would (the app's holder is "main").
            let dir = out.join("accounts/1/account-1");
            let (holder, secs) = (a[3].clone(), a[4].parse().unwrap());
            let pass = a.get(5).cloned().unwrap_or_else(|| "p".into());
            // its own runtime: not inside this one
            println!("{:?}", std::thread::spawn(move || gnobbi_nse::hold_lock(&dir, &pass, &holder, secs)).join().unwrap());
        }
        _ => panic!("seed|verify|leave|hold"),
    }
}
