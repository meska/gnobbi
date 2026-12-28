use crate::{models::{self, Model}, AppDirs};
use std::{io::Read, sync::atomic::AtomicBool};

const HASH: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
static SMALL: Model = Model { license: "MIT", id: "test-model", url: "https://huggingface.co/example", size: 5, sha256: HASH, kind: models::Kind::Speech };
fn dirs(root: &std::path::Path) -> AppDirs { AppDirs { config: root.join("c"), data: root.join("d"), cache: root.join("k") } }

#[test]
fn url_policy_is_exact_and_never_downgrades() {
    for url in ["https://huggingface.co/a", "https://us.aws.cdn.hf.co/a", "https://cas-bridge.xethub.hf.co/a", "https://github.com/a", "https://release-assets.githubusercontent.com/a"] {
        assert!(models::allowed(&url.parse().unwrap()), "{url}");
    }
    for url in ["http://huggingface.co/a", "https://huggingface.co.evil.example/a", "https://evil.example/a", "https://hf.co/a", "http://github.com/a", "https://raw.githubusercontent.com/a"] {
        assert!(!models::allowed(&url.parse().unwrap()), "{url}");
    }
}

#[test]
fn reopens_only_verified_content() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let file = dirs.models().unwrap().join("test-model.bin");
    std::fs::write(&file, b"hello").unwrap();
    let mut opened = models::open(&dirs, &SMALL).unwrap();
    let mut data = Vec::new(); opened.read_to_end(&mut data).unwrap();
    assert_eq!(data, b"hello");
    std::fs::write(&file, b"HELLO").unwrap();
    assert!(models::open(&dirs, &SMALL).is_err());
}

#[test]
fn cleanup_removes_orphan_partial_but_not_a_live_one() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let dir = dirs.models().unwrap();
    let model = models::MODELS.first().unwrap();
    let installed = dir.join(format!("{}.bin", model.id));
    let part = dir.join(format!("{}.bin.part", model.id));
    std::fs::write(&installed, b"kept").unwrap();
    std::fs::write(&part, b"active").unwrap();
    let live = std::fs::File::create(dir.join(format!("{}.bin.lock", model.id))).unwrap();
    live.lock().unwrap();
    models::cleanup(&dirs).unwrap();
    assert!(part.exists(), "a download that holds the claim keeps its partial");
    drop(live);
    models::cleanup(&dirs).unwrap();
    assert!(!part.exists(), "no claim held: orphan, however recent");
    assert_eq!(std::fs::read(installed).unwrap(), b"kept");
}

#[test]
fn download_after_a_killed_one_succeeds_and_never_touches_a_live_one() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("model.bin");
    let part = tmp.path().join("model.bin.part");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let go = |cancel: &AtomicBool| {
        let url = serve_hello();
        models::download_with_client(&client, &url, 5, HASH, &dest, cancel, &mut |_| {})
    };
    std::fs::write(&part, b"left by a killed process").unwrap();
    go(&AtomicBool::new(false)).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
    std::fs::remove_file(&dest).unwrap();
    std::fs::write(&part, b"live").unwrap();
    let live = std::fs::File::create(tmp.path().join("model.bin.lock")).unwrap();
    live.lock().unwrap();
    assert!(go(&AtomicBool::new(false)).is_err());
    assert_eq!(std::fs::read(&part).unwrap(), b"live");
    assert!(!dest.exists());
}

fn serve_hello() -> String {
    use std::io::Write;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || if let Ok((mut s, _)) = listener.accept() {
        let _ = s.read(&mut [0; 2048]);
        let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
    });
    format!("http://{addr}/model")
}

#[test]
fn cancelled_before_download_does_not_make_a_request() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let cancel = AtomicBool::new(true);
    assert!(models::download(&dirs, &models::MODELS[0], &cancel, &mut |_| {}).is_err());
    assert!(!dirs.models().unwrap().join(format!("{}.bin.part", models::MODELS[0].id)).exists());
}

