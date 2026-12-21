use crate::{models::{self, Model}, AppDirs};
use std::{io::Read, sync::atomic::AtomicBool};

const HASH: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
static SMALL: Model = Model { id: "test-model", url: "https://huggingface.co/example", size: 5, sha256: HASH };
fn dirs(root: &std::path::Path) -> AppDirs { AppDirs { config: root.join("c"), data: root.join("d"), cache: root.join("k") } }

#[test]
fn url_policy_is_exact_and_never_downgrades() {
    for url in ["https://huggingface.co/a", "https://us.aws.cdn.hf.co/a", "https://cas-bridge.xethub.hf.co/a"] {
        assert!(models::allowed(&url.parse().unwrap()), "{url}");
    }
    for url in ["http://huggingface.co/a", "https://huggingface.co.evil.example/a", "https://evil.example/a", "https://hf.co/a"] {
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
