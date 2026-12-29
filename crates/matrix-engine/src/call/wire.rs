//! `m.rtc.member` (MSC4143, sticky) and `m.rtc.encryption_key`, which ruma does not have.
//! Field names follow matrix-js-sdk 45.4.0, the one in Element Call 0.30.2.

use matrix_sdk::ruma::serde::{Base64, base64::Standard};
use matrix_sdk::ruma::{OwnedServerName, ServerName, UserId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(super) const MEMBER_TYPE: &str = "m.rtc.member";
pub(super) const KEY_TYPE: &str = "m.rtc.encryption_key";
/// Element Call's room-wide call slot; lk-jwt-service also takes the lower-case `m.call#room`.
pub(super) const SLOT_ID: &str = "m.call#ROOM";
/// Raw key bytes; MSC4195 wants at least 32 for LiveKit.
pub(super) const KEY_LEN: usize = 32;

#[derive(Debug, Deserialize)]
struct MemberContent {
    slot_id: String,
    member: MemberInfo,
    msc4354_sticky_key: Option<String>,
    sticky_key: Option<String>,
    #[serde(default)]
    transports: Value,
}

/// Where another member publishes (MSC4195): their SFU and the server that hands out its tokens.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Transport {
    pub server_name: OwnedServerName,
    pub url: String,
}

#[derive(Debug, Deserialize)]
struct MemberInfo {
    id: String,
    membership: String,
    user_id: Option<String>,
    device_id: Option<String>,
}

/// Another participant, as far as the membership event can be trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Member {
    pub user_id: String,
    /// The device that encrypted the membership; empty in a clear room, where no key is shared.
    pub device_id: String,
    pub member_id: String,
    /// LiveKit participant identity.
    pub identity: String,
    pub transport: Option<Transport>,
}

/// The first LiveKit transport of a membership; a remote publisher names its server, else it is
/// the sender's.
fn published(transports: &Value, sender: &str) -> Option<Transport> {
    let published = transports["published"]
        .as_array()?
        .iter()
        .find(|t| matches!(t["type"].as_str(), Some("m.livekit" | "livekit")))?;
    let server_name = match published["server_name"].as_str() {
        Some(name) => ServerName::parse(name).ok()?,
        None => UserId::parse(sender).ok()?.server_name().to_owned(),
    };
    Some(Transport {
        server_name,
        url: published["url"].as_str()?.to_owned(),
    })
}

/// A URL written by another member is not to be trusted: TLS only, unless our own SFU is in the
/// clear too (a test setup).
pub(super) fn may_connect(url: &str, own_url: &str) -> bool {
    url.starts_with("wss://") || (url.starts_with("ws://") && own_url.starts_with("ws://"))
}

/// A membership event that is not a join ends it.
pub(super) fn is_join(content: &Value) -> bool {
    content["member"]["membership"] == "join"
}

/// `None`: not a joined member of the call. `sender_device` comes from the decryption of the event:
/// in an encrypted room it is required and a claimed device id must agree with it.
pub(super) fn parse_member(
    sender: &str,
    content: Value,
    sender_device: Option<&str>,
    encrypted: bool,
) -> Option<Member> {
    let content: MemberContent = serde_json::from_value(content).ok()?;
    let MemberInfo {
        id,
        membership,
        user_id,
        device_id,
    } = content.member;
    let sticky = content.sticky_key.or(content.msc4354_sticky_key)?;
    if membership != "join"
        || id.is_empty()
        || sticky != id
        || !content.slot_id.eq_ignore_ascii_case(SLOT_ID)
    {
        return None;
    }
    if user_id.is_some_and(|u| u != sender) {
        return None;
    }
    let device_id = if encrypted {
        let real = sender_device?;
        if device_id.is_some_and(|claimed| claimed != real) {
            return None;
        }
        real.to_owned()
    } else {
        device_id.unwrap_or_default()
    };
    Some(Member {
        transport: published(&content.transports, sender),
        identity: livekit_identity(sender, &id),
        user_id: sender.to_owned(),
        device_id,
        member_id: id,
    })
}

