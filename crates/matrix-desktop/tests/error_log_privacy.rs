//! Privacy of the local error log, end to end: events go through the real `tracing` layer / panic hook and the test
//! reads the FILES on disk (not the in-memory text). One process, one shared dir, tests serialised by `guard()`.
use matrix_desktop::error_log;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};
use tracing_subscriber::layer::SubscriberExt;

fn dir() -> &'static PathBuf {
    static D: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    &D.get_or_init(|| {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().to_owned();
        error_log::init(&p);
        (t, p)
    })
    .1
}

fn guard() -> MutexGuard<'static, ()> {
    static M: Mutex<()> = Mutex::new(());
    let g = M.lock().unwrap_or_else(|e| e.into_inner());
    dir();
    error_log::clear();
    g
}

/// Everything in the data dir, concatenated: what a user could attach.
fn on_disk() -> String {
    let mut all = String::new();
    for e in std::fs::read_dir(dir()).unwrap() {
        all.push_str(&std::fs::read_to_string(e.unwrap().path()).unwrap_or_default());
    }
    all
}

fn with_layer(f: impl FnOnce()) {
    tracing::subscriber::with_default(tracing_subscriber::registry().with(error_log::layer()), f);
}

/// Sixty copies of a line: more than one event keeps, so the block around them is cut open.
macro_rules! sixty {
    ($l:literal) => {
        concat!($l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l, $l)
    };
}

