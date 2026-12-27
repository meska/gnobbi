//! Hostile inputs for the error log privacy filter. All data is invented. One test per category so each failure
//! lists exactly what leaked.
use matrix_desktop::error_log;
use tracing_subscriber::layer::SubscriberExt;

/// (label, text that must not survive, the logged text)
type Case = (&'static str, &'static str, &'static str);

fn check(cases: &[Case]) {
    let leaks: Vec<String> = cases
        .iter()
        .filter_map(|(label, secret, msg)| {
            let out = error_log::redact(msg);
            out.to_lowercase().contains(&secret.to_lowercase()).then(|| format!("{label}: {out:?}"))
        })
        .collect();
    assert!(leaks.is_empty(), "{} of {} leak:\n{}", leaks.len(), cases.len(), leaks.join("\n"));
}

#[test]
fn matrix_ids_do_not_survive() {
    check(&[
        ("plain", "finto", "invite failed for @finto:example.org"),
        ("upper case", "finto", "INVITE FAILED FOR @FINTO:EXAMPLE.ORG"),
        ("after a label", "finto", "failed user=@Finto:Example.org."),
        ("angle brackets", "finto", "sender <@finto:example.org> rejected"),
        ("guillemets", "finto", "sender «@finto:example.org» rejected"),
        ("em dash glued", "finto", "rejected—@finto:example.org"),
        ("unicode localpart and domain", "fìntò", "invite failed @fìntò:esémpio.org"),
        ("url path encoded", "finto", "GET https://hs.example/_matrix/client/v3/profile/%40finto%3Aexample.org 404"),
        ("url path encoded lower hex", "finto", "GET https://hs.example/profile/%40finto%3aexample.org 404"),
        ("url path double encoded", "finto", "GET https://hs.example/profile/%2540finto%253Aexample.org 404"),
        ("relative request path encoded", "finto", "request /_matrix/client/v3/profile/%40finto%3Aexample.org failed"),
        ("url query", "finto", "GET https://hs.example/x?user_id=%40finto%3Aexample.org failed"),
        ("stack frame", "finto", "panic\n   0: invite::{{closure}}\n             with @finto:example.org\n   1: main"),
        ("debug string", "finto", r#"Error { user: OwnedUserId("@finto:example.org") }"#),
    ]);
}

#[test]
fn tokens_and_keys_do_not_survive() {
    check(&[
        ("bearer", "FINTOtok1", "401 Bearer FINTOtok1"),
        ("bearer upper", "FINTOtok2", "401 AUTHORIZATION: BEARER FINTOtok2"),
        ("bearer two spaces", "FINTOtok3", "Authorization:  Bearer  FINTOtok3"),
        ("bearer on the next line", "FINTOtok4", "Authorization: Bearer\n    FINTOtok4"),
        ("bearer with colon", "FINTOtok5", "header Bearer: FINTOtok5"),
        ("header tuple", "FINTOtok6", r#"headers: [("authorization", "Bearer FINTOtok6")]"#),
        ("header map", "FINTOtok7", r#"{"Authorization":"Bearer FINTOtok7"}"#),
        ("url encoded bearer", "FINTOtok8", "GET https://hs.example/x/Bearer%20FINTOtok8 failed"),
        ("upper case key", "FINTOtok9", "failed ACCESS_TOKEN=FINTOtok9"),
        ("dashed key", "FINTOtokA", "failed Access-Token: FINTOtokA"),
        ("refresh token", "FINTOtokB", "failed refresh_token=FINTOtokB"),
        ("login token", "FINTOtokC", "sso failed loginToken=FINTOtokC"),
        ("api key", "FINTOtokD", "failed apiKey=FINTOtokD"),
        ("encoded query in relative path", "FINTOtokE", "failed /_matrix/media?access_token%3DFINTOtokE"),
        ("url fragment", "FINTOtokF", "redirect https://hs.example/cb#access_token=FINTOtokF failed"),
        ("url query upper scheme", "FINTOtokG", "GET HTTPS://hs.example/x?ACCESS_TOKEN=FINTOtokG failed"),
        ("bare synapse token", "syt_FINTO", "rejected syt_FINTO_finto_0AbC1d by server"),
        ("short fake api key", "sk-FINTO", "rejected sk-FINTO1234abcd by server"),
        ("stack frame", "FINTOtokH", "boom\n   3: send(token: \"FINTOtokH\")\n   4: main"),
        ("unicode neighbours", "FINTOtokI", "errore città — token=FINTOtokI — riprova"),
    ]);
}

#[test]
fn filesystem_paths_do_not_survive() {
    check(&[
        ("mac home", "fintoutente", "open /Users/fintoutente/Library/app.db failed"),
        ("linux home", "fintoutente", "open /home/fintoutente/.config/gnobbi/x failed"),
        ("home with a space and accents", "Rossi", "open /Users/Fìnto Rossi/app.db failed"),
        ("windows lower case", "fintoutente", r"open c:\users\fintoutente\AppData\x failed"),
        ("url encoded home", "fintoutente", "open file%3A%2F%2F%2FUsers%2Ffintoutente%2Fx failed"),
        ("root home", "/root/.config", "open /root/.config/gnobbi/x failed"),
        ("ios container", "/var/mobile", "open /var/mobile/Containers/Data/Application/FINTO-UUID/x failed"),
        ("android data", "/data/user/0", "open /data/user/0/net.meskatech.gnobbi/files/x failed"),
        ("mac volume", "DiscoFinto", "open /Volumes/DiscoFinto/foto/x failed"),
        ("tmp", "/tmp/cartellafinta", "open /tmp/cartellafinta/x failed"),
        ("file url", "/opt/fintaditta", "open file:///opt/fintaditta/x failed"),
        ("windows other drive", "DatiFinti", r"open D:\DatiFinti\x.db failed"),
        ("stack frame", "/home/fintoutente", "panic\n   at /home/fintoutente/.cargo/registry/src/x/lib.rs:1"),
    ]);
}

#[test]
fn message_contents_do_not_survive() {
    check(&[
        ("upper case key", "ananas", r#"failed BODY="ananas""#),
        ("colon and unicode", "ananas", "failed Body: «ananas» 🍍 città"),
        ("multiline quoted", "ananas", "failed body=\"prima riga\nananas\" room=x"),
        ("multiline unquoted", "ananas", "failed body=prima riga\nananas seconda riga"),
        ("rust debug", "ananas", r#"TextMessageEventContent { body: "ananas", formatted: None }"#),
        ("message field", "ananas", r#"send failed message="ananas""#),
        ("msg field", "ananas", r#"send failed msg="ananas""#),
        ("plain_body field", "ananas", r#"send failed plain_body="ananas""#),
        ("pretty json", "ananas", "bad event {\n  \"content\": {\n    \"msgtype\": \"m.text\",\n    \"body\": \"ananas\"\n  }\n}"),
        ("url query", "ananas", "GET https://hs.example/search?body=ciao%20ananas failed"),
    ]);
}

/// The ring is global, and the panic hook drops its event while another thread holds it: one test at a time.
fn start_log() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let guard = ONE.lock().unwrap_or_else(|e| e.into_inner());
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let d = tempfile::tempdir().unwrap();
        error_log::init(d.path());
        d
    });
    guard
}

/// The same through the real `tracing` layer, then through what «Copy log» and «Send feedback» read.
#[test]
fn the_text_that_leaves_the_app_is_clean() {
    let _g = start_log();
    tracing::subscriber::with_default(tracing_subscriber::registry().with(error_log::layer()), || {
        tracing::error!(path = ?std::path::Path::new("/Volumes/DiscoFinto/x"), user = %"@FINTO:Example.org", "send failed\nAuthorization: Bearer\nFINTOtok4 body=prima\nananas");
    });
    let log = error_log::read_log().expect("the event was recorded");
    assert!(log.contains("send failed"), "{log}");
    let leaks: Vec<_> = ["@FINTO", "DiscoFinto", "FINTOtok4", "ananas"].into_iter().filter(|s| log.contains(s)).collect();
    assert!(leaks.is_empty(), "leaked {leaks:?} in:\n{log}");
}

#[test]
fn unquoted_values_go_to_the_end_of_the_event() {
    check(&[
        ("field inside the value", "ananas", "send failed body=ciao a=1 ananas e pere room=x"),
        ("field inside the next line", "ananas", "failed body=riga1\nriga2 x=1 ananas"),
    ]);
}

#[test]
fn multiline_values_are_removed_whole() {
    check(&[
        ("pretty debug secret", "FINTOpw6", "Login {\n    password: Zeroizing(\n        \"FINTOpw6\",\n    ),\n}"),
        ("pretty debug body", "ananas", "Content {\n    body: Text(\n        \"ananas\",\n    ),\n}"),
        ("colon multiline", "ananas", "failed body: prima riga\nananas seconda riga"),
        ("words before a bracket", "ananas", "failed body=Ciao(a) ananas"),
    ]);
}

#[test]
fn spaces_around_the_separator_do_not_hide_a_field() {
    check(&[
        ("equals", "FINTOpw1", r#"config password = "FINTOpw1""#),
        ("json space before colon", "FINTOpw2", r#"{"password" : "FINTOpw2"}"#),
        ("body", "ananas", r#"failed body = "ananas""#),
    ]);
}

#[test]
fn unkeyed_tokens_and_recovery_keys_do_not_survive() {
    check(&[
        ("jwt", "FINTOsig", "invalid token eyJFINTOhdr.eyJFINTOpay.FINTOsig rejected"),
        ("dots and tilde", "FINTO", "rejected abc.def~ghi_FINTO-0123456789abcdefghijklmnop by server"),
        ("recovery key quoted", "FINT oKEY", "recovery key 'EsTc FINT oKEY 4Jhp Uc18 hwCn 2b9T GYiS XYza PQrs TUvw XyZ1' rejected"),
        ("recovery key bare", "FINT oKEY", "could not decode EsTc FINT oKEY 4Jhp Uc18 hwCn 2b9T GYiS XYza PQrs TUvw XyZ1 as base58"),
    ]);
}

#[test]
fn more_sensitive_keys_also_as_the_end_of_a_word() {
    let mut leaks = Vec::new();
    for k in [
        "passwd", "pwd", "pass", "pin", "code", "session", "sid", "apikey", "authtoken", "username", "user", "localpart", "nickname", "plaintext", "html", "reason", "question", "draft",
        "preview", "alias", "geo_uri", "searchterm",
    ] {
        for msg in [format!("failed {k}=FINTOvalue"), format!("failed {k}: \"FINTOvalue\""), format!("Cookie: a=1; {k}=FINTOvalue")] {
            let out = error_log::redact(&msg);
            if out.contains("FINTOvalue") {
                leaks.push(out);
            }
        }
    }
    assert!(leaks.is_empty(), "{leaks:#?}");
}

#[test]
fn a_module_path_that_ends_like_a_key_keeps_its_message() {
    let out = error_log::redact("WARN matrix_desktop::session: sync failed");
    assert!(out.ends_with("session: sync failed"), "{out}");
}

#[test]
fn user_folders_and_file_names_under_home_do_not_survive() {
    check(&[
        ("file name", "RefertoFinto", "read /Users/fintoutente/Documents/RefertoFinto.pdf failed"),
        ("spaces", "Mario Finto", "read /home/fintoutente/Documenti/Cartella clinica Mario Finto.pdf: Permission denied"),
        ("tilde", "RefertoFinto", "read ~/Documents/RefertoFinto.pdf failed"),
        ("after a source file", "RefertoFinto", "at /home/fintoutente/a.rs /home/fintoutente/RefertoFinto.pdf"),
        ("debug PathBuf", "RefertoFinto", r#"path: "/home/fintoutente/Scaricati/RefertoFinto.pdf""#),
    ]);
    let src = error_log::redact("at /home/fintoutente/.cargo/registry/src/x/lib.rs:1:2");
    assert!(src.ends_with("/.cargo/registry/src/x/lib.rs:1:2"), "{src}");
}

#[test]
fn ids_glued_to_escapes_or_unusual_servers_do_not_survive() {
    check(&[
        ("escaped newline, dotless", "finto", r#"Err("line\n@finto:localhost")"#),
        ("escaped newline, dotted", "finto", r#"Err("line\n@finto:example.org")"#),
        ("room id after escape", "EfGhIjKlMnOp", r#"Err("x\n!AbCdEfGhIjKlMnOpQr:segreto.example")"#),
        ("its server", "segreto.example", r#"Err("x\n!AbCdEfGhIjKlMnOpQr:segreto.example")"#),
        ("dash glued", "finto", "user-@finto:localhost rejected"),
        ("curly quotes", "finto", "user “@finto:localhost” rejected"),
        ("ipv6 server", "finto", "invite @finto:[::1]:8448 failed"),
        ("matrix uri", "finto", "open matrix:u/finto:example.org failed"),
        ("json unicode escape", "finto", r#"{"error":"unknown \u0040finto:example.org"}"#),
    ]);
}

#[test]
fn quoted_strings_of_a_panic_stay_out_of_the_log() {
    let _g = start_log();
    for msg in ["assertion `left == right` failed\n  left: \"FINTOleft\"\n right: \"FINTOright\"", "called `Result::unwrap()` on an `Err` value: Custom(\"FINTOcustom\")"] {
        let _ = std::panic::catch_unwind(|| panic!("{msg}"));
    }
    let _ = std::panic::catch_unwind(|| panic!("FINTOboom token: FINTOinpanic"));
    let log = error_log::read_log().unwrap();
    for gone in ["FINTOleft", "FINTOright", "FINTOcustom", "FINTOinpanic"] {
        assert!(!log.contains(gone), "{gone} in {log}");
    }
    // a key in the message must not take the backtrace with it
    assert!(log.split("FINTOboom").nth(1).is_some_and(|after| after.contains("   0: ")), "{log}");
}

#[test]
fn other_paths_and_download_file_names_do_not_survive() {
    check(&[
        ("download url", "RefertoFinto", "GET https://hs.example/_matrix/media/v3/download/hs.example/abc/RefertoFinto.pdf 404"),
        ("relative download", "RefertoFinto", "GET /_matrix/client/v1/media/download/hs.example/abc/RefertoFinto.pdf 404"),
        ("unc", "CartellaFinta", r"open \\nas\CartellaFinta\x.pdf failed"),
        ("etc", "fintaditta", "open /etc/fintaditta/x failed"),
        ("usr local", "fintaditta", "open /usr/local/fintaditta/x failed"),
        ("applications", "FintoApp", "exec /Applications/FintoApp.app/Contents/MacOS/x failed"),
        ("apostrophe", "archivio finto", "open /tmp/l'archivio finto/x failed"),
        ("dash glued root", "cartellafinta", "copy a-/tmp/cartellafinta/x failed"),
    ]);
}

#[test]
fn nested_percent_encoding_is_filtered_in_linear_time() {
    let t = std::time::Instant::now();
    let out = error_log::redact(&format!("%{}40finto:example.org", "25".repeat(32_000)));
    assert!(!out.contains("finto"), "{}", &out[..out.len().min(200)]);
    assert!(t.elapsed().as_secs() < 2, "{:?}", t.elapsed());
}

#[test]
fn url_queries_and_fragments_do_not_survive() {
    check(&[
        // URL queries: the doc comment says queries are removed.
        ("query first value", "FINTOuno", "GET https://hs.example/_matrix/client/v3/x?since=FINTOuno 502"),
        ("query second value", "FINTOdue", "GET https://hs.example/_matrix/client/v3/x?a=1&from=FINTOdue 502"),
        ("query search text", "ananas", "error sending request for url (https://gif.example/v1/search?q=ananas&limit=20)"),
        ("query search text two words", "pere", "error sending request for url (https://gif.example/v1/search?q=ananas+pere&limit=20)"),
        ("query search encoded space", "pere", "error sending request for url (https://gif.example/v1/search?q=ananas%20pere&limit=20)"),
        ("preview url host", "sito-privato", "error sending request for url (https://hs.example/_matrix/media/v3/preview_url?url=https%3A%2F%2Fsito-privato.example%2Freferto%2Fmario-finto&ts=1)"),
        ("preview url path", "mario-finto", "error sending request for url (https://hs.example/_matrix/media/v3/preview_url?url=https%3A%2F%2Fsito-privato.example%2Freferto%2Fmario-finto&ts=1)"),
        ("login hint", "finto", "GET https://id.example/authorize?response_type=code&login_hint=finto&state=x"),
        ("via server", "segreto.example", "GET https://hs.example/_matrix/client/v3/join/%21abc?via=segreto.example"),
        ("key first then other", "ananas", "GET https://hs.example/x?access_token=FINTOtok&q=ananas"),
        ("geo query", "45.4064", "GET https://tiles.example/search?lat=45.4064&lon=11.8768"),
        ("fragment kv", "ananas", "open https://x.example/a#q=ananas"),
        ("control: query without equals", "ananas", "GET https://x.example/a?ananas 500"),
        ("control: keyed token", "FINTOtok", "GET https://hs.example/x?access_token=FINTOtok 401"),
        // Words a real reqwest/hyper error prints around the URL.
        ("reqwest debug url field", "ananas", r#"reqwest::Error { kind: Request, url: "https://gif.example/v1/search?q=ananas&limit=20", source: TimedOut }"#),
        ("reqwest Url debug struct", "ananas", r#"Url { scheme: "https", host: Some(Domain("gif.example")), path: "/v1/search", query: Some("q=ananas&limit=20"), fragment: None }"#),
        ("parenthesis in the path", "ananas", "GET https://x.example/wiki/A_(b)?q=ananas 500"),
        ("parenthesis in the query", "ananas", "GET https://x.example/a?q=ciao)ananas 500"),
        ("apostrophe in the query", "ananas", "GET https://x.example/a?q=l'ananas 500"),
    ]);
}

#[test]
fn a_word_of_many_ids_needs_no_deep_stack() {
    let word = "@a:b/".repeat(52_000);
    let worker = std::thread::Builder::new().stack_size(2 << 20).spawn(move || {
        let run = || {
            let t = std::time::Instant::now();
            (error_log::redact(&word), t.elapsed())
        };
        // Best of three: the other tests of this binary run at the same time.
        (0..3).map(|_| run()).min_by_key(|r| r.1).unwrap()
    });
    let (out, took) = worker.unwrap().join().unwrap();
    assert!(!out.contains("@a"), "{}", &out[..out.len().min(200)]);
    // Wide on purpose: it only tells linear from quadratic, also on a loaded machine.
    assert!(took.as_secs() < 2, "{took:?}");
}

#[test]
fn long_words_without_spaces_are_filtered_in_linear_time() {
    let fill = |unit: &str| unit.repeat((256 << 10) / unit.len());
    for word in [format!("http://a/?{}", fill("key=1&")), format!("{}:x", fill("user=@")), fill("user=@a:b,")] {
        let t = std::time::Instant::now();
        error_log::redact(&word);
        assert!(t.elapsed().as_secs() < 5, "{}: {:?}", &word[..20], t.elapsed());
    }
}

#[test]
fn prose_after_a_quoted_or_bracketed_value_goes_too() {
    check(&[
        ("quoted word first", "ananas", "send failed body=\"ciao\" ha detto ananas"),
        ("single quoted word first", "ananas", "send failed body='ciao' ha detto ananas"),
        ("colon form", "ananas", "send failed body: \"ciao\" ha detto ananas"),
        ("square block then newline", "ananas", "send failed body=[foto]\nananas"),
        ("round block then newline", "ananas", "send failed body=(ciao)\nananas"),
        ("curly block then comma", "ananas", "send failed body={ciao}, ananas e pere"),
        ("quoted then newline", "ananas", "send failed body=\"ciao\"\nananas"),
        ("empty quoted then text", "ananas", "send failed body=\"\"ananas"),
    ]);
}

#[test]
fn fields_after_a_quoted_value_are_kept() {
    for msg in ["x body=\"a\" room=r1", "x { body: \"a\", kind: r1 }", "x {\"body\":\"a\",\"kind\":\"r1\"}", "x {\n  \"body\": \"a\"\n} r1"] {
        let out = error_log::redact(msg);
        assert!(out.contains("r1"), "{out}");
    }
}