/// The tree hash of an archive whose every file holds its own name.
fn tree_of_names() -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for name in models::PACK_FILES {
        hash.update(name.as_bytes());
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
    }
    hex(hash)
}
fn hex(hash: sha2::Sha256) -> String { use sha2::Digest; hash.finalize().iter().map(|b| format!("{b:02x}")).collect() }

fn pack(names: &[&str]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for name in names {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(name.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn install(body: Vec<u8>, tree: &str, dest: &std::path::Path) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let (size, sha) = (body.len() as u64, hex(Sha256::new_with_prefix(&body)));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/pack.zip", listener.local_addr().unwrap());
    std::thread::spawn(move || if let Ok((mut s, _)) = listener.accept() {
        let _ = s.read(&mut [0; 2048]);
        let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n").as_bytes());
        let _ = s.write_all(&body);
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let model = Model { license: "MIT", id: "test-pair", url: "", size, sha256: sha.leak(), kind: models::Kind::Translation { tree_sha256: tree.to_owned().leak() } };
    models::install(&client, &url, &model, dest, &AtomicBool::new(false), &mut |_| {})
}

fn left_in(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| !n.ends_with(".lock")).collect();
    names.sort();
    names
}

#[test]
fn a_translation_archive_unpacks_only_its_own_files_and_is_rechecked_on_open() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let model = Model { license: "MIT", id: "test-pair", url: "", size: 0, sha256: "", kind: models::Kind::Translation { tree_sha256: tree_of_names().leak() } };
    let dest = models::path(&dirs, &model).unwrap();
    let parent = dest.parent().unwrap();
    assert!(parent.ends_with("models/translation"));
    let mut names = models::PACK_FILES.to_vec();
    names.push("../escape");
    install(pack(&names), &tree_of_names(), &dest).unwrap();
    assert_eq!(left_in(parent), ["test-pair"], "no archive, partial or scratch folder stays");
    assert_eq!(left_in(&dest).len(), models::PACK_FILES.len());
    assert!(!parent.join("escape").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dest.join("model.bin")).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(models::open_dir(&dirs, &model).unwrap(), dest);
    std::fs::write(dest.join("source.spm"), b"changed").unwrap();
    assert!(models::open_dir(&dirs, &model).is_err());
    models::delete(&dirs, &model).unwrap();
    models::delete(&dirs, &model).unwrap();
    assert!(!dest.exists());
}

#[test]
fn a_wrong_or_incomplete_translation_archive_installs_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let dest = tmp.path().join("pair");
    assert!(install(pack(&models::PACK_FILES), &"0".repeat(64), &dest).is_err());
    assert!(install(pack(&models::PACK_FILES[1..]), &tree_of_names(), &dest).is_err());
    assert!(install(b"not a zip".to_vec(), &tree_of_names(), &dest).is_err());
    assert!(left_in(tmp.path()).is_empty());
}

#[test]
fn the_catalogue_pins_every_language_pair_to_one_release() {
    let pairs: Vec<_> = models::MODELS.iter().filter(|m| matches!(m.kind, models::Kind::Translation { .. })).collect();
    let ids: Vec<_> = pairs.iter().map(|m| m.id).collect();
    assert_eq!(ids, ["it-en", "en-it", "fr-en", "en-fr", "de-en", "en-de", "es-en", "en-es"].map(|p| format!("opus-mt-{p}")));
    for m in pairs {
        assert_eq!(m.url, format!("https://github.com/meska/gnobbi-models/releases/download/v1/{}-ct2-int8.zip", m.id));
        assert!(models::allowed(&m.url.parse().unwrap()));
        assert!(m.size > 0 && m.sha256.len() == 64);
    }
}

/// Real packs as in `real_packs_translate_italian`: each French direction on a fixed synthetic sentence.
#[cfg(feature = "mt-local")]
#[test]
#[ignore = "needs the translation packs on a local server"]
fn real_packs_translate_french() {
    use matrix_engine::{transcribe::{EngineId, Lang, SttError, Transcript}, translate::translate};
    let base = std::env::var("GNOBBI_MT_BASE").unwrap();
    let root = tempfile::tempdir().unwrap();
    let dirs = dirs(root.path());
    let client = reqwest::Client::new();
    for (from, to, text, words) in [
        ("fr", "en", "Bonjour, comment allez-vous aujourd'hui ? Le temps à Rome est très beau.", ["how are you", "today", "weather", "rome"]),
        ("en", "fr", "Good morning, how are you today? The weather in Rome is very nice.", ["bonjour", "aujourd", "temps", "rome"]),
    ] {
        let model = models::MODELS.iter().find(|m| m.id == format!("opus-mt-{from}-{to}")).unwrap();
        let url = format!("{base}/{}", model.url.rsplit('/').next().unwrap());
        models::install(&client, &url, model, &models::path(&dirs, model).unwrap(), &AtomicBool::new(false), &mut |_| {}).unwrap();
        let text = zeroize::Zeroizing::new(text.to_owned());
        let open = |_: &str| models::open_dir(&dirs, model).map_err(|_| SttError::ModelInvalid);
        let out = translate(Transcript { text, lang: None, engine: EngineId::Apple }, &Lang::Tag(from.into()), &Lang::Tag(to.into()), &open, &AtomicBool::new(false)).unwrap().to_lowercase();
        assert!(words.iter().all(|w| out.contains(w)), "{from}>{to}: {out}");
    }
}

#[test]
fn cleanup_removes_what_a_killed_translation_download_left() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let model = models::MODELS.last().unwrap();
    let dest = models::path(&dirs, model).unwrap();
    let parent = dest.parent().unwrap();
    std::fs::write(parent.join(format!("{}.zip.part", model.id)), b"x").unwrap();
    std::fs::write(parent.join(format!("{}.zip", model.id)), b"x").unwrap();
    std::fs::create_dir(parent.join(format!("{}.tmp", model.id))).unwrap();
    models::cleanup(&dirs).unwrap();
    assert!(left_in(parent).is_empty());
}