/// (label, text that must never reach the disk, the surrounding message)
const SECRETS: &[(&str, &str, &str)] = &[
    ("message body", "Tartufo77nelforno", "send failed body=\"ciao, la password del wifi è Tartufo77nelforno\""),
    ("formatted body", "GrassettoSegreto", "send failed formatted_body=\"<b>GrassettoSegreto</b>\""),
    ("room name", "FamigliaRossiPrivata", "join failed room_name=\"FamigliaRossiPrivata\""),
    ("room name (debug)", "ClubDelloScacco", "bad room RoomInfo { name: Some(\"ClubDelloScacco\"), topic: None }"),
    ("display name", "GiuliaBianchiNome", "profile failed display_name=Some(\"GiuliaBianchiNome\")"),
    ("display name (debug struct)", "OrazioCurzio", "Profile { displayname: Some(\"OrazioCurzio\"), avatar: None }"),
    ("mxid", "@giulia.bianchi:matrix.privato.example", "invite failed for @giulia.bianchi:matrix.privato.example in the room"),
    ("mxid in key", "@marco:casa.example", "sync failed user_id=@marco:casa.example"),
    ("room alias", "#segreta:casa.example", "resolve failed #segreta:casa.example"),
    ("room id", "AbCdEfGhIjKlMnOpQrSt", "no room !AbCdEfGhIjKlMnOpQrSt:matrix.privato.example"),
    ("event id", "Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0Fe", "decrypt failed for $Zx9Yw8Vu7Ts6Rq5Po4Nm3Lk2Ji1Hg0Fe"),
    ("access token key", "syt_QWERTYuiop1234", "request failed access_token=syt_QWERTYuiop1234"),
    ("bare long token", "syt_bGl2ZXRva2VuMTIzNDU2Nzg5MDEyMzQ1Njc4OTAx", "unauthorized, sent syt_bGl2ZXRva2VuMTIzNDU2Nzg5MDEyMzQ1Njc4OTAx to server"),
    ("bearer", "MyBearerCredential", "401 Authorization: Bearer MyBearerCredential"),
    ("recovery key", "EsTc 1abc 2def 3ghi", "restore failed recovery_key=\"EsTc 1abc 2def 3ghi\""),
    ("encryption key", "YWJjZGVmZ2hpamtsbW5vcA", "import failed room_key=YWJjZGVmZ2hpamtsbW5vcA"),
    ("bare base64 key", "dGhpcy1pcy1hLXNlY3JldC1rZXktMTIzNDU2Nzg5MA", "bad key dGhpcy1pcy1hLXNlY3JldC1rZXktMTIzNDU2Nzg5MA given"),
    ("password", "hunter2hunter2", "login failed password=hunter2hunter2"),
    ("password (debug)", "Pa55Phrase", "login failed LoginInfo { passphrase: \"Pa55Phrase\" }"),
    ("url credentials", "alice:s3cretPW", "connect failed https://alice:s3cretPW@matrix.privato.example/_matrix"),
    ("url token in query", "TOKENinQUERY99", "GET https://matrix.privato.example/_matrix/media?access_token=TOKENinQUERY99 failed"),
    ("url token (second param)", "SecondParamTok", "GET https://h.example/x?a=1&token=SecondParamTok failed"),
    ("email", "mario.rossi@posta.example", "notify failed for mario.rossi@posta.example"),
    ("phone intl", "333 123 4567", "lookup failed +39 333 123 4567"),
    ("phone local", "02 1234 5678", "lookup failed (02) 1234-5678 and 02 1234 5678"),
    ("home folder", "aliceprivata", "open failed /Users/aliceprivata/Library/app.db"),
    ("media file name", "vacanze_segrete.jpg", "upload failed filename=\"vacanze_segrete.jpg\""),
    ("search query", "termineprivato", "search failed query=\"termineprivato\""),
    ("json content object", "come stai", r#"bad event failed {"content":{"body":"ciao mario, come stai","msgtype":"m.text"}}"#),
    ("json file key", "SEGRETOK", r#"failed {"file":{"key":{"alg":"A256CTR","k":"SEGRETOK","kty":"oct"}}}"#),
    ("unquoted multiword body", "come stai", "send failed body=ciao come stai room=!abcdefghijklmnop:x.it"),
    ("unquoted multiword name", "Rossi", "profile failed display_name=Mario Rossi"),
    ("escaped json", "segreto mio", r#"failed error="bad json {\"body\":\"segreto mio\"}""#),
    ("list value", "secondo", r#"failed names=["primo", "secondo"]"#),
    ("camelCase token", "abcTOKENdef", "failed accessToken=abcTOKENdef"),
    ("long token without digits", "abcdefghijklmnopqrstuvwxyzABCDEFGHIJ", "failed: sent abcdefghijklmnopqrstuvwxyzABCDEFGHIJ to server"),
    ("mxid localhost in path", "mario", "failed GET /_matrix/client/v3/profile/@mario:localhost/displayname"),
    ("mxid glued", "mario", "failed user:@mario:localhost"),
    ("windows home with space", "Rossi", r"failed open C:\Users\Marco Rossi\AppData\x.db"),
    ("field glued to a url", "dopoUrl segreto", "send failed u=https://h.it/x,body=ciao dopoUrl segreto"),
    ("serde string", "serde corpo segreto", "failed invalid type: string \"serde corpo segreto\", expected u64"),
    ("serde string escaped", "serde annidato segreto", r#"failed error=Error("invalid type: string \"serde annidato segreto\", expected u64", line: 1)"#),
    ("serde variant", "variante segreta", "failed unknown variant `variante segreta`, expected `a`"),
    ("windows home escaped", "Rossi", r"failed open C:\\Users\\Marco Rossi\\AppData"),
    ("list cut by the line limit", "nome in lista", concat!("sync failed names=[\n", sixty!("    \"nome in lista\",\n"), "]")),
    ("pretty Debug cut by the line limit", "corpo in blocco", concat!("decode failed event: Raw {\n    content: [\n", sixty!("        \"corpo in blocco\",\n"), "    ],\n}")),
    ("unclosed quote in a block", "riga SEGRETA", "failed names=[\"uno\n\"riga SEGRETA\", \"tre\"]"),
];

#[test]
fn every_secret_kind_stays_off_the_disk_via_tracing_warn_and_error() {
    let _g = guard();
    with_layer(|| {
        for (_, _, msg) in SECRETS {
            tracing::warn!("{msg}");
            tracing::error!("{msg}");
        }
    });
    let disk = on_disk();
    assert!(disk.contains("failed"), "nothing was written: {disk}");
    let leaks: Vec<_> = SECRETS.iter().filter(|(_, s, _)| disk.contains(s)).map(|(l, s, _)| format!("{l}: {s}")).collect();
    assert!(leaks.is_empty(), "LEAKS {leaks:#?}\n{disk}");
}

#[test]
fn secrets_nested_in_error_chains_and_fields_stay_off_the_disk() {
    let _g = guard();
    #[derive(Debug)]
    #[allow(dead_code)]
    struct Inner {
        body: String,
        sender: String,
    }
    #[derive(Debug)]
    #[allow(dead_code)]
    struct Outer {
        cause: Inner,
        note: Option<String>,
    }
    let e = Outer { cause: Inner { body: "NestedBodySegreto".into(), sender: "@nested:privato.example".into() }, note: Some("room !NestedRoomIdAbcdefgh:privato.example".into()) };
    with_layer(|| {
        tracing::error!(error = ?e, password = "NestedPw12345", "outer: send failed: inner: decrypt: body=\"NestedBodyDue\" for user=@nested2:privato.example");
        tracing::warn!(target: "matrix_sdk::room", room_name = "NestedRoomName", ?e, "retry");
    });
    let disk = on_disk();
    for gone in ["NestedBodySegreto", "@nested:", "NestedRoomIdAbcdefgh", "NestedPw12345", "NestedBodyDue", "@nested2", "NestedRoomName", "privato.example"] {
        assert!(!disk.contains(gone), "LEAK: {gone}\n{disk}");
    }
    assert!(disk.contains("send failed"), "{disk}");
}

#[test]
fn full_room_and_event_ids_are_cut_to_prefix_and_suffix() {
    let _g = guard();
    with_layer(|| tracing::warn!("gone !AbCdEfGhIjKlMnOpQrSt:srv.example and $0123456789abcdefABCDEF"));
    let disk = on_disk();
    assert!(disk.contains("!AbCd…QrSt") && disk.contains("$0123…CDEF"), "{disk}");
    assert!(!disk.contains("EfGhIjKlMnOp") && !disk.contains("456789abcdefAB"), "{disk}");
}

#[test]
fn panic_message_is_filtered_and_written_before_the_panic_unwinds() {
    let _g = guard();
    let r = std::panic::catch_unwind(|| {
        let who = "@panicuser:privato.example";
        panic!("boom body=\"PanicBodySegreto\" room_name=\"PanicRoom\" {who} token=PanicTok12345 mail p@posta.example !PanicRoomIdAbcdefgh:privato.example");
    });
    assert!(r.is_err());
    // catch_unwind returned: the hook already ran, the line is on the disk.
    let disk = on_disk();
    assert!(disk.contains("PANIC") && disk.contains("boom"), "{disk}");
    for gone in ["PanicBodySegreto", "PanicRoom\"", "@panicuser", "PanicTok12345", "p@posta", "PanicRoomIdAbcdefgh", "privato.example"] {
        assert!(!disk.contains(gone), "LEAK: {gone}\n{disk}");
    }
    // a String payload (formatted panic) and a non-string payload do not break the hook
    let _ = std::panic::catch_unwind(|| panic!("{}", "StringPayloadSecret@x.example"));
    let _ = std::panic::catch_unwind(|| std::panic::panic_any(42u8));
    let disk = on_disk();
    assert!(!disk.contains("StringPayloadSecret@x.example") && disk.matches("PANIC").count() >= 3, "{disk}");
}

#[test]
fn backtick_quoted_text_of_a_panic_stays_off_the_disk() {
    let _g = guard();
    let _ = std::panic::catch_unwind(|| panic!("byte index 5 is not a char boundary of `ciao segretissimo`"));
    let disk = on_disk();
    assert!(disk.contains("char boundary") && !disk.contains("segretissimo"), "{disk}");
}

#[test]
fn media_content_never_lands_in_the_log() {
    let _g = guard();
    let blob = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAQH0o9wAAAABJRU5ErkJggg==";
    with_layer(|| tracing::error!("thumbnail failed {blob} caption=\"FotoDiMiaMoglie\" filename=\"IMG_0001.heic\""));
    let disk = on_disk();
    assert!(!disk.contains("iVBORw0KGgo") && !disk.contains("FotoDiMiaMoglie") && !disk.contains("IMG_0001"), "{disk}");
    assert!(disk.len() < 1000, "an event with media stays small: {}", disk.len());
}

#[test]
fn size_cap_rotation_permissions_and_location_hold_under_load() {
    let _g = guard();
    with_layer(|| {
        for i in 0..400 {
            tracing::warn!("event {i:04} {}", "payload ".repeat(1200)); // > MAX_EVENT_BYTES: also exercises the per-event cut
        }
    });
    let names: Vec<_> = std::fs::read_dir(dir()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert!(names.len() <= 2 && names.iter().all(|n| n.starts_with("error-log.")), "only the ring files live in the data dir: {names:?}");
    assert_eq!(names.len(), 2, "rotation happened: {names:?}");
    let total: u64 = names.iter().map(|n| std::fs::metadata(dir().join(n)).unwrap().len()).sum();
    assert!(total < 800 * 1024, "two files stay under ~768 KiB, got {total}");
    let log = error_log::read_log().unwrap();
    assert!(log.contains("event 0399") && !log.contains("event 0000"), "newest kept, oldest dropped");
    #[cfg(unix)]
    for n in &names {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir().join(n)).unwrap().permissions().mode() & 0o777, 0o600, "{n}");
    }
}

#[test]
fn empty_log_gives_none_and_copy_log_text_is_empty_then_full() {
    let _g = guard();
    // «Copy log» copies `read_log().unwrap_or_default()`; «Send feedback» attaches only when it is `Some`.
    assert!(error_log::read_log().is_none());
    assert_eq!(error_log::read_log().unwrap_or_default(), "");
    error_log::clear(); // clearing an empty log is harmless
    with_layer(|| {
        tracing::info!("not an error");
        tracing::debug!("not an error either");
    });
    assert!(error_log::read_log().is_none(), "info/debug are not recorded");
    with_layer(|| tracing::error!("real failure body=\"CopySecret\""));
    let copied = error_log::read_log().unwrap_or_default();
    assert!(copied.starts_with("Gnobbi ") && copied.contains("Platform:") && copied.contains("real failure"), "{copied}");
    assert!(!copied.contains("CopySecret"));
    error_log::clear();
    assert!(error_log::read_log().is_none() && on_disk().is_empty());
}

#[test]
fn the_filter_is_applied_before_writing_not_only_on_read() {
    // If `redact` were dropped from the write path, the raw bytes on disk would contain the secret even if read_log looked clean.
    let _g = guard();
    with_layer(|| tracing::error!("x password=RawOnDiskPw1"));
    assert!(!on_disk().contains("RawOnDiskPw1"));
    assert_eq!(error_log::redact("password=RawOnDiskPw1"), "password=<redacted>");
}
