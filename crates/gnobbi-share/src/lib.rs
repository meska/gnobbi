//! Chat picker data of the iOS share extension. The app writes `share-index.json` (the rooms of every account, no message
//! content) into the App Group; the extension asks `gnobbi_share_search` for the rows to show. Search and order are
//! matrix-engine's `share::share_targets`, the same code every platform uses: no search logic in Swift.
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{RoomInfo, RoomSummary, share::share_targets};
use serde_json::{Value, json};
use std::{
    ffi::{CStr, CString, c_char},
    io,
    path::Path,
};

// The send and the helpers of the notification extension live in gnobbi-nse; re-exported so this staticlib carries the symbols.
pub use gnobbi_nse::{gnobbi_nse_free, gnobbi_nse_peak_footprint, gnobbi_share_send};

pub const INDEX_FILE: &str = "share-index.json";
const VERSION: u64 = 1;

/// One account of the index: `tag` is the `gnobbi_account` of its pushes (`<catalog>:<worker>:<dir>`, which store to open),
/// `label` what the picker shows for the account (user id).
pub struct IndexAccount<'a> {
    pub tag: &'a str,
    pub label: &'a str,
    pub rooms: &'a [RoomSummary],
}

/// Publishes the index (all accounts, replacing the old file; a rename, so a reader never sees half of it).
pub fn write_index(dir: &Path, accounts: &[IndexAccount]) -> io::Result<()> {
    let accounts: Vec<_> = accounts
        .iter()
        .map(|a| {
            let rooms: Vec<_> = a
                .rooms
                .iter()
                .filter(|r| !r.info.pending() && !r.info.is_space)
                .map(|r| json!({"id": r.scope.room_id.as_str(), "name": r.name, "ts": r.info.last_event_ts, "dm": r.info.dm_user_id}))
                .collect();
            json!({"tag": a.tag, "label": a.label, "rooms": rooms})
        })
        .collect();
    let tmp = dir.join(format!("{INDEX_FILE}.tmp"));
    std::fs::write(&tmp, json!({"version": VERSION, "accounts": accounts}).to_string())?;
    std::fs::rename(tmp, dir.join(INDEX_FILE))
}

/// Rows for `query`, best first: `{"accounts": n, "rows": [{tag, label, account, room, name, dm, ts}]}`. None when there is no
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
            json!({"tag": a["tag"], "label": a["label"], "account": t.account, "room": r.scope.room_id.as_str(), "name": r.name, "dm": r.info.dm_user_id.is_some(), "ts": r.info.last_event_ts})
        })
        .collect();
    Some(json!({"accounts": accounts.len(), "rows": rows}))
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
        write_index(&dir, &[IndexAccount { tag: "1:1:accounts/1", label: "@a:x.org", rooms: &a }, IndexAccount { tag: "2:2:accounts/2", label: "@b:y.org", rooms: &b }]).unwrap();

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
        write_index(&dir, &[]).unwrap();
        assert!(search(&dir, "").unwrap()["rows"].as_array().unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(search(&dir, "").is_none());
        let mut out = std::ptr::null_mut();
        assert_eq!(unsafe { gnobbi_share_search(d.as_ptr(), q.as_ptr(), &mut out) }, 1);
        assert!(out.is_null());
    }
}
