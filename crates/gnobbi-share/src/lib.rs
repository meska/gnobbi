//! Chat picker data of the iOS share extension. The app writes `share-index.json` (the rooms of every account, no message
//! content) into the App Group; the extension asks `gnobbi_share_search` for the rows to show. Search and order are
//! matrix-engine's `share::share_targets`, the same code every platform uses: no search logic in Swift.
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{RoomInfo, RoomSummary, share::share_targets};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    ffi::{CStr, CString, c_char},
    io,
    path::Path,
};

// The send and the helpers of the notification extension live in gnobbi-nse; re-exported so this staticlib carries the symbols.
pub use gnobbi_nse::{gnobbi_nse_free, gnobbi_nse_free_bytes, gnobbi_nse_peak_footprint, gnobbi_share_send};

pub use gnobbi_nse::suggest::{self, INDEX_FILE};
const VERSION: u64 = 1;

/// One account of the index: `tag` is the `gnobbi_account` of its pushes (`<catalog>:<worker>:<dir>`, which store to open),
/// `label` what the picker shows for the account (user id).
pub struct IndexAccount<'a> {
    pub tag: &'a str,
    pub label: &'a str,
    pub rooms: &'a [RoomSummary],
    /// False while the account's room list has not arrived yet (app start, back from the background): what was published stays.
    pub loaded: bool,
}

