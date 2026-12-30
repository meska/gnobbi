//! `call_blocker` against a fake homeserver: what `/versions` declares decides whether the transports are asked for.
use super::call_blocker;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// `call_blocker` on a server that declares `features` and answers the transports with `status`; also how often they were asked.
async fn ask(features: &[&str], status: &'static str) -> (Result<Option<&'static str>, matrix_sdk::HttpError>, usize) {
    ask_after(None, features, status).await
}

/// [`ask`] on a client that already cached what the server declared before (`cached`).
async fn ask_after(cached: Option<&[&str]>, features: &[&str], status: &'static str) -> (Result<Option<&'static str>, matrix_sdk::HttpError>, usize) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let body = |features: &[&str]| {
        let flags: serde_json::Map<_, _> = features.iter().map(|f| ((*f).to_owned(), true.into())).collect();
        serde_json::json!({ "versions": ["v1.11"], "unstable_features": flags }).to_string()
    };
    let declared = Arc::new(Mutex::new(body(cached.unwrap_or(features))));
    let versions = declared.clone();
    let asked = Arc::new(Mutex::new(0));
    let count = asked.clone();
    let server = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let read = stream.read(&mut request).await.unwrap_or(0);
            let served;
            let (status, body) = if String::from_utf8_lossy(&request[..read]).contains("/rtc/transports") {
                *count.lock().unwrap() += 1;
                (status, r#"{"errcode":"M_UNRECOGNIZED","error":"no"}"#)
            } else {
                served = versions.lock().unwrap().clone();
                ("200 OK", served.as_str())
            };
            let reply = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    let client = matrix_sdk::Client::builder()
        .homeserver_url(format!("http://{address}"))
        .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
        .request_config(matrix_sdk::config::RequestConfig::new().retry_limit(0))
        .build()
        .await
        .unwrap();
    let session: matrix_sdk::authentication::matrix::MatrixSession =
        serde_json::from_value(serde_json::json!({
            "user_id": "@a:fixture.invalid", "device_id": "DEVICE", "access_token": "fixture"
        }))
        .unwrap();
    client.restore_session(session).await.unwrap();
    if cached.is_some() {
        client.unstable_features().await.unwrap();
        *declared.lock().unwrap() = body(features);
    }
    let answer = call_blocker(&client).await;
    server.abort();
    let asked = *asked.lock().unwrap();
    (answer, asked)
}

const STICKY: &str = "org.matrix.msc4354";
const DELAYED: &str = "org.matrix.msc4140";

#[tokio::test]
async fn transports_are_asked_for_only_when_the_server_declares_them() {
    let (answer, asked) = ask(&[STICKY, DELAYED], "500 Internal Server Error").await;
    assert!(matches!(answer, Ok(Some(_))), "{answer:?}");
    assert_eq!(asked, 0);
    let (answer, asked) = ask(&[STICKY, DELAYED, "org.matrix.msc4143"], "404 Not Found").await;
    assert!(matches!(answer, Ok(Some(_))), "{answer:?}");
    assert_eq!(asked, 1);
    let (answer, asked) = ask(
        &[STICKY, DELAYED, "org.matrix.msc4143"],
        "500 Internal Server Error",
    )
    .await;
    assert!(answer.is_err(), "{answer:?}");
    assert!(asked > 0);
}

/// The server turned the features on after this client cached `/versions` without them.
#[tokio::test]
async fn a_stale_versions_cache_does_not_hide_calls() {
    let (answer, asked) = ask_after(Some(&[DELAYED]), &[STICKY, DELAYED, "org.matrix.msc4143"], "404 Not Found").await;
    assert_eq!(asked, 1, "the transports were not asked: {answer:?}");
    // Also when only the flag behind the transports is missing from the cache.
    let (answer, asked) = ask_after(Some(&[STICKY, DELAYED]), &[STICKY, DELAYED, "org.matrix.msc4143"], "404 Not Found").await;
    assert_eq!(asked, 1, "the transports were not asked: {answer:?}");
}

