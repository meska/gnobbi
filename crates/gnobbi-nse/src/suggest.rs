//! Share sheet suggestions of iOS (INSendMessageIntent donations): the one rule the app, the share extension and the
//! notification extension follow. A chat may be suggested only while the room index the app publishes in the App Group lists it
//! and says suggestions are on: a signed-out account, a left room, hidden previews or notifications all fail that test.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

/// Written by the app (`gnobbi_share::write_index`).
pub const INDEX_FILE: &str = "share-index.json";

#[derive(Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub id: String,
    pub name: String,
    /// The other user of a direct chat; None = a group.
    pub dm: Option<String>,
}

/// `conversationIdentifier` of one room of one account (`tag` = its `gnobbi_account`): stable, and says nothing about either.
pub fn conversation_id(tag: &str, room: &str) -> String {
    hashed_id(&[tag, room])
}

/// SHA-256 in hex of `parts` joined by NUL, without building the joined string (a part may be a secret).
pub fn hashed_id(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            hash.update([0]);
        }
        hash.update(part);
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// What to donate for `room` of the account `tag`; None = donate nothing.
pub fn suggestion(data_dir: &Path, tag: &str, room: &str) -> Option<Suggestion> {
    let index: Value = serde_json::from_slice(&std::fs::read(data_dir.join(INDEX_FILE)).ok()?).ok()?;
    if index["suggest"] != true {
        return None;
    }
    let account = index["accounts"].as_array()?.iter().find(|a| a["tag"] == tag)?;
    // `next`: the room was replaced by another listed one (a room upgrade).
    let row = account["rooms"].as_array()?.iter().find(|r| r["id"] == room && r["next"].is_null())?;
    Some(Suggestion { id: conversation_id(tag, room), name: row["name"].as_str()?.to_owned(), dm: row["dm"].as_str().map(str::to_owned) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn identifier_is_stable_opaque_and_one_per_account_and_room() {
        let id = conversation_id("1:2:accounts/1", "!room:example.org");
        // A literal: the system keeps donated identifiers across app updates.
        assert_eq!(id, "ff85d717ef42caf8f19a160bd65f1451a143dcf515fd84c16bebd43e294082f8");
        assert!(!id.contains("example") && !id.contains("accounts") && !id.contains('!'));
        assert_ne!(id, conversation_id("2:3:accounts/2", "!room:example.org"));
        assert_ne!(id, conversation_id("1:2:accounts/1", "!other:example.org"));
        // The boundary between the two parts counts.
        assert_ne!(conversation_id("a", "bc"), conversation_id("ab", "c"));
    }

    #[test]
    fn only_a_listed_room_of_an_index_with_suggestions_on_is_suggested() {
        let dir = std::env::temp_dir().join(format!("gnobbi-suggest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |suggest: Value| std::fs::write(dir.join(INDEX_FILE), json!({"version": 1, "suggest": suggest, "accounts": [
            {"tag": "1:2:accounts/1", "label": "@a:x", "rooms": [{"id": "!r:x", "name": "Anna", "ts": 1, "dm": "@anna:x"}, {"id": "!g:x", "name": "Team", "ts": 2, "dm": null}]}]}).to_string()).unwrap();
        write(json!(true));
        assert_eq!(suggestion(&dir, "1:2:accounts/1", "!r:x"), Some(Suggestion { id: conversation_id("1:2:accounts/1", "!r:x"), name: "Anna".into(), dm: Some("@anna:x".into()) }));
        assert!(suggestion(&dir, "1:2:accounts/1", "!g:x").unwrap().dm.is_none());
        assert_eq!(suggestion(&dir, "1:2:accounts/1", "!left:x"), None, "a room that is not listed");
        assert_eq!(suggestion(&dir, "9:9:accounts/9", "!r:x"), None, "another account does not borrow the room");
        for off in [json!(false), Value::Null, json!("yes")] {
            write(off);
            assert_eq!(suggestion(&dir, "1:2:accounts/1", "!r:x"), None);
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(suggestion(&dir, "1:2:accounts/1", "!r:x"), None, "no index");
    }
}
