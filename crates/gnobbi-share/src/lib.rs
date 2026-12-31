//! Chat picker data of the iOS share extension. The app writes `share-index.json` (the rooms of every account, no message
//! content) into the App Group, with their pictures sealed under each account's passphrase (`share-avatars/`); the extension asks `gnobbi_share_search` for the rows to show. Search and order are
//! matrix-engine's `share::share_targets`, the same code every platform uses: no search logic in Swift.
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::{
    RoomInfo, RoomSummary,
    fsx::{create_private_dir, private_file},
    room_chain,
    share::{ShareTarget, Usage, now_ms, share_key, share_targets},
};
use matrix_sdk_store_encryption::StoreCipher;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, CString, c_char},
    io::{self, Write},
    path::Path,
};

// The send and the helpers of the notification extension live in gnobbi-nse; re-exported so this staticlib carries the symbols.
pub use gnobbi_nse::{gnobbi_nse_free, gnobbi_nse_free_bytes, gnobbi_nse_peak_footprint, gnobbi_share_send};

pub use gnobbi_nse::suggest::{self, INDEX_FILE};
pub use gnobbi_nse::store_path;
const VERSION: u64 = 1;

/// One account of the index: `tag` is the `gnobbi_account` of its pushes (`<catalog>:<worker>:<dir>`, which store to open),
/// `label` what the picker shows for the account (user id).
pub struct IndexAccount<'a> {
    pub tag: &'a str,
    pub label: &'a str,
    pub rooms: &'a [RoomSummary],
    /// False while the account's room list has not arrived yet (app start, back from the background): what was published stays.
    pub loaded: bool,
    /// `mxc` of the account's own picture, drawn as the badge of its chats.
    pub avatar: Option<&'a str>,
    /// The account's store passphrase (shared Keychain): seals its pictures. None = not readable now, what was published stays.
    pub secret: Option<&'a str>,
}

/// Folder of the sealed pictures, beside the index.
pub const AVATAR_DIR: &str = "share-avatars";
/// Chat pictures published over all accounts, in the order of the picker; the others show initials.
pub const AVATAR_MAX_COUNT: usize = 100;
/// Longest side of a picture, in pixels.
pub const AVATAR_MAX_SIDE: u32 = 96;
/// Cap of one PNG before sealing: a 96 px RGBA one stored uncompressed still fits.
pub const AVATAR_MAX_BYTES: usize = 40 * 1024;

pub struct Published {
    /// Conversation identifiers that may no longer be suggested: their donations must be deleted. None = there was no
    /// index of this format to compare with (older versions donated under no group): every donation must be deleted.
    pub gone: Option<Vec<String>>,
    /// `(tag, mxc)` of the pictures wanted and not published yet: fetch them and publish again with them.
    pub missing: Vec<(String, String)>,
}

/// Only the shape `write_index` makes.
fn is_avatar_name(file: &str) -> bool {
    file.len() == 64 && file.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Writes `bytes` to a file only the owner can read.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    private_file(std::fs::OpenOptions::new().write(true).create(true).truncate(true)).open(path)?.write_all(bytes)
}

/// The PNG of a published row's `avatar`, opened with the account's passphrase. None = show the initials.
pub fn read_avatar(dir: &Path, secret: &str, file: &str) -> Option<Vec<u8>> {
    // The name comes from a file on disk.
    if !is_avatar_name(file) {
        return None;
    }
    let path = dir.join(AVATAR_DIR).join(file);
    if std::fs::metadata(&path).ok()?.len() > 4 * AVATAR_MAX_BYTES as u64 {
        return None;
    }
    let mut sealed: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let exported: Vec<u8> = serde_json::from_value(sealed["c"].take()).ok()?;
    let value = serde_json::from_value(sealed["v"].take()).ok()?;
    StoreCipher::import_with_key(secret.as_bytes(), &exported).ok()?.decrypt_value_base64_data(value).ok()
}

fn within_caps(png: &[u8]) -> bool {
    let side = |at: usize| png.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()));
    png.len() <= AVATAR_MAX_BYTES && png.starts_with(b"\x89PNG") && [16, 20].iter().all(|&at| side(at).is_some_and(|s| s <= AVATAR_MAX_SIDE))
}

/// A fresh cipher per file, wrapped with the account's passphrase (random, so HKDF is enough: no slow derivation in the extension).
fn seal(path: &Path, secret: &str, png: &[u8]) -> Option<()> {
    let cipher = StoreCipher::new().ok()?;
    let sealed = json!({"c": cipher.export_with_key(secret.as_bytes()).ok()?, "v": cipher.encrypt_value_base64_data(png.to_vec()).ok()?});
    let tmp = path.with_extension("tmp");
    write_private(&tmp, sealed.to_string().as_bytes()).ok()?;
    std::fs::rename(tmp, path).ok()
}