#[test]
fn small_rooms_ring_and_large_ones_are_only_told() {
    let others = [matrix_sdk::ruma::owned_user_id!("@b:x")];
    let small = super::ring_content(super::RING_MAX_MEMBERS, &others);
    assert_eq!(small["notification_type"], "ring");
    assert_eq!(
        small["m.mentions"],
        serde_json::json!({ "user_ids": ["@b:x"] })
    );
    let large = super::ring_content(super::RING_MAX_MEMBERS + 1, &others);
    assert_eq!(large["notification_type"], "notification");
    assert_eq!(large["m.mentions"], serde_json::json!({ "room": true }));
}

/// A fake homeserver for one room: `/sync` (sliding) hands out `syncs` in order, the rest is what a
/// call asks before it starts.
mod fake {
    use matrix_sdk::{Client, Room};
    use serde_json::{Value, json};
    use std::io::{BufRead, Read, Write};
    use std::sync::{Arc, Mutex};

    pub const ROOM: &str = "!r:x";

    pub struct Server {
        pub client: Client,
        syncs: Arc<Mutex<Vec<Value>>>,
        sync: matrix_sdk::SlidingSync,
    }

    fn member(user: &str) -> Value {
        json!({"type": "m.room.member", "state_key": user, "sender": user, "event_id": format!("$m{user}"),
            "origin_server_ts": 1, "content": {"membership": "join"}})
    }

    fn now() -> u64 {
        u64::from(matrix_sdk::ruma::MilliSecondsSinceUnixEpoch::now().0)
    }

    /// The sticky join (or leave) of `user`, one device each.
    pub fn membership(user: &str, joined: bool) -> Value {
        let id = format!("m{user}");
        let ts = now() + u64::from(!joined);
        let content = json!({"slot_id": super::super::super::wire::SLOT_ID, "member": {"id": id, "membership": if joined { "join" } else { "leave" }},
            "msc4354_sticky_key": id});
        json!({"type": super::super::super::wire::MEMBER_TYPE, "sender": user, "event_id": format!("$c{user}{ts}"),
            "origin_server_ts": ts, "msc4354_sticky": {"duration_ms": 3_600_000}, "content": content})
    }

    pub fn ring(user: &str, event: &str) -> Value {
        let ts = now();
        json!({"type": super::super::RING_TYPE, "sender": user, "event_id": event, "origin_server_ts": ts,
            "content": {"sender_ts": ts, "lifetime": 30_000, "notification_type": "ring", "m.mentions": {"user_ids": ["@me:x"]}}})
    }

    pub fn decline(user: &str, ring: &str) -> Value {
        json!({"type": super::super::DECLINE_TYPE, "sender": user, "event_id": format!("$d{user}"), "origin_server_ts": now(),
            "content": {"m.relates_to": {"rel_type": "m.reference", "event_id": ring}}})
    }

    /// What the room is like at the start.
    #[derive(Default)]
    pub struct Setup {
        pub joined: Option<u64>,
        pub direct: bool,
        pub muted: bool,
        pub power: Value,
    }