/// MSC4195: unpadded base64 of the SHA-256 of the canonical JSON `[user_id, member_id]`.
pub(super) fn livekit_identity(user_id: &str, member_id: &str) -> String {
    let canonical = json!([user_id, member_id]).to_string();
    Base64::<Standard, _>::new(Sha256::digest(canonical.as_bytes()).to_vec()).encode()
}

pub(super) fn join_content(
    user_id: &str,
    device_id: &str,
    member_id: &str,
    sfu_url: &str,
) -> Value {
    json!({
        "slot_id": SLOT_ID,
        "application": { "type": "m.call" },
        "member": { "id": member_id, "membership": "join", "user_id": user_id, "device_id": device_id },
        "transports": { "published": [{ "type": "m.livekit", "url": sfu_url }], "can_subscribe": ["m.livekit"] },
        "msc4354_sticky_key": member_id,
    })
}

pub(super) fn leave_content(member_id: &str) -> Value {
    json!({
        "slot_id": SLOT_ID,
        "member": { "id": member_id, "membership": "leave" },
        "msc4354_sticky_key": member_id,
    })
}

#[derive(Serialize, Deserialize)]
struct KeyContent {
    room_id: String,
    member_id: String,
    media_key: MediaKey,
    /// Element Call drops a key without it.
    member: Option<ClaimedDevice>,
}

#[derive(Serialize, Deserialize)]
struct MediaKey {
    index: u8,
    key: String,
}

#[derive(Serialize, Deserialize)]
struct ClaimedDevice {
    claimed_device_id: String,
}

/// Our `leave_reason` code (MSC4143) for a device that left without its media ever connecting.
const NEVER_CONNECTED: &str = "net.meskatech.gnobbi.media_never_connected";

pub(super) fn failed_leave_content(member_id: &str) -> Value {
    let mut content = leave_content(member_id);
    content["leave_reason"] = json!({ "code": NEVER_CONNECTED });
    content
}

pub(crate) fn never_connected(content: &Value) -> bool {
    content["leave_reason"]["code"] == NEVER_CONNECTED
}

pub(super) fn key_content(
    room_id: &str,
    member_id: &str,
    device_id: &str,
    index: u8,
    key: &[u8],
) -> Value {
    json!(KeyContent {
        room_id: room_id.to_owned(),
        member_id: member_id.to_owned(),
        media_key: MediaKey {
            index,
            key: Base64::<Standard, _>::new(key.to_vec()).encode()
        },
        member: Some(ClaimedDevice {
            claimed_device_id: device_id.to_owned()
        }),
    })
}

/// A key received by to-device; who sent it is what Olm says, never what the content says.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ReceivedKey {
    pub user_id: String,
    pub device_id: String,
    pub member_id: String,
    pub index: u8,
    pub key: Vec<u8>,
}

