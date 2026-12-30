//! «Message preview» and the iOS notification extension: the app saves the setting, the extension's real C entry point
//! (what NotificationService.swift calls) composes the push from a loopback homeserver.
use gnobbi_nse::{CALL_FILTER_FILE, CallFilter};
use matrix_desktop::{AppDirs, Preferences};
use matrix_sdk_store_encryption::StoreCipher;
use std::ffi::{CStr, CString};
use std::io::{Read, Write};

const TEXT: &str = "secret lunch plans";

fn homeserver() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let got = s.read(&mut buf).unwrap_or(0);
            let path = String::from_utf8_lossy(&buf[..got]).split(' ').nth(1).unwrap_or("").to_owned();
            let (status, body) = if path.contains("/versions") {
                ("200 OK", r#"{"versions":["v1.11"]}"#.to_owned())
            } else if path.contains("/event/") {
                ("200 OK", format!(r#"{{"type":"m.room.message","event_id":"$e","room_id":"!r:h","sender":"@ann:h","origin_server_ts":1,"content":{{"msgtype":"m.text","body":"{TEXT}"}}}}"#))
            } else {
                ("404 Not Found", r#"{"errcode":"M_NOT_FOUND","error":"no"}"#.to_owned())
            };
            let _ = s.write_all(format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    url
}

/// Separate config and data folders, as on iOS (app container / App Group), with one signed-in account in data.
fn account() -> (tempfile::TempDir, AppDirs) {
    let root = tempfile::tempdir().unwrap();
    let dirs = AppDirs { config: root.path().join("cfg"), data: root.path().join("group"), cache: root.path().join("cache") };
    let dir = dirs.data.join("profile/account-1");
    std::fs::create_dir_all(&dir).unwrap();
    let cipher = StoreCipher::new().unwrap();
    let session = serde_json::json!({"user_id": "@me:h", "device_id": "DEV", "access_token": "tok"});
    let payload = cipher.encrypt_value(&serde_json::json!({"account": 1, "value": {"homeserver": homeserver(), "session": session}})).unwrap();
    let record = serde_json::json!({"version": 1, "cipher": cipher.export("pw").unwrap(), "payload": payload});
    std::fs::write(dir.join("session.sealed"), serde_json::to_vec(&record).unwrap()).unwrap();
    (root, dirs)
}

/// The JSON the Swift shell gets; None = it keeps the server's generic «New message».
fn push(dirs: &AppDirs) -> Option<String> {
    let c = |s: &str| CString::new(s).unwrap();
    let (data, tag, pass, room, event) = (c(dirs.data.to_str().unwrap()), c("1:1:profile"), c("pw"), c("!r:h"), c("$e"));
    let (mut out, mut avatar, mut len) = (std::ptr::null_mut(), std::ptr::null_mut(), 0usize);
    // SAFETY: valid NUL-terminated strings and out pointers; both outputs are freed with their own functions.
    unsafe {
        let rc = gnobbi_nse::gnobbi_nse_fetch(data.as_ptr(), tag.as_ptr(), pass.as_ptr(), room.as_ptr(), event.as_ptr(), &mut out, &mut avatar, &mut len, &mut std::ptr::null_mut(), &mut 0);
        gnobbi_nse::gnobbi_nse_free_bytes(avatar, len);
        if rc != 0 {
            return None;
        }
        let json = CStr::from_ptr(out).to_string_lossy().into_owned();
        gnobbi_nse::gnobbi_nse_free(out);
        Some(json)
    }
}

#[test]
fn the_push_carries_the_text_only_with_the_preview_on() {
    let (_root, dirs) = account();
    for on in [true, false, true] {
        Preferences::update(&dirs, |p| p.message_preview = on).unwrap();
        let shown = push(&dirs);
        assert_eq!(shown.as_deref().is_some_and(|j| j.contains(TEXT)), on, "preview {on}: {shown:?}");
    }
}

/// Switched off by an earlier build, which told the extension nothing: the next launch does.
#[test]
fn a_preview_already_off_reaches_the_extension_at_launch() {
    let (_root, dirs) = account();
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(dirs.config.join("settings.json"), r#"{"settings_version": 1, "message_preview": false}"#).unwrap();
    matrix_desktop::push::init(&dirs);
    assert_eq!(push(&dirs), None);
}

/// «Receive calls» reaches the extension with the save.
#[test]
fn the_call_filter_reaches_the_extension_on_save() {
    let (_root, dirs) = account();
    for receive in [false, true] {
        Preferences::update(&dirs, |p| p.receive_calls = receive).unwrap();
        assert_eq!(CallFilter::read(&dirs.data), CallFilter { receive });
    }
    assert!(!dirs.data.join(CALL_FILTER_FILE).exists(), "the default leaves no file");
    // The restriction goes first: if the extension cannot be told, the setting is not saved.
    std::fs::create_dir(dirs.data.join(CALL_FILTER_FILE)).unwrap();
    assert!(Preferences::update(&dirs, |p| p.receive_calls = false).is_err());
    assert!(Preferences::load(&dirs).receive_calls);
}

/// A saved «Contacts only» (a setting that no longer exists) means «Receive calls» as it was: on unless switched off.
#[test]
fn a_saved_contacts_only_choice_becomes_receive() {
    for (saved, receive) in [
        (r#"{"settings_version": 1, "calls_contacts_only": true}"#, true),
        (r#"{"settings_version": 1, "receive_calls": true, "calls_contacts_only": true}"#, true),
        (r#"{"settings_version": 1, "receive_calls": false, "calls_contacts_only": true}"#, false),
    ] {
        let (_root, dirs) = account();
        std::fs::create_dir_all(&dirs.config).unwrap();
        std::fs::write(dirs.config.join("settings.json"), saved).unwrap();
        Preferences::update(&dirs, |_| {}).unwrap();
        let filter = Preferences::load(&dirs).call_filter();
        assert_eq!(filter == CallFilter::default(), receive, "{saved}");
        assert_eq!(CallFilter::read(&dirs.data), filter, "{saved}");
        assert_eq!(dirs.data.join(CALL_FILTER_FILE).exists(), !receive, "{saved}");
    }
}

/// Calls already restricted by a build that did not tell the extension: the launch mirrors it.
#[test]
fn a_call_filter_already_set_reaches_the_extension_at_launch() {
    let (_root, dirs) = account();
    Preferences::update(&dirs, |p| p.receive_calls = false).unwrap();
    std::fs::remove_file(dirs.data.join(CALL_FILTER_FILE)).unwrap();
    matrix_desktop::push::init(&dirs);
    assert_eq!(CallFilter::read(&dirs.data), CallFilter { receive: false });
}