#[test]
fn cleanup_creates_nothing_for_who_never_translated() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    models::cleanup(&dirs).unwrap();
    assert!(!dirs.models().unwrap().with_file_name("translation").exists());
}

/// The real packs, served by a local web server (`GNOBBI_MT_BASE`, the folder with the release zips):
/// installed through the catalogue checks, then translated by the engine, directly and through English.
#[cfg(feature = "mt-local")]
#[test]
#[ignore = "needs the translation packs on a local server"]
fn real_packs_translate_italian() {
    use matrix_engine::{transcribe::{EngineId, Lang, SttError, Transcript}, translate::translate};
    let base = std::env::var("GNOBBI_MT_BASE").unwrap();
    let root = tempfile::tempdir().unwrap();
    let dirs = AppDirs { config: root.path().join("c"), data: root.path().join("d"), cache: root.path().join("k") };
    let client = reqwest::Client::new();
    let pair = |pair: &str| models::MODELS.iter().find(|m| m.id == format!("opus-mt-{pair}")).unwrap();
    for name in ["it-en", "en-it", "en-fr"] {
        let model = pair(name);
        let url = format!("{base}/{}", model.url.rsplit('/').next().unwrap());
        models::install(&client, &url, model, &models::path(&dirs, model).unwrap(), &AtomicBool::new(false), &mut |_| {}).unwrap();
    }
    let run = |from: &str, to: &str, text: &str| {
        let text = zeroize::Zeroizing::new(text.to_owned());
        let open = |p: &str| models::open_dir(&dirs, pair(p)).map_err(|_| SttError::ModelInvalid);
        translate(Transcript { text, lang: None, engine: EngineId::Apple }, &Lang::Tag(from.into()), &Lang::Tag(to.into()), &open, &AtomicBool::new(false)).unwrap().to_lowercase()
    };
    let italian = "Buongiorno, come stai oggi? Il tempo a Roma è bello.";
    let english = run("it", "en", italian);
    assert!(["good morning", "how are you", "weather", "rome"].iter().all(|w| english.contains(w)), "{english}");
    let back = run("en", "it", "Good morning, how are you today? The weather in Rome is nice.");
    assert!(["buongiorno", "oggi", "roma"].iter().all(|w| back.contains(w)), "{back}");
    let french = run("it", "fr", italian);
    assert!(["bonjour", "rome"].iter().all(|w| french.contains(w)), "{french}");
}

