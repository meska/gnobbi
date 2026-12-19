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
fn cleanup_removes_known_partial_without_touching_models() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let dir = dirs.models().unwrap();
    let model = models::MODELS.first().unwrap();
    let installed = dir.join(format!("{}.bin", model.id));
    let part = dir.join(format!("{}.bin.part", model.id));
    std::fs::write(&installed, b"kept").unwrap();
    std::fs::write(&part, b"active").unwrap();
    models::cleanup(&dirs).unwrap();
    assert!(part.exists(), "a fresh partial may belong to another process");
    let file = std::fs::OpenOptions::new().write(true).open(&part).unwrap();
    file.set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60))).unwrap();
    drop(file);
    models::cleanup(&dirs).unwrap();
    assert!(!part.exists());
    assert_eq!(std::fs::read(installed).unwrap(), b"kept");
}

#[test]
fn cancelled_before_download_does_not_make_a_request() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let cancel = AtomicBool::new(true);
    assert!(models::download(&dirs, &models::MODELS[0], &cancel, &mut |_| {}).is_err());
    assert!(!dirs.models().unwrap().join(format!("{}.bin.part", models::MODELS[0].id)).exists());
}
