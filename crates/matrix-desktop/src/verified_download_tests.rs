use std::sync::atomic::AtomicBool;

#[test]
fn verified_body_is_saved_only_when_hash_and_size_match() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("download.part");
    let cancel = AtomicBool::new(false);
    let digest = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    crate::verified_download::fetch_verified(&path, &b"hello"[..], 5, digest, &cancel, &mut |_| {}).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"hello");
    std::fs::remove_file(&path).unwrap();
    assert!(crate::verified_download::fetch_verified(&path, &b"HELLO"[..], 5, digest, &cancel, &mut |_| {}).is_err());
    assert!(!path.exists());
}