/// The rows of an index as the shared order wants them.
fn summaries(accounts: &[Value]) -> Vec<Vec<RoomSummary>> {
    accounts
        .iter()
        .map(|a| {
            a["rooms"].as_array().map_or_else(Vec::new, |rooms| {
                rooms
                    .iter()
                    .filter_map(|r| {
                        let tags = [("fav", "m.favourite"), ("low", "m.lowpriority")].into_iter().filter(|(field, _)| !r[*field].is_null()).map(|(_, tag)| tag.to_owned()).collect();
                        Some(RoomSummary {
                            scope: RoomScope { account_id: AccountId::new(0), room_id: RoomId::new(r["id"].as_str()?) },
                            name: r["name"].as_str()?.to_owned(),
                            unread: 0,
                            info: RoomInfo { last_event_ts: r["ts"].as_u64(), own_sent_ts: r["own"].as_u64(), favourite_order: r["fav"].as_u64(), tags, dm_user_id: r["dm"].as_str().map(str::to_owned), successor: r["next"].as_str().map(str::to_owned), predecessor: r["prev"].as_str().map(str::to_owned), ..Default::default() },
                        })
                    })
                    .collect()
            })
        })
        .collect()
}

/// The order of the picker over the rows of `accounts`, with the habits recorded in `dir`.
fn ordered(dir: &Path, accounts: &[Value], rooms: &[Vec<RoomSummary>], query: &str) -> Vec<ShareTarget> {
    let refs: Vec<&[RoomSummary]> = rooms.iter().map(Vec::as_slice).collect();
    let (usage, now) = (Usage::load(dir), now_ms());
    share_targets(&refs, query, |account, r| usage.score(&share_key(accounts[account]["tag"].as_str().unwrap_or_default(), r.scope.room_id.as_str()), now))
}

/// Gives each account and each row of `list` its `avatar`: the accounts always, the chats in the picker's order up to the
/// cap. `mxcs`: what the loaded ones want, by (tag, room); the account's own picture has room "".
fn publish_avatars(dir: &Path, list: &mut [Value], mxcs: &HashMap<(String, String), (String, &str)>, pictures: &HashMap<String, Vec<u8>>) -> Vec<(String, String)> {
    let avatars = dir.join(AVATAR_DIR);
    // Best effort: without the folder every write fails and the rows stay with initials.
    let _ = create_private_dir(&avatars);
    let exists = |file: &str| avatars.join(file).is_file();
    let mut missing = Vec::new();
    // Writes `row["avatar"]`; true when it takes a place under the cap.
    let mut give = |row: &mut Value, tag: &str, room: &str, full: bool| {
        let wanted = mxcs.get(&(tag.to_owned(), room.to_owned()));
        let kept = row["avatar"].as_str().filter(|f| is_avatar_name(f) && exists(f)).map(str::to_owned);
        let file = match wanted {
            _ if full => None,
            Some((mxc, secret)) => {
                // Hashed piece by piece: no temporary string holds the passphrase.
                let file = suggest::hashed_id(&[&suggest::conversation_id(tag, room), mxc, secret]);
                let ready = exists(&file) || pictures.get(mxc).filter(|p| within_caps(p)).and_then(|p| seal(&avatars.join(&file), secret, p)).is_some();
                if !ready && !pictures.contains_key(mxc) {
                    missing.push((tag.to_owned(), mxc.clone()));
                }
                // Until the new picture is there, the one published before.
                ready.then_some(file).or(kept)
            }
            None => kept,
        };
        // A wanted picture counts against the cap before it arrives: the next chat does not take its place.
        let counts = file.is_some() || wanted.is_some() && !full;
        match file {
            Some(f) => row["avatar"] = f.into(),
            None => {
                row.as_object_mut().map(|o| o.remove("avatar"));
            }
        }
        counts
    };
    let tag_of = |a: &Value| a["tag"].as_str().unwrap_or_default().to_owned();
    for account in list.iter_mut() {
        let tag = tag_of(account);
        give(account, &tag, "", false);
    }
    let rooms = summaries(list);
    let mut taken = 0;
    for target in ordered(dir, list, &rooms, "") {
        let id = rooms[target.account][target.room].scope.room_id.as_str();
        let tag = tag_of(&list[target.account]);
        if let Some(row) = list[target.account]["rooms"].as_array_mut().and_then(|r| r.iter_mut().find(|r| r["id"] == id)) {
            taken += usize::from(give(row, &tag, id, taken == AVATAR_MAX_COUNT));
        }
    }
    missing
}