/// Real packs as in `real_packs_translate_italian`: each German direction on a fixed synthetic sentence.
#[cfg(feature = "mt-local")]
#[test]
#[ignore = "needs the translation packs on a local server"]
fn real_packs_translate_german() {
    use matrix_engine::{transcribe::{EngineId, Lang, SttError, Transcript}, translate::translate};
    let base = std::env::var("GNOBBI_MT_BASE").unwrap();
    let root = tempfile::tempdir().unwrap();
    let dirs = dirs(root.path());
    let client = reqwest::Client::new();
    for (from, to, text, words) in [
        ("de", "en", "Guten Morgen, wie geht es dir heute? Das Wetter in Rom ist sehr schön.", ["how are you", "today", "weather", "rome"]),
        ("en", "de", "Good morning, how are you today? The weather in Rome is very nice.", ["morgen", "heute", "wetter", " rom "]),
    ] {
        let model = models::MODELS.iter().find(|m| m.id == format!("opus-mt-{from}-{to}")).unwrap();
        let url = format!("{base}/{}", model.url.rsplit('/').next().unwrap());
        models::install(&client, &url, model, &models::path(&dirs, model).unwrap(), &AtomicBool::new(false), &mut |_| {}).unwrap();
        let text = zeroize::Zeroizing::new(text.to_owned());
        let open = |_: &str| models::open_dir(&dirs, model).map_err(|_| SttError::ModelInvalid);
        let out = translate(Transcript { text, lang: None, engine: EngineId::Apple }, &Lang::Tag(from.into()), &Lang::Tag(to.into()), &open, &AtomicBool::new(false)).unwrap().to_lowercase();
        assert!(words.iter().all(|w| out.contains(w)), "{from}>{to}: {out}");
    }
}

/// Real packs as in `real_packs_translate_italian`: each Spanish direction on a fixed synthetic sentence.
#[cfg(feature = "mt-local")]
#[test]
#[ignore = "needs the translation packs on a local server"]
fn real_packs_translate_spanish() {
    use matrix_engine::{transcribe::{EngineId, Lang, SttError, Transcript}, translate::translate};
    let base = std::env::var("GNOBBI_MT_BASE").unwrap();
    let root = tempfile::tempdir().unwrap();
    let dirs = dirs(root.path());
    let client = reqwest::Client::new();
    for (from, to, text, words) in [
        ("es", "en", "Buenos días, ¿cómo estás hoy? El tiempo en Madrid es bueno.", ["how are you", "today", "weather", "madrid"]),
        ("en", "es", "Good morning, how are you today? The weather in Madrid is nice.", ["buen", "cómo", "tiempo", "madrid"]),
    ] {
        let model = models::MODELS.iter().find(|m| m.id == format!("opus-mt-{from}-{to}")).unwrap();
        let url = format!("{base}/{}", model.url.rsplit('/').next().unwrap());
        models::install(&client, &url, model, &models::path(&dirs, model).unwrap(), &AtomicBool::new(false), &mut |_| {}).unwrap();
        let text = zeroize::Zeroizing::new(text.to_owned());
        let open = |_: &str| models::open_dir(&dirs, model).map_err(|_| SttError::ModelInvalid);
        let out = translate(Transcript { text, lang: None, engine: EngineId::Apple }, &Lang::Tag(from.into()), &Lang::Tag(to.into()), &open, &AtomicBool::new(false)).unwrap().to_lowercase();
        assert!(words.iter().all(|w| out.contains(w)), "{from}>{to}: {out}");
    }
}