/// `event` is the whole to-device event. `None` for another type or room, a short key, or a claimed
/// device that is not the sending one.
pub(super) fn parse_key(
    event: &Value,
    room_id: &str,
    sender: &str,
    sender_device: &str,
) -> Option<ReceivedKey> {
    if event.get("type")?.as_str()? != KEY_TYPE {
        return None;
    }
    let content = KeyContent::deserialize(event.get("content")?).ok()?;
    let key = Base64::<Standard, Vec<u8>>::parse(&content.media_key.key)
        .ok()?
        .into_inner();
    if content.room_id != room_id
        || !(KEY_LEN..=256).contains(&key.len())
        || content
            .member
            .is_some_and(|m| m.claimed_device_id != sender_device)
    {
        return None;
    }
    Some(ReceivedKey {
        user_id: sender.to_owned(),
        device_id: sender_device.to_owned(),
        member_id: content.member_id,
        index: content.media_key.index,
        key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALICE: &str = "@alice:example.com";

    #[test]
    fn identity_matches_the_msc4195_test_vector() {
        assert_eq!(
            livekit_identity(ALICE, "memberABC"),
            "M3VnsLXrkbxIDINXO64u8PZzFyD9ZYFiQULR2dshWYs"
        );
    }

    #[test]
    fn member_needs_the_device_that_encrypted_it() {
        let join = join_content(ALICE, "DEV", "m1", "wss://sfu");
        let member = parse_member(ALICE, join.clone(), Some("DEV"), true).expect("valid");
        assert_eq!(
            (member.device_id.as_str(), member.identity.clone()),
            ("DEV", livekit_identity(ALICE, "m1"))
        );
        assert_eq!(
            parse_member(ALICE, join.clone(), Some("OTHER"), true),
            None,
            "claimed another device"
        );
        assert_eq!(
            parse_member(ALICE, join.clone(), None, true),
            None,
            "clear event in an encrypted room"
        );
        assert_eq!(
            parse_member("@eve:example.com", join, Some("DEV"), true),
            None,
            "someone else's user_id"
        );
        assert_eq!(
            parse_member(ALICE, leave_content("m1"), Some("DEV"), true),
            None
        );
    }

    #[test]
    fn a_member_says_where_it_publishes() {
        let parse = |content| parse_member(ALICE, content, Some("DEV"), true).expect("valid");
        let mut join = join_content(ALICE, "DEV", "m1", "wss://sfu");
        let transport = parse(join.clone()).transport.expect("published");
        assert_eq!(
            (transport.server_name.as_str(), transport.url.as_str()),
            ("example.com", "wss://sfu")
        );
        join["transports"]["published"][0]["server_name"] = "other.org:8448".into();
        let transport = parse(join.clone()).transport.expect("published");
        assert_eq!(transport.server_name.as_str(), "other.org:8448");
        join["transports"]["published"][0]["server_name"] = "not a server".into();
        assert_eq!(parse(join.clone()).transport, None);
        // Still a member without a transport: it is only not listened to elsewhere.
        join["transports"] = Value::Null;
        assert_eq!(parse(join).transport, None);
    }

    #[test]
    fn only_tls_reaches_a_strangers_sfu() {
        assert!(may_connect("wss://sfu.example.com", "wss://own"));
        for url in [
            "ws://10.0.0.1",
            "https://sfu",
            "file:///etc",
            "WSS://sfu",
            "",
        ] {
            assert!(!may_connect(url, "wss://own"), "{url}");
        }
        assert!(may_connect("ws://localhost:7890", "ws://localhost:7880"));
    }

    #[test]
    fn our_delayed_leave_is_not_a_join() {
        assert!(is_join(&join_content(ALICE, "DEV", "m1", "wss://sfu")));
        assert!(!is_join(&leave_content("m1")));
    }

    #[test]
    fn member_of_another_slot_or_sticky_key_is_ignored() {
        for (field, value) in [("slot_id", "m.call#other"), ("msc4354_sticky_key", "m2")] {
            let mut join = join_content(ALICE, "DEV", "m1", "wss://sfu");
            join[field] = value.into();
            assert_eq!(
                parse_member(ALICE, join, Some("DEV"), true),
                None,
                "{field}"
            );
        }
    }

    #[test]
    fn key_is_tied_to_the_sending_device_and_room() {
        let event = json!({ "type": KEY_TYPE, "content": key_content("!r:x", "m1", "DEV", 3, &[9; KEY_LEN]) });
        let key = parse_key(&event, "!r:x", ALICE, "DEV").expect("valid");
        assert_eq!(
            (key.index, key.key.len(), key.member_id.as_str()),
            (3, KEY_LEN, "m1")
        );
        assert!(
            parse_key(&event, "!other:x", ALICE, "DEV").is_none(),
            "other room"
        );
        assert!(
            parse_key(&event, "!r:x", ALICE, "OTHER").is_none(),
            "claimed another device"
        );
        let short =
            json!({ "type": KEY_TYPE, "content": key_content("!r:x", "m1", "DEV", 0, &[9; 16]) });
        assert!(
            parse_key(&short, "!r:x", ALICE, "DEV").is_none(),
            "short key"
        );
        let mut big_index = event.clone();
        big_index["content"]["media_key"]["index"] = 256.into();
        assert!(
            parse_key(&big_index, "!r:x", ALICE, "DEV").is_none(),
            "index over 255"
        );
    }
}