/// Deletes every picture the index does not reference: left rooms, signed-out accounts, replaced pictures, leftovers.
fn sweep_avatars(dir: &Path, index: &Value) {
    let used: HashSet<&str> = index["accounts"].as_array().into_iter().flatten().flat_map(|a| a["rooms"].as_array().into_iter().flatten().chain([a])).filter_map(|r| r["avatar"].as_str()).collect();
    for entry in std::fs::read_dir(dir.join(AVATAR_DIR)).into_iter().flatten().flatten() {
        if !entry.file_name().to_str().is_some_and(|n| used.contains(n)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Publishes the index (all accounts, replacing the old file; a rename, so a reader never sees half of it). An account that is
/// signed in but not there yet (missing, or not `loaded`) keeps what was published. `suggest`: previews and notifications are shown.
/// `pictures`: PNG by `mxc`, for those [`Published::missing`] asked before.
pub fn write_index(dir: &Path, accounts: &[IndexAccount], suggest: bool, pictures: &HashMap<String, Vec<u8>>) -> io::Result<Published> {
    let old: Value = std::fs::read(dir.join(INDEX_FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(|v: &Value| v["version"] == VERSION).unwrap_or_default();
    let published = old["accounts"].as_array().map(Vec::as_slice).unwrap_or_default();
    let mut mxcs = HashMap::new();
    let mut list: Vec<Value> = accounts
        .iter()
        .map(|a| {
            if !a.loaded && let Some(kept) = published.iter().find(|o| o["tag"] == a.tag) {
                return kept.clone();
            }
            // What was published per room, kept until the wanted picture is sealed.
            let before: HashMap<&str, &str> = published.iter().find(|o| o["tag"] == a.tag).and_then(|o| o["rooms"].as_array()).into_iter().flatten().filter_map(|r| Some((r["id"].as_str()?, r["avatar"].as_str()?))).collect();
            // Room upgrades as links between published rows: `next` on a replaced one, `prev` on the one that follows it.
            // Invitations are not published, so a link jumps over them.
            let known: room_chain::Known = a.rooms.iter().map(|r| (r.scope.room_id.as_str(), &r.info)).collect();
            let next: HashMap<&str, &str> = known
                .iter()
                .filter(|(_, i)| !i.pending())
                .filter_map(|(&id, _)| Some((id, room_chain::successors(&known, id).into_iter().find(|s| known.get(s).is_some_and(|i| !i.pending()))?)))
                .collect();
            let prev: HashMap<&str, &str> = next.iter().map(|(&old, &new)| (new, old)).collect();
            let rooms: Vec<_> = a
                .rooms
                .iter()
                .filter(|r| !r.info.pending() && !r.info.is_space)
                .map(|r| {
                    let id = r.scope.room_id.as_str();
                    let mut row = json!({"id": id, "name": r.name, "ts": r.info.last_event_ts, "dm": r.info.dm_user_id});
                    for (field, links) in [("next", &next), ("prev", &prev)] {
                        if let Some(&other) = links.get(id) {
                            row[field] = other.into();
                        }
                    }
                    if let Some(sent) = r.info.own_sent_ts {
                        row["own"] = sent.into();
                    }
                    if r.info.tags.iter().any(|t| t == "m.favourite") {
                        row["fav"] = r.info.favourite_order.unwrap_or(u64::MAX).into();
                    }
                    if r.info.tags.iter().any(|t| t == "m.lowpriority") {
                        row["low"] = true.into();
                    }
                    if let Some(mxc) = &r.info.avatar {
                        if let Some(&file) = before.get(id) {
                            row["avatar"] = file.into();
                        }
                        if let Some(secret) = a.secret {
                            mxcs.insert((a.tag.to_owned(), id.to_owned()), (mxc.clone(), secret));
                        }
                    }
                    row
                })
                .collect();
            let mut account = json!({"tag": a.tag, "label": a.label, "rooms": rooms});
            if let Some(mxc) = a.avatar {
                if let Some(file) = published.iter().find(|o| o["tag"] == a.tag).and_then(|o| o["avatar"].as_str()) {
                    account["avatar"] = file.into();
                }
                if let Some(secret) = a.secret {
                    mxcs.insert((a.tag.to_owned(), String::new()), (mxc.to_owned(), secret));
                }
            }
            account
        })
        .collect();
    // Signed out = the sealed session is gone (logout deletes it).
    let signed_in = |tag: &str| store_path(tag).is_some_and(|p| dir.join(p).join("session.sealed").exists());
    list.extend(published.iter().filter(|o| o["tag"].as_str().is_some_and(|tag| !accounts.iter().any(|a| a.tag == tag) && signed_in(tag))).cloned());
    let missing = publish_avatars(dir, &mut list, &mxcs, pictures);
    let new = json!({"version": VERSION, "suggest": suggest, "accounts": list});
    let tmp = dir.join(format!("{INDEX_FILE}.tmp"));
    write_private(&tmp, new.to_string().as_bytes())?;
    std::fs::rename(tmp, dir.join(INDEX_FILE))?;
    sweep_avatars(dir, &new);
    let listed = list_of(&new["accounts"]).iter().flat_map(|a| list_of(&a["rooms"]).iter().filter_map(|r| Some(share_key(a["tag"].as_str()?, r["id"].as_str()?))).collect::<Vec<_>>()).collect();
    Usage::retain(dir, &listed);
    let kept = suggestable(&new);
    Ok(Published { gone: old.get("suggest").map(|_| suggestable(&old).into_iter().filter(|id| !kept.contains(id)).collect()), missing })
}

fn list_of(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn suggestable(index: &Value) -> HashSet<String> {
    if index["suggest"] != true {
        return HashSet::new();
    }
    list_of(&index["accounts"])
        .iter()
        .flat_map(|a| list_of(&a["rooms"]).iter().filter(|r| r["next"].is_null()).filter_map(|r| Some(suggest::conversation_id(a["tag"].as_str()?, r["id"].as_str()?))).collect::<Vec<_>>())
        .collect()
}

/// Rows for `query`, best first: `{"accounts": n, "suggest": bool, "rows": [{tag, label, account, room, name, dm, ts, conversation, avatar, account_avatar}]}`. None when there is no
/// index (no account signed in, or the app never ran with the group): the shell shows «sign in first».
pub fn search(dir: &Path, query: &str) -> Option<Value> {
    let index: Value = serde_json::from_slice(&std::fs::read(dir.join(INDEX_FILE)).ok()?).ok()?;
    if index["version"] != VERSION {
        return None;
    }
    let accounts = index["accounts"].as_array()?;
    let rooms = summaries(accounts);
    let files: Vec<HashMap<&str, &str>> = accounts.iter().map(|a| a["rooms"].as_array().into_iter().flatten().filter_map(|r| Some((r["id"].as_str()?, r["avatar"].as_str()?))).collect()).collect();
    let rows: Vec<_> = ordered(dir, accounts, &rooms, query)
        .into_iter()
        .map(|t| {
            let (a, r) = (&accounts[t.account], &rooms[t.account][t.room]);
            json!({"tag": a["tag"], "label": a["label"], "account_avatar": a["avatar"], "avatar": files[t.account].get(r.scope.room_id.as_str()), "account": t.account, "room": r.scope.room_id.as_str(), "name": r.name, "dm": r.info.dm_user_id.is_some(), "ts": r.info.last_event_ts, "conversation": suggest::conversation_id(a["tag"].as_str().unwrap_or_default(), r.scope.room_id.as_str())})
        })
        .collect();
    Some(json!({"accounts": accounts.len(), "suggest": index["suggest"] == true, "rows": rows}))
}

/// C ABI: a share from the extension reached `room` of the account `tag` (see `Usage`).
///
/// # Safety
/// Strings valid NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gnobbi_share_record(data_dir: *const c_char, tag: *const c_char, room: *const c_char) {
    let s = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let (dir, tag, room) = (s(data_dir), s(tag), s(room));
    let _ = std::panic::catch_unwind(|| Usage::record(Path::new(&dir), &[share_key(&tag, &room)], now_ms()));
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

/// C ABI of [`read_avatar`].
///
/// # Safety
/// Strings valid NUL-terminated; `out` and `len` valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn gnobbi_share_avatar(data_dir: *const c_char, secret: *const c_char, file: *const c_char, out: *mut *mut u8, len: *mut usize) -> i32 {
    unsafe {
        *out = std::ptr::null_mut();
        *len = 0;
    }
    let s = |p: *const c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let (dir, file) = (s(data_dir), s(file));
    // The passphrase is borrowed, never copied.
    let Ok(secret) = unsafe { CStr::from_ptr(secret) }.to_str() else { return 1 };
    match std::panic::catch_unwind(|| read_avatar(Path::new(&dir), secret, &file)) {
        Ok(Some(png)) => {
            // The layout `gnobbi_nse_free_bytes` frees: a boxed slice.
            let png = png.into_boxed_slice();
            unsafe {
                *len = png.len();
                *out = Box::into_raw(png).cast();
            }
            0
        }
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_engine::share::{Usage, share_key};

    fn room(id: &str, name: &str, ts: Option<u64>, dm: Option<&str>) -> RoomSummary {
        RoomSummary {
            scope: RoomScope { account_id: AccountId::new(7), room_id: RoomId::new(format!("!{id}:t.invalid")) },
            name: name.into(),
            unread: 0,
            info: RoomInfo { own_sent_ts: ts, dm_user_id: dm.map(Into::into), ..Default::default() },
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
        write_index(&dir, &[IndexAccount { tag: "1:1:accounts/1", label: "@a:x.org", rooms: &a, loaded: true, secret: None, avatar: None }, IndexAccount { tag: "2:2:accounts/2", label: "@b:y.org", rooms: &b, loaded: true, secret: None, avatar: None }], true, &HashMap::new()).unwrap();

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
        write_index(&dir, &[], true, &HashMap::new()).unwrap();
        assert!(search(&dir, "").unwrap()["rows"].as_array().unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(search(&dir, "").is_none());
        let mut out = std::ptr::null_mut();
        assert_eq!(unsafe { gnobbi_share_search(d.as_ptr(), q.as_ptr(), &mut out) }, 1);
        assert!(out.is_null());
    }

    #[test]
    fn a_replaced_room_is_neither_listed_nor_suggested_and_its_habits_count_on_the_new_one() {
        let dir = std::env::temp_dir().join(format!("gnobbi-share-upgrade-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let tag = "1:1:accounts/1";
        let link = |id: &str| Some(format!("!{id}:t.invalid"));
        let (mut a, mut b, mut c) = (room("a", "old", Some(1), None), room("b", "middle", None, None), room("c", "new", None, None));
        (a.info.successor, b.info.predecessor, b.info.successor, c.info.predecessor) = (link("b"), link("a"), link("c"), link("b"));
        let other = room("x", "other", Some(9), None);
        let publish = |rooms: &[RoomSummary]| write_index(&dir, &[IndexAccount { tag, label: "@a:x.org", rooms, loaded: true, secret: None, avatar: None }], true, &HashMap::new()).unwrap();
        publish(&[a.clone(), other.clone()]);
        assert!(suggest::suggestion(&dir, tag, "!a:t.invalid").is_some(), "successor not reached: the old room stays");
        Usage::record(&dir, &[share_key(tag, "!a:t.invalid")], now_ms());
        // The middle room is only an invitation: it is not published, the chain must survive that.
        b.info.invited = true;
        let published = publish(&[a.clone(), b, c.clone(), other]);
        assert_eq!(names(&search(&dir, "").unwrap()), [(0, "new".into()), (0, "other".into())]);
        assert_eq!(suggest::suggestion(&dir, tag, "!a:t.invalid"), None);
        assert!(suggest::suggestion(&dir, tag, "!c:t.invalid").is_some());
        assert_eq!(published.gone, Some(vec![suggest::conversation_id(tag, "!a:t.invalid")]), "its donations go");
        assert!(Usage::load(&dir).score(&share_key(tag, "!a:t.invalid"), now_ms()) > 0., "the habit is kept");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rows_carry_the_conversation_identifier_that_resolves_a_tapped_suggestion() {
        let dir = std::env::temp_dir().join(format!("gnobbi-share-resolve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rooms = [room("1", "Anna", Some(1), Some("@anna:x.org"))];
        let accounts = ["1:1:accounts/1", "2:2:accounts/2"].map(|tag| IndexAccount { tag, label: tag, rooms: &rooms, loaded: true, secret: None, avatar: None });
        write_index(&dir, &accounts, true, &HashMap::new()).unwrap();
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
        let account = |tag, rooms, loaded| IndexAccount { tag, label: "l", rooms, loaded, secret: None, avatar: None };
        let id = |tag, n: &str| suggest::conversation_id(tag, &format!("!{n}:t.invalid"));
        let sorted = |mut v: Vec<String>| { v.sort(); v };
        let publish = |accounts: &[IndexAccount], on| sorted(write_index(&dir, accounts, on, &HashMap::new()).unwrap().gone.expect("an index of this format"));

        // No index yet, or one of a version that donated without groups: what it donated cannot be listed, so everything goes.
        assert_eq!(write_index(&dir, &[account(a, &two, true)], true, &HashMap::new()).unwrap().gone, None);
        std::fs::write(dir.join(INDEX_FILE), r#"{"version":1,"accounts":[]}"#).unwrap();
        assert_eq!(write_index(&dir, &[account(a, &two, true)], true, &HashMap::new()).unwrap().gone, None);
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

    const SECRET: &str = "0123456789abcdef0123456789abcdef";

    /// Header of a PNG of `side` px padded to `len` bytes: the publisher looks at nothing else.
    fn png(side: u32, len: usize) -> Vec<u8> {
        let mut p = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        p.extend(side.to_be_bytes());
        p.extend(side.to_be_bytes());
        p.resize(len, 7);
        p
    }

    fn pictured(id: &str, ts: u64, mxc: Option<&str>) -> RoomSummary {
        let mut r = room(id, id, Some(ts), None);
        r.info.avatar = mxc.map(Into::into);
        r
    }

    fn fresh(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gnobbi-share-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir.join(AVATAR_DIR)).map(|d| d.map(|e| e.unwrap().file_name().into_string().unwrap()).collect()).unwrap_or_default()
    }

    fn avatar_of(dir: &Path, room: &str) -> Option<String> {
        search(dir, "").unwrap()["rows"].as_array().unwrap().iter().find(|r| r["name"] == room).unwrap()["avatar"].as_str().map(str::to_owned)
    }

    fn publish(dir: &Path, rooms: &[RoomSummary], loaded: bool, pictures: &[(&str, Vec<u8>)]) -> Published {
        let pictures = pictures.iter().map(|(m, p)| (m.to_string(), p.clone())).collect();
        write_index(dir, &[IndexAccount { tag: "1:1:accounts/1", label: "l", rooms, loaded, secret: Some(SECRET), avatar: None }], true, &pictures).unwrap()
    }

    #[test]
    fn pictures_are_asked_sealed_referenced_and_read_back_through_the_c_abi() {
        let dir = fresh("avatar");
        let rooms = [pictured("1", 2, Some("mxc://s/a")), pictured("2", 1, None)];
        assert_eq!(publish(&dir, &rooms, true, &[]).missing, [("1:1:accounts/1".to_owned(), "mxc://s/a".to_owned())]);
        assert_eq!(avatar_of(&dir, "1"), None, "not arrived yet");

        let picture = png(96, 300);
        assert!(publish(&dir, &rooms, true, &[("mxc://s/a", picture.clone())]).missing.is_empty());
        let file = avatar_of(&dir, "1").expect("referenced by the row");
        assert_eq!(avatar_of(&dir, "2"), None, "a room without a picture");
        assert_eq!(files(&dir), [file.clone()]);
        let sealed = std::fs::read(dir.join(AVATAR_DIR).join(&file)).unwrap();
        assert!(!sealed.windows(4).any(|w| w == b"IHDR"), "no plaintext on disk");
        assert_eq!(read_avatar(&dir, SECRET, &file), Some(picture.clone()));
        assert_eq!(read_avatar(&dir, "another secret, another account", &file), None);
        assert_eq!(read_avatar(&dir, SECRET, "../share-index.json"), None);

        let c = |s: &str| CString::new(s).unwrap();
        let (d, p, f) = (c(dir.to_str().unwrap()), c(SECRET), c(&file));
        let (mut out, mut len) = (std::ptr::null_mut(), 0usize);
        assert_eq!(unsafe { gnobbi_share_avatar(d.as_ptr(), p.as_ptr(), f.as_ptr(), &mut out, &mut len) }, 0);
        assert_eq!(unsafe { std::slice::from_raw_parts(out, len) }, picture);
        unsafe { gnobbi_nse_free_bytes(out, len) };
        assert_eq!(unsafe { gnobbi_share_avatar(d.as_ptr(), p.as_ptr(), c("0").as_ptr(), &mut out, &mut len) }, 1);
        assert!(out.is_null() && len == 0);

        // Published once: no new request, the same file.
        assert!(publish(&dir, &rooms, true, &[]).missing.is_empty());
        assert_eq!(avatar_of(&dir, "1"), Some(file.clone()));
        // A new picture: the old one stays until it arrives, then goes.
        let changed = [pictured("1", 2, Some("mxc://s/b"))];
        assert_eq!(publish(&dir, &changed, true, &[]).missing.len(), 1);
        assert_eq!(avatar_of(&dir, "1"), Some(file.clone()));
        publish(&dir, &changed, true, &[("mxc://s/b", png(64, 200))]);
        let second = avatar_of(&dir, "1").unwrap();
        assert_ne!(second, file);
        assert_eq!(files(&dir), [second]);
        // Removed from the room: nothing is left.
        publish(&dir, &[pictured("1", 2, None)], true, &[]);
        assert_eq!((avatar_of(&dir, "1"), files(&dir).len()), (None, 0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_file_name_of_a_picture_never_changes() {
        let dir = fresh("name");
        publish(&dir, &[pictured("1", 1, Some("mxc://s/a"))], true, &[("mxc://s/a", png(96, 100))]);
        // A different name would rewrite every published picture.
        assert_eq!(files(&dir), ["3899fd23f876af6e9d37172b487b403ed941f06ee5bf7d572d2ace79277db1b7"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_avatar_opens_only_names_of_its_shape_and_bounded_files() {
        let dir = fresh("read");
        publish(&dir, &[pictured("1", 1, Some("mxc://s/a"))], true, &[("mxc://s/a", png(96, 100))]);
        let file = avatar_of(&dir, "1").unwrap();
        let path = dir.join(AVATAR_DIR).join(&file);
        // The same sealed picture under names `write_index` never makes.
        assert_eq!(read_avatar(&dir, SECRET, &format!("../{AVATAR_DIR}/{file}")), None);
        let other = "z".repeat(64);
        std::fs::copy(&path, dir.join(AVATAR_DIR).join(&other)).unwrap();
        assert_eq!(read_avatar(&dir, SECRET, &other), None);
        // Still valid JSON when padded with spaces: only the size cap can refuse it.
        let mut sealed = std::fs::read(&path).unwrap();
        sealed.resize(4 * AVATAR_MAX_BYTES, b' ');
        std::fs::write(&path, &sealed).unwrap();
        assert!(read_avatar(&dir, SECRET, &file).is_some());
        sealed.push(b' ');
        std::fs::write(&path, &sealed).unwrap();
        assert_eq!(read_avatar(&dir, SECRET, &file), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_name_from_the_index_that_is_not_a_picture_name_is_dropped() {
        let dir = fresh("kept");
        std::fs::write(dir.join(INDEX_FILE), r#"{"version":1,"suggest":true,"accounts":[{"tag":"1:1:accounts/1","label":"l","avatar":"../share-index.json","rooms":[{"id":"!1:t.invalid","name":"Anna","ts":1,"dm":null,"avatar":"../share-index.json"}]}]}"#).unwrap();
        publish(&dir, &[], false, &[]);
        let row = search(&dir, "").unwrap()["rows"][0].clone();
        assert!(row["avatar"].is_null() && row["account_avatar"].is_null(), "{row}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn what_is_published_is_readable_by_the_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = fresh("mode");
        publish(&dir, &[pictured("1", 1, Some("mxc://s/a"))], true, &[("mxc://s/a", png(96, 100))]);
        let mode = |p: std::path::PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let avatars = dir.join(AVATAR_DIR);
        assert_eq!((mode(dir.join(INDEX_FILE)), mode(avatars.join(&files(&dir)[0])), mode(avatars)), (0o600, 0o600, 0o700));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_picture_on_its_way_keeps_its_place_under_the_cap() {
        let dir = fresh("awaited");
        let last = AVATAR_MAX_COUNT as u64;
        let many: Vec<_> = (0..=last).map(|i| pictured(&i.to_string(), i, Some(if i == last { "mxc://s/late" } else { "mxc://s/a" }))).collect();
        publish(&dir, &many, true, &[("mxc://s/a", png(96, 100))]);
        assert_eq!(files(&dir).len(), AVATAR_MAX_COUNT - 1);
        assert_eq!(avatar_of(&dir, "0"), None, "the awaited one holds the place");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn size_and_count_caps() {
        let dir = fresh("caps");
        let two = [pictured("side", 2, Some("mxc://s/side")), pictured("bytes", 1, Some("mxc://s/bytes"))];
        let refused = publish(&dir, &two, true, &[("mxc://s/side", png(97, 100)), ("mxc://s/bytes", png(96, AVATAR_MAX_BYTES + 1))]);
        assert!(refused.missing.is_empty(), "a picture over the caps is not asked again");
        assert_eq!((avatar_of(&dir, "side"), avatar_of(&dir, "bytes"), files(&dir).len()), (None, None, 0));
        let mut other = png(96, 100);
        other[..4].copy_from_slice(b"JFIF");
        publish(&dir, &two, true, &[("mxc://s/side", other)]);
        assert_eq!(files(&dir).len(), 0, "only a PNG is published");

        let many: Vec<_> = (0..AVATAR_MAX_COUNT as u64 + 3).map(|i| pictured(&i.to_string(), i, Some("mxc://s/a"))).collect();
        let got = publish(&dir, &many, true, &[("mxc://s/a", png(96, 100))]);
        assert!(got.missing.is_empty());
        assert_eq!(files(&dir).len(), AVATAR_MAX_COUNT);
        assert_eq!(avatar_of(&dir, "2"), None, "the least recently active have none");
        assert!(avatar_of(&dir, "3").is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pictures_go_with_the_room_the_account_and_as_orphans() {
        let dir = fresh("wipe");
        let tag = "1:1:accounts/1";
        let sealed = dir.join(gnobbi_nse::store_path(tag).unwrap()).join("session.sealed");
        std::fs::create_dir_all(sealed.parent().unwrap()).unwrap();
        std::fs::write(&sealed, b"x").unwrap();
        let rooms = [pictured("1", 2, Some("mxc://s/a")), pictured("2", 1, Some("mxc://s/b"))];
        let both = [("mxc://s/a", png(96, 100)), ("mxc://s/b", png(96, 100))];
        publish(&dir, &rooms, true, &both);
        assert_eq!(files(&dir).len(), 2);
        // App start, list not there yet: rows and pictures stay. Same for an account not known yet.
        publish(&dir, &[], false, &[]);
        write_index(&dir, &[], true, &HashMap::new()).unwrap();
        assert_eq!((files(&dir).len(), avatar_of(&dir, "1").is_some()), (2, true));
        // Left room, and a leftover nobody references.
        std::fs::write(dir.join(AVATAR_DIR).join("leftover.tmp"), b"x").unwrap();
        publish(&dir, &rooms[..1], true, &[]);
        assert_eq!(files(&dir), [avatar_of(&dir, "1").unwrap()]);
        // Logout: the sealed session is gone.
        std::fs::remove_file(&sealed).unwrap();
        write_index(&dir, &[], false, &HashMap::new()).unwrap();
        assert!(files(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn index_order_keeps_tags_own_sends_and_usage_and_gives_pictures_in_that_order() {
        let dir = fresh("order");
        let tag = "1:1:accounts/1";
        let mut many: Vec<_> = (0..AVATAR_MAX_COUNT as u64 + 3).map(|i| pictured(&i.to_string(), 100 + i, Some("mxc://s/a"))).collect();
        // The three that the last activity alone would leave without a picture: pinned, usual, and one only received into.
        many[0].info.tags = vec!["m.favourite".into()];
        many[0].info.favourite_order = Some(0.5f64.to_bits());
        many[1].info.own_sent_ts = None;
        many[2].info.tags = vec!["m.lowpriority".into()];
        many[2].info.own_sent_ts = Some(10_000);
        let usual = share_key(tag, many[1].scope.room_id.as_str());
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        Usage::record(&dir, &[usual.clone(), share_key(tag, "!left:t.invalid")], now);
        publish(&dir, &many, true, &[("mxc://s/a", png(96, 100))]);
        let got: Vec<String> = search(&dir, "").unwrap()["rows"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap().to_owned()).collect();
        assert_eq!((&got[..3], got.last().unwrap().as_str()), (&["0".to_owned(), "1".to_owned(), "102".to_owned()][..], "2"));
        assert!(avatar_of(&dir, "0").is_some() && avatar_of(&dir, "1").is_some(), "pinned and usual have their picture");
        assert_eq!(avatar_of(&dir, "2"), None, "low priority is last, also for pictures");
        // A left room is forgotten by the usage file too.
        let kept = std::fs::read_to_string(dir.join(matrix_engine::share::USAGE_FILE)).unwrap();
        assert!(kept.contains(&usual) && !kept.contains(&share_key(tag, "!left:t.invalid")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_account_picture_is_sealed_referenced_by_its_rows_and_survives_the_sweep() {
        let dir = fresh("own");
        let rooms = [pictured("1", 1, None)];
        let account = |avatar| [IndexAccount { tag: "1:1:accounts/1", label: "l", rooms: &rooms, loaded: true, secret: Some(SECRET), avatar }];
        let missing = write_index(&dir, &account(Some("mxc://s/me")), true, &HashMap::new()).unwrap().missing;
        assert_eq!(missing, [("1:1:accounts/1".to_owned(), "mxc://s/me".to_owned())]);
        let pictures = HashMap::from([("mxc://s/me".to_owned(), png(96, 100))]);
        write_index(&dir, &account(Some("mxc://s/me")), true, &pictures).unwrap();
        let row = search(&dir, "").unwrap()["rows"][0].clone();
        let file = row["account_avatar"].as_str().expect("on the row").to_owned();
        assert_eq!(read_avatar(&dir, SECRET, &file), Some(png(96, 100)));
        assert_eq!(files(&dir), [file]);
        write_index(&dir, &account(None), true, &HashMap::new()).unwrap();
        assert!(files(&dir).is_empty() && search(&dir, "").unwrap()["rows"][0]["account_avatar"].is_null());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_index_without_the_field_still_reads() {
        let dir = fresh("old");
        std::fs::write(dir.join(INDEX_FILE), r#"{"version":1,"suggest":true,"accounts":[{"tag":"1:1:accounts/1","label":"l","rooms":[{"id":"!1:t.invalid","name":"Anna","ts":1,"dm":null}]}]}"#).unwrap();
        assert_eq!(avatar_of(&dir, "Anna"), None);
        assert!(suggest::suggestion(&dir, "1:1:accounts/1", "!1:t.invalid").is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
