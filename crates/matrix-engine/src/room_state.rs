//! Debug mode, «Copy room state»: what the SDK holds about a room as one JSON text. No keys, tokens or messages.
use serde_json::{Value, json};

/// Plain values read from the SDK room; `json` puts them in the copied shape.
pub struct RoomState {
    pub room_id: String,
    pub name: Option<String>,
    pub aliases: Vec<String>,
    pub version: Option<String>,
    pub encrypted: Option<bool>,
    pub space: bool,
    pub joined: u64,
    pub invited: u64,
    pub join_rule: Option<String>,
    pub power_levels: Value,
    pub topic: Option<String>,
}

impl RoomState {
    pub fn json(&self) -> String {
        let value = json!({
            "room_id": self.room_id,
            "name": self.name,
            "aliases": self.aliases,
            "room_version": self.version,
            "encrypted": self.encrypted,
            "type": if self.space { "space" } else { "room" },
            "members": { "joined": self.joined, "invited": self.invited, "total": self.joined + self.invited },
            "join_rule": self.join_rule,
            "power_levels": self.power_levels,
            "topic": self.topic,
        });
        serde_json::to_string_pretty(&value).unwrap_or_default()
    }
}

#[cfg(feature = "sdk")]
fn levels_json(l: &matrix_sdk::ruma::events::room::power_levels::RoomPowerLevels) -> Value {
    let n = |i: matrix_sdk::ruma::Int| i64::from(i);
    json!({
        "ban": n(l.ban), "kick": n(l.kick), "invite": n(l.invite), "redact": n(l.redact),
        "events_default": n(l.events_default), "state_default": n(l.state_default), "users_default": n(l.users_default),
        "events": l.events.iter().map(|(k, v)| (k.to_string(), n(*v))).collect::<std::collections::BTreeMap<_, _>>(),
        "users": l.users.iter().map(|(k, v)| (k.to_string(), n(*v))).collect::<std::collections::BTreeMap<_, _>>(),
    })
}

/// The room of `scope` as the SDK has it; `None` when it is not a room of this account.
#[cfg(feature = "sdk")]
pub(crate) async fn room_state_json(client: &matrix_sdk::Client, account: matrix_domain::AccountId, scope: &matrix_domain::RoomScope) -> Option<String> {
    use matrix_sdk::EncryptionState;
    let room = matrix_sdk::ruma::RoomId::parse(scope.room_id.as_str()).ok().and_then(|id| client.get_room(&id)).filter(|_| scope.account_id == account)?;
    let encrypted = match room.encryption_state() {
        EncryptionState::Encrypted => Some(true),
        EncryptionState::NotEncrypted => Some(false),
        _ => None,
    };
    Some(RoomState {
        room_id: room.room_id().to_string(),
        name: room.cached_display_name().map(|n| n.to_string()),
        aliases: room.canonical_alias().into_iter().chain(room.alt_aliases()).map(|a| a.to_string()).collect(),
        version: room.version().map(|v| v.to_string()),
        encrypted,
        space: room.is_space(),
        joined: room.joined_members_count(),
        invited: room.invited_members_count(),
        join_rule: room.join_rule().map(|r| r.as_str().to_owned()),
        power_levels: room.power_levels().await.map(|l| levels_json(&l)).unwrap_or(Value::Null),
        topic: room.topic(),
    }.json())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_copy_has_the_fields_and_nothing_else() {
        let s = RoomState { room_id: "!a:x".into(), name: Some("Bots".into()), aliases: vec!["#b:x".into()], version: Some("11".into()), encrypted: Some(true), space: false, joined: 3, invited: 2, join_rule: Some("invite".into()), power_levels: json!({"ban": 50}), topic: None };
        let v: Value = serde_json::from_str(&s.json()).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["aliases", "encrypted", "join_rule", "members", "name", "power_levels", "room_id", "room_version", "topic", "type"]);
        assert_eq!((v["members"]["total"].as_u64(), v["type"].as_str(), v["topic"].is_null()), (Some(5), Some("room"), true));
    }
}

#[cfg(test)]
mod edge_tests {
    use super::*;

    fn bare() -> RoomState {
        RoomState { room_id: "!a:x".into(), name: None, aliases: vec![], version: None, encrypted: None, space: true, joined: 0, invited: 0, join_rule: None, power_levels: Value::Null, topic: None }
    }

    /// Alias, name, version, encryption, join rule, power levels and topic unknown: every key stays, as null or empty.
    #[test]
    fn unknown_fields_stay_as_null_and_the_counts_add_up() {
        let v: Value = serde_json::from_str(&bare().json()).unwrap();
        assert_eq!(v.as_object().unwrap().len(), 10);
        assert_eq!(v["aliases"], json!([]));
        assert_eq!(v["type"], "space");
        for k in ["name", "room_version", "encrypted", "join_rule", "power_levels", "topic"] {
            assert!(v[k].is_null(), "{k}");
        }
        assert_eq!(v["members"], json!({ "joined": 0, "invited": 0, "total": 0 }));
    }

    /// The copy carries the values given, unencrypted is `false` (not null), and no key or token field exists.
    #[test]
    fn known_values_are_copied_and_nothing_secret_exists() {
        let s = RoomState { name: Some("N".into()), aliases: vec!["#a:x".into(), "#b:x".into()], version: Some("12".into()), encrypted: Some(false), space: false, joined: 4, invited: 1, join_rule: Some("public".into()), power_levels: json!({"users": {"@a:x": 100}}), topic: Some("T".into()), ..bare() };
        let text = s.json();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!((v["name"].as_str(), v["room_version"].as_str(), v["encrypted"].as_bool(), v["type"].as_str(), v["join_rule"].as_str(), v["topic"].as_str()), (Some("N"), Some("12"), Some(false), Some("room"), Some("public"), Some("T")));
        assert_eq!((v["aliases"].as_array().map(Vec::len), v["members"]["total"].as_u64(), v["power_levels"]["users"]["@a:x"].as_i64()), (Some(2), Some(5), Some(100)));
        assert!(["token", "key", "body", "session"].iter().all(|w| !text.contains(w)), "{text}");
    }
}