    impl Server {
        pub async fn new(setup: Setup) -> (Self, Room) {
            let users = ["@me:x", "@a:x", "@b:x"];
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let syncs = Arc::new(Mutex::new(Vec::<Value>::new()));
            let queue = syncs.clone();
            std::thread::spawn(move || {
                for mut stream in listener.incoming().map_while(Result::ok) {
                    let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                    let (mut first, mut line, mut length) = (String::new(), String::new(), 0);
                    reader.read_line(&mut first).unwrap();
                    while reader.read_line(&mut line).unwrap() > 2 {
                        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                            length = v.trim().parse().unwrap();
                        }
                        line.clear();
                    }
                    reader.read_exact(&mut vec![0; length]).unwrap();
                    let (status, body) = if first.contains("/sync") {
                        let mut queue = queue.lock().unwrap();
                        (
                            "200 OK",
                            if queue.is_empty() {
                                json!({"pos": "0"})
                            } else {
                                queue.remove(0)
                            },
                        )
                    } else if first.contains("/versions") {
                        (
                            "200 OK",
                            json!({"versions": ["v1.11"], "unstable_features": {"org.matrix.msc4354": true, "org.matrix.msc4143": true}}),
                        )
                    } else if first.contains("/rtc/transports") {
                        (
                            "200 OK",
                            json!({"rtc_transports": [{"type": "m.livekit", "url": "wss://sfu.x", "livekit_service_url": "http://sfu.x"}]}),
                        )
                    } else if first.contains("/members") {
                        (
                            "200 OK",
                            json!({"chunk": users.map(|u| { let mut m = member(u); m["room_id"] = ROOM.into(); m })}),
                        )
                    } else {
                        (
                            "404 Not Found",
                            json!({"errcode": "M_NOT_FOUND", "error": "no"}),
                        )
                    };
                    let body = body.to_string();
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            let client = Client::builder()
                .homeserver_url(url)
                .sliding_sync_version_builder(matrix_sdk::sliding_sync::VersionBuilder::None)
                .request_config(matrix_sdk::config::RequestConfig::new().retry_limit(0))
                .build()
                .await
                .unwrap();
            let session: matrix_sdk::authentication::matrix::MatrixSession =
                serde_json::from_value(
                    json!({"user_id": "@me:x", "device_id": "DEVICE", "access_token": "t"}),
                )
                .unwrap();
            client.restore_session(session).await.unwrap();
            client.set_sliding_sync_version(matrix_sdk::sliding_sync::Version::Unstable);
            // The SDK reads the rooms of an answer only when a list asked for them.
            let list = matrix_sdk::SlidingSyncList::builder("all");
            let sync = client
                .sliding_sync("t")
                .unwrap()
                .add_list(list)
                .build()
                .await
                .unwrap();
            let mut state: Vec<Value> = users.map(member).to_vec();
            state.push(json!({"type": "m.room.create", "state_key": "", "sender": "@a:x", "event_id": "$create",
                "origin_server_ts": 1, "content": {"room_version": "11"}}));
            let power = if setup.power.is_null() {
                json!({})
            } else {
                setup.power
            };
            state.push(json!({"type": "m.room.power_levels", "state_key": "", "sender": "@a:x", "event_id": "$power",
                "origin_server_ts": 1, "content": power}));
            let mut room = json!({"initial": true, "required_state": state});
            if let Some(joined) = setup.joined {
                room["joined_count"] = joined.into();
            }
            let mut global = Vec::new();
            if setup.direct {
                global.push(json!({"type": "m.direct", "content": {"@a:x": [ROOM]}}));
            }
            if setup.muted {
                global.push(json!({"type": "m.push_rules", "content": {"global": {"override": [
                    {"rule_id": ROOM, "default": false, "enabled": true, "actions": [],
                     "conditions": [{"kind": "event_match", "key": "room_id", "pattern": ROOM}]}]}}}));
            }
            syncs
                .lock()
                .unwrap()
                .push(json!({"pos": "1", "rooms": {ROOM: room},
                "extensions": {"account_data": {"global": global}}}));
            let server = Self {
                client,
                syncs,
                sync,
            };
            server.sync.sync_once().await.unwrap();
            let room = server
                .client
                .get_room(&matrix_sdk::ruma::RoomId::parse(ROOM).unwrap())
                .unwrap();
            (server, room)
        }

        /// One sync that brings `events` into the timeline.
        pub async fn send(&self, events: &[Value]) {
            self.syncs
                .lock()
                .unwrap()
                .push(json!({"pos": "2", "rooms": {ROOM: {"timeline": events}}}));
            self.sync.sync_once().await.unwrap();
        }
    }
}

use fake::{Server, Setup, decline, membership, ring};
use std::time::Duration;

fn group_of(joined: u64) -> Setup {
    Setup {
        joined: Some(joined),
        ..Default::default()
    }
}

async fn rings(room: &matrix_sdk::Room, from: &str) -> bool {
    let event = serde_json::from_value(ring(from, "$ring")).unwrap();
    super::incoming(event, room.clone()).await.is_some()
}

#[tokio::test]
async fn a_ring_counts_only_in_a_small_unmuted_room_from_who_may_take_part() {
    let limit = super::RING_MAX_MEMBERS;
    for (setup, expected, why) in [
        (group_of(limit), true, "small"),
        (group_of(limit + 1), false, "large"),
        (Setup::default(), false, "size unknown"),
        (
            Setup {
                muted: true,
                ..group_of(3)
            },
            false,
            "muted",
        ),
        (
            Setup {
                power: serde_json::json!({"events": {"m.rtc.member": 50}}),
                ..group_of(3)
            },
            false,
            "no power",
        ),
        (
            Setup {
                power: serde_json::json!({"events": {"m.rtc.member": 50}, "users": {"@a:x": 50}}),
                ..group_of(3)
            },
            false,
            "the caller has the power, we do not",
        ),
        (
            Setup {
                power: serde_json::json!({"events": {"m.rtc.member": 50}, "users": {"@a:x": 50, "@me:x": 50}}),
                ..group_of(3)
            },
            true,
            "power",
        ),
    ] {
        let (_server, room) = Server::new(setup).await;
        assert_eq!(rings(&room, "@a:x").await, expected, "{why}");
    }
}

#[tokio::test]
async fn who_may_not_take_part_is_not_in_the_call() {
    let power = serde_json::json!({"events": {"m.rtc.member": 50}, "users": {"@a:x": 50}});
    let (server, room) = Server::new(Setup {
        power,
        ..group_of(3)
    })
    .await;
    server
        .send(&[membership("@a:x", true), membership("@b:x", true)])
        .await;
    let people = crate::call::participants(&room).await;
    assert_eq!(
        people
            .iter()
            .map(|p| p.user_id.as_str())
            .collect::<Vec<_>>(),
        ["@a:x"]
    );
}

#[tokio::test]
async fn joining_without_the_power_asks_for_no_token() {
    let power = serde_json::json!({"events": {"m.rtc.member": 50}});
    let (_server, room) = Server::new(Setup {
        power,
        ..group_of(3)
    })
    .await;
    let joined = crate::call::join(room).await.map(|_| ());
    assert_eq!(joined, Err(matrix_domain::call::CallError::NotAllowed));
}

/// Whether `declined` resolves after the other one refuses.
async fn refusal_ends(setup: Setup) -> bool {
    let (server, room) = Server::new(setup).await;
    let waiting = tokio::spawn(super::declined(room, "$ring".try_into().unwrap()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    server.send(&[decline("@a:x", "$ring")]).await;
    tokio::time::timeout(Duration::from_millis(500), waiting)
        .await
        .is_ok()
}

#[tokio::test]
async fn one_refusal_ends_the_call_of_two_only() {
    assert!(
        refusal_ends(Setup {
            direct: true,
            ..group_of(2)
        })
        .await
    );
    assert!(!refusal_ends(group_of(3)).await);
    assert!(
        !refusal_ends(group_of(2)).await,
        "two people, no direct chat"
    );
}

async fn incoming_from_a(room: &matrix_sdk::Room) -> super::Incoming {
    let event = serde_json::from_value(ring("@a:x", "$ring")).unwrap();
    super::incoming(event, room.clone()).await.unwrap()
}

#[tokio::test]
async fn a_group_rings_while_somebody_is_in_the_call_of_who_rang() {
    // Who rang never came in: somebody else being there does not keep it ringing.
    let (server, room) = Server::new(group_of(3)).await;
    server.send(&[membership("@b:x", true)]).await;
    let ring = incoming_from_a(&room).await;
    tokio::time::timeout(
        super::MEMBERSHIP_GRACE + Duration::from_secs(3),
        super::over(&ring),
    )
    .await
    .expect("over after the grace");
    // They came in and left: the others keep it ringing until the last one goes.
    let (server, room) = Server::new(group_of(3)).await;
    server
        .send(&[membership("@a:x", true), membership("@b:x", true)])
        .await;
    let ring = incoming_from_a(&room).await;
    let over = tokio::spawn(async move { super::over(&ring).await });
    tokio::time::sleep(Duration::from_millis(1200)).await;
    server.send(&[membership("@a:x", false)]).await;
    tokio::time::sleep(super::MEMBERSHIP_GRACE + Duration::from_secs(1)).await;
    assert!(!over.is_finished());
    server.send(&[membership("@b:x", false)]).await;
    tokio::time::timeout(Duration::from_secs(3), over)
        .await
        .expect("over with the call")
        .unwrap();
}

#[tokio::test]
async fn a_group_rings_once_until_its_call_is_empty() {
    let (server, _room) = Server::new(group_of(3)).await;
    let mut incoming = super::watch(&server.client);
    let mut rang = async || {
        tokio::time::timeout(Duration::from_millis(500), incoming.recv())
            .await
            .is_ok()
    };
    server
        .send(&[membership("@a:x", true), ring("@a:x", "$1")])
        .await;
    assert!(rang().await);
    server.send(&[ring("@b:x", "$2")]).await;
    assert!(!rang().await, "the same call");
    server.send(&[membership("@a:x", false)]).await;
    tokio::time::sleep(super::POLL * 3).await;
    server
        .send(&[membership("@b:x", true), ring("@b:x", "$3")])
        .await;
    assert!(rang().await, "a new call");
}

/// An app opened by the call's notification: the sync brings the ring before the room key, which comes on another connection.
#[tokio::test]
async fn a_ring_whose_key_comes_after_it_still_rings() {
    use matrix_sdk_crypto::{OlmMachine, encrypt_room_key_export};

    let (server, room) = Server::new(group_of(3)).await;
    let mut incoming = super::watch(&server.client);
    let caller = OlmMachine::new(matrix_sdk::ruma::user_id!("@a:x"), matrix_sdk::ruma::device_id!("CALLER")).await;
    let nobody = std::iter::empty::<&matrix_sdk::ruma::UserId>();
    caller.share_room_key(room.room_id(), nobody, matrix_sdk_crypto::EncryptionSettings::default()).await.unwrap();
    let mut event = ring("@a:x", "$sealed");
    let content: matrix_sdk::ruma::serde::Raw<matrix_sdk::ruma::events::AnyMessageLikeEventContent> = matrix_sdk::ruma::serde::Raw::new(&event["content"]).unwrap().cast_unchecked();
    let sealed = caller.encrypt_room_event_raw(room.room_id(), super::RING_TYPE, &content).await.unwrap();
    event["type"] = "m.room.encrypted".into();
    event["content"] = serde_json::to_value(sealed.content).unwrap();

    server.send(&[membership("@a:x", true), event]).await;
    assert!(tokio::time::timeout(Duration::from_secs(2), incoming.recv()).await.is_err(), "no key yet");

    let keys = caller.store().export_room_keys(|_| true).await.unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), encrypt_room_key_export(&keys, "p", 1).unwrap()).unwrap();
    server.client.encryption().import_room_keys(file.path().to_owned(), "p").await.unwrap();
    let rang = tokio::time::timeout(Duration::from_secs(4), incoming.recv()).await.ok().flatten().expect("rings once the key is here");
    assert_eq!(rang.event_id.as_str(), "$sealed");
}