/// Publishes the index (all accounts, replacing the old file; a rename, so a reader never sees half of it). An account that is
/// signed in but not there yet (missing, or not `loaded`) keeps what was published. `suggest`: previews and notifications are shown.
/// Returns the conversation identifiers that may no longer be suggested: their donations must be deleted. None = there was no
/// index of this format to compare with (older versions donated under no group): every donation must be deleted.
pub fn write_index(dir: &Path, accounts: &[IndexAccount], suggest: bool) -> io::Result<Option<Vec<String>>> {
    let old: Value = std::fs::read(dir.join(INDEX_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(|v: &Value| v["version"] == VERSION).unwrap_or_default();
    let published = old["accounts"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut list: Vec<Value> = accounts
        .iter()
        .map(|a| {
            if !a.loaded && let Some(kept) = published.iter().find(|o| o["tag"] == a.tag) {
                return kept.clone();
            }
            let rooms: Vec<_> = a
                .rooms
                .iter()
                .filter(|r| !r.info.pending() && !r.info.is_space)
                .map(|r| json!({"id": r.scope.room_id.as_str(), "name": r.name, "ts": r.info.last_event_ts, "dm": r.info.dm_user_id}))
                .collect();
            json!({"tag": a.tag, "label": a.label, "rooms": rooms})
        })
        .collect();
    // Signed out = the sealed session is gone (logout deletes it).
    let signed_in = |tag: &str| gnobbi_nse::store_path(tag).is_some_and(|p| dir.join(p).join("session.sealed").exists());
    list.extend(published.iter().filter(|o| o["tag"].as_str().is_some_and(|tag| !accounts.iter().any(|a| a.tag == tag) && signed_in(tag))).cloned());
    let new = json!({"version": VERSION, "suggest": suggest, "accounts": list});
    let tmp = dir.join(format!("{INDEX_FILE}.tmp"));
    std::fs::write(&tmp, new.to_string())?;
    std::fs::rename(tmp, dir.join(INDEX_FILE))?;
    let kept = suggestable(&new);
    Ok(old.get("suggest").map(|_| suggestable(&old).into_iter().filter(|id| !kept.contains(id)).collect()))
}

fn suggestable(index: &Value) -> HashSet<String> {
    if index["suggest"] != true {
        return HashSet::new();
    }
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    list(&index["accounts"])
        .iter()
        .flat_map(|a| list(&a["rooms"]).iter().filter_map(|r| Some(suggest::conversation_id(a["tag"].as_str()?, r["id"].as_str()?))).collect::<Vec<_>>())
        .collect()
}

/// Rows for `query`, best first: `{"accounts": n, "suggest": bool, "rows": [{tag, label, account, room, name, dm, ts, conversation}]}`. None when there is no
/// index (no account signed in, or the app never ran with the group): the shell shows «sign in first».
pub fn search(dir: &Path, query: &str) -> Option<Value> {
    let index: Value = serde_json::from_slice(&std::fs::read(dir.join(INDEX_FILE)).ok()?).ok()?;
    if index["version"] != VERSION {
        return None;
    }
    let accounts = index["accounts"].as_array()?;
    let rooms: Vec<Vec<RoomSummary>> = accounts
        .iter()
        .map(|a| {
            a["rooms"].as_array().map_or_else(Vec::new, |rooms| {
                rooms
                    .iter()
                    .filter_map(|r| {
                        Some(RoomSummary {
                            scope: RoomScope { account_id: AccountId::new(0), room_id: RoomId::new(r["id"].as_str()?) },
                            name: r["name"].as_str()?.to_owned(),
                            unread: 0,
                            info: RoomInfo { last_event_ts: r["ts"].as_u64(), dm_user_id: r["dm"].as_str().map(str::to_owned), ..Default::default() },
                        })
                    })
                    .collect()
            })
        })
        .collect();
    let refs: Vec<&[RoomSummary]> = rooms.iter().map(Vec::as_slice).collect();
    let rows: Vec<_> = share_targets(&refs, query)
        .into_iter()
        .map(|t| {
            let (a, r) = (&accounts[t.account], &rooms[t.account][t.room]);
            json!({"tag": a["tag"], "label": a["label"], "account": t.account, "room": r.scope.room_id.as_str(), "name": r.name, "dm": r.info.dm_user_id.is_some(), "ts": r.info.last_event_ts, "conversation": suggest::conversation_id(a["tag"].as_str().unwrap_or_default(), r.scope.room_id.as_str())})
        })
        .collect();
    Some(json!({"accounts": accounts.len(), "suggest": index["suggest"] == true, "rows": rows}))
}

/// C ABI. 0 = `*out` is the malloc'd JSON of [`search`]; 1 = no index (`*out` NULL). Free with `gnobbi_nse_free`.
///
/// # Safety
/// Both string pointers valid NUL-terminated; `out` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gnobbi_share_search(data_dir: *const c_char, query: *const c_char, out: *mut *mut c_char) -> i32 {
    unsafe { *out = std::ptr::null_mut() };
    let s = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let (dir, query) = (s(data_dir), s(query));
    match std::panic::catch_unwind(|| search(Path::new(&dir), &query)) {
        Ok(Some(v)) => {
            unsafe { *out = CString::new(v.to_string()).unwrap_or_default().into_raw() };
            0
        }
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(id: &str, name: &str, ts: Option<u64>, dm: Option<&str>) -> RoomSummary {
        RoomSummary {
            scope: RoomScope { account_id: AccountId::new(7), room_id: RoomId::new(format!("!{id}:t.invalid")) },
            name: name.into(),
            unread: 0,
            info: RoomInfo { last_event_ts: ts, dm_user_id: dm.map(Into::into), ..Default::default() },
        }
    }

    fn names(v: &Value) -> Vec<(u64, String)> {
        v["rows"].as_array().unwrap().iter().map(|r| (r["account"].as_u64().unwrap(), r["name"].as_str().unwrap().to_owned())).collect()
    }

    #[test]
    fn index_round_trip_search_and_order_across_accounts_through_the_c_abi() {
        let dir = std::env::temp_dir().join(format!("gnobbi-share-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut invite = room("9", "invite", Some(99), None);
        invite.info.invited = true;
        let mut knock = room("8", "knock", Some(98), None);
        knock.info.knocked = true;
        let a = [room("1", "Anna Rossi", Some(10), Some("@arossi:x.org")), room("2", "Family", Some(30), None), invite, knock];
        let b = [room("3", "Famiglia", Some(50), None)];
        write_index(&dir, &[IndexAccount { tag: "1:1:accounts/1", label: "@a:x.org", rooms: &a, loaded: true }, IndexAccount { tag: "2:2:accounts/2", label: "@b:y.org", rooms: &b, loaded: true }], true).unwrap();

        let all = search(&dir, "").unwrap();
        assert_eq!(all["accounts"], 2);
        assert_eq!(names(&all), [(1, "Famiglia".into()), (0, "Family".into()), (0, "Anna Rossi".into())]);
        assert_eq!(all["rows"][0]["tag"], "2:2:accounts/2");
        assert_eq!(all["rows"][2]["dm"], true);
        assert_eq!(names(&search(&dir, " FAM ").unwrap()), [(1, "Famiglia".into()), (0, "Family".into())]);
        assert_eq!(names(&search(&dir, "@arossi").unwrap()), [(0, "Anna Rossi".into())]);

        let (d, q) = (CString::new(dir.to_str().unwrap()).unwrap(), CString::new("rossi").unwrap());
        let mut out = std::ptr::null_mut();
        assert_eq!(unsafe { gnobbi_share_search(d.as_ptr(), q.as_ptr(), &mut out) }, 0);
        let got: Value = serde_json::from_str(unsafe { CStr::from_ptr(out) }.to_str().unwrap()).unwrap();
        unsafe { gnobbi_nse_free(out) };
        assert_eq!(names(&got), [(0, "Anna Rossi".into())]);

        // No accounts: an index with nothing to pick. No file: None (the shell asks the user to sign in).
        write_index(&dir, &[], true).unwrap();
        assert!(search(&dir, "").unwrap()["rows"].as_array().unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(search(&dir, "").is_none());
        let mut out = std::ptr::null_mut();
        assert_eq!(unsafe { gnobbi_share_search(d.as_ptr(), q.as_ptr(), &mut out) }, 1);
        assert!(out.is_null());
    }

    #[test]
    fn rows_carry_the_conversation_identifier_that_resolves_a_tapped_suggestion() {
        let dir = std::env::temp_dir().join(format!("gnobbi-share-resolve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rooms = [room("1", "Anna", Some(1), Some("@anna:x.org"))];
        let accounts = ["1:1:accounts/1", "2:2:accounts/2"].map(|tag| IndexAccount { tag, label: tag, rooms: &rooms, loaded: true });
        write_index(&dir, &accounts, true).unwrap();
        let all = search(&dir, "").unwrap();
        assert_eq!(all["suggest"], true);
        let rows = all["rows"].as_array().unwrap();
        for r in rows {
            assert_eq!(r["conversation"], suggest::conversation_id(r["tag"].as_str().unwrap(), "!1:t.invalid"));
        }
        assert_ne!(rows[0]["conversation"], rows[1]["conversation"], "same room, two accounts");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn donations_are_withdrawn_for_left_rooms_signed_out_accounts_and_hidden_previews() {
        let dir = std::env::temp_dir().join(format!("gnobbi-share-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = ("1:1:accounts/1", "2:2:accounts/2");
        // Signed in = the sealed session is on disk (logout deletes it).
        let sealed = |tag: &str| dir.join(gnobbi_nse::store_path(tag).unwrap()).join("session.sealed");
        for tag in [a, b] {
            std::fs::create_dir_all(sealed(tag).parent().unwrap()).unwrap();
            std::fs::write(sealed(tag), b"x").unwrap();
        }
        let two = [room("1", "Anna", Some(2), None), room("2", "Family", Some(1), None)];
        let one = [room("3", "Work", Some(3), None)];
        let account = |tag, rooms, loaded| IndexAccount { tag, label: "l", rooms, loaded };
        let id = |tag, n: &str| suggest::conversation_id(tag, &format!("!{n}:t.invalid"));
        let sorted = |mut v: Vec<String>| { v.sort(); v };
        let publish = |accounts: &[IndexAccount], on| sorted(write_index(&dir, accounts, on).unwrap().expect("an index of this format"));

        // No index yet, or one of a version that donated without groups: what it donated cannot be listed, so everything goes.
        assert_eq!(write_index(&dir, &[account(a, &two, true)], true).unwrap(), None);
        std::fs::write(dir.join(INDEX_FILE), r#"{"version":1,"accounts":[]}"#).unwrap();
        assert_eq!(write_index(&dir, &[account(a, &two, true)], true).unwrap(), None);
        assert!(publish(&[account(a, &two, true), account(b, &one, true)], true).is_empty());
        // Left room.
        assert_eq!(publish(&[account(a, &two[..1], true), account(b, &one, true)], true), [id(a, "2")]);
        // App start: one list not there yet, the other account not even known. Nothing is lost.
        assert!(publish(&[account(a, &[], false)], true).is_empty());
        assert_eq!(search(&dir, "").unwrap()["rows"].as_array().unwrap().len(), 2);
        // The last room of an account was left: the empty list is the truth.
        assert_eq!(publish(&[account(a, &[], true), account(b, &one, true)], true), [id(a, "1")]);
        publish(&[account(a, &two, true), account(b, &one, true)], true);
        // Signed out: its store is gone.
        std::fs::remove_file(sealed(b)).unwrap();
        assert_eq!(publish(&[account(a, &two, true)], true), [id(b, "3")]);
        // Previews or notifications hidden: everything goes, nothing comes back while hidden.
        assert_eq!(publish(&[account(a, &two, true)], false), sorted(vec![id(a, "1"), id(a, "2")]));
        assert!(publish(&[account(a, &two, true)], false).is_empty());
        assert_eq!(suggest::suggestion(&dir, a, "!1:t.invalid"), None);
        assert!(publish(&[account(a, &two, true)], true).is_empty());
        assert!(suggest::suggestion(&dir, a, "!1:t.invalid").is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
