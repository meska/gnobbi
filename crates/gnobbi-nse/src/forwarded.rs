//! The forward mark of a message (MSC4553, unstable prefix `org.matrix.msc4553.forwarded`) and the text a forwarded message
//! shows. Here, not in the engine, because the notification extension reads it too and does not depend on the engine: the
//! engine (forward, bubble, room list, quote, search) and the push text all go through `shown`.
use matrix_sdk::ruma::{EventId, RoomId, UserId};
use serde_json::{Map, Value, json};

/// The unstable name of `m.forwarded`; the older MSC2723 and the stable name are only read.
pub const FORWARDED: &str = "org.matrix.msc4553.forwarded";
pub const FORWARDED_KEYS: [&str; 3] = ["m.forwarded", FORWARDED, "com.famedly.app.forwarded"];
const TEXT: [&str; 3] = ["m.text", "m.notice", "m.emote"];

/// The content a message shows now: the `m.new_content` of its latest edit, else its own content. A mark counts only
/// there: an edited message is attributed anew unless the edit carries a mark of its own.
pub fn current<'a>(content: &'a Value, edit: Option<&'a Value>) -> &'a Value {
    edit.and_then(|e| e.get("m.new_content")).unwrap_or(content)
}

/// The forward mark of a received message, when its three IDs are valid Matrix IDs without control characters or white space (`UserId::parse` takes them): they come
/// from the network and end up in a `matrix:` link and a one-line header, so anything else counts as no mark.
pub fn forwarded_ref(content: &Value) -> Option<&Map<String, Value>> {
    let old = FORWARDED_KEYS.iter().find_map(|k| content.get(*k))?.as_object()?;
    let id = |k: &str| old.get(k).and_then(Value::as_str).filter(|s| !s.chars().any(|c| c.is_control() || c.is_whitespace()));
    (UserId::parse(id("sender")?).is_ok() && RoomId::parse(id("room_id")?).is_ok() && EventId::parse(id("event_id")?).is_ok()).then_some(old)
}

/// A forwarded message as the user sees it: `body` holds the fallback for old clients, the mark holds the true text.
/// The mark's text replaces it when its content is of the same kind; the attachment, the geo URI and everything else
/// stay the message's own, so nothing is shown or forwarded that the message did not carry. An emote becomes a text that
/// starts with who acted. `None` when not forwarded.
pub fn shown(content: &Value) -> Option<Value> {
    let mark = forwarded_ref(content)?;
    let nested = mark.get("content")?.as_object()?;
    let (top, inner) = (content.get("msgtype")?.as_str()?, nested.get("msgtype")?.as_str()?);
    if !nested.get("body").is_some_and(Value::is_string) || !(top == inner || (TEXT.contains(&top) && TEXT.contains(&inner))) {
        return None;
    }
    let mut out = content.clone();
    let map = out.as_object_mut()?;
    for key in ["body", "format", "formatted_body"] {
        map.remove(key);
        if let Some(v) = nested.get(key) {
            map.insert(key.into(), v.clone());
        }
    }
    if TEXT.contains(&inner) {
        let who = mark.get("sender").and_then(Value::as_str).unwrap_or_default();
        let emote = inner == "m.emote";
        map.insert("msgtype".into(), json!(if emote { "m.text" } else { inner }));
        if emote {
            let body = map.get("body").and_then(Value::as_str).unwrap_or_default().to_owned();
            map.insert("body".into(), json!(format!("{who} {body}")));
            if let Some(html) = map.get("formatted_body").and_then(Value::as_str).map(str::to_owned) {
                let who = who.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                map.insert("formatted_body".into(), json!(format!("{who} {html}")));
            }
        }
    }
    Some(out)
}

/// Whether the message carries a valid forward mark: it shows «Forwarded».
pub fn is_forwarded(content: &Value) -> bool {
    forwarded_ref(content).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_replaces_the_mark_and_a_control_character_is_no_mark() {
        let mark = |sender: &str| json!({"sender": sender, "room_id": "!o:hs.org", "event_id": "$o", "content": {"msgtype": "m.text", "body": "hi"}});
        let first = json!({"msgtype": "m.text", "body": "fallback", "m.forwarded": mark("@bob:hs.org")});
        let edit = json!({"m.new_content": {"msgtype": "m.text", "body": "carol wrote this"}});
        assert!(is_forwarded(current(&first, None)) && shown(current(&first, None)).unwrap()["body"] == "hi");
        assert!(!is_forwarded(current(&first, Some(&edit))));
        let own = json!({"m.new_content": {"msgtype": "m.text", "body": "x", "m.forwarded": mark("@dan:hs.org")}});
        assert_eq!(forwarded_ref(current(&first, Some(&own))).unwrap()["sender"], "@dan:hs.org");
        for bad in ["@a\nb:hs.org", "@a\u{85}b:hs.org", "@a\u{2028}b:hs.org", "@a b:hs.org"] {
            assert!(!is_forwarded(&json!({"msgtype": "m.text", "body": "x", "m.forwarded": mark(bad)})), "{bad:?}");
        }
    }

    #[test]
    fn a_forwarded_emote_names_who_acted() {
        let content = json!({"msgtype": "m.text", "body": "fallback", "m.forwarded": {"sender": "@bob:hs.org", "room_id": "!o:hs.org", "event_id": "$o", "content": {"msgtype": "m.emote", "body": "waves", "format": "org.matrix.custom.html", "formatted_body": "<b>waves</b>"}}});
        let shown = shown(&content).unwrap();
        assert_eq!((shown["msgtype"].as_str(), shown["body"].as_str(), shown["formatted_body"].as_str()), (Some("m.text"), Some("@bob:hs.org waves"), Some("@bob:hs.org <b>waves</b>")));
    }
}
