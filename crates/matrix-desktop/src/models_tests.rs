use std::{io::{Read, Write}, net::TcpListener, sync::atomic::AtomicBool};

fn serve(response: &'static [u8]) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 2048]);
        let _ = stream.write_all(response);
    });
    format!("http://{addr}/model")
}

#[test]
fn local_http_model_download_is_verified_before_installation() {
    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("model.bin");
    let url = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let hash = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    crate::models::download_with_client(&client, &url, 5, hash, &dest, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
    assert!(!root.path().join("model.bin.part").exists());
}

#[test]
fn bad_content_length_does_not_replace_an_existing_model() {
    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("model.bin");
    std::fs::write(&dest, b"existing").unwrap();
    let url = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    assert!(crate::models::download_with_client(&client, &url, 5, "invalid", &dest, &AtomicBool::new(false), &mut |_| {}).is_err());
    assert_eq!(std::fs::read(&dest).unwrap(), b"existing");
    assert!(!root.path().join("model.bin.part").exists());
}

#[test]
fn cancellation_removes_partial_and_preserves_existing_model() {
    use std::sync::atomic::Ordering;
    let root = tempfile::tempdir().unwrap();
    let dest = root.path().join("model.bin");
    std::fs::write(&dest, b"existing").unwrap();
    let url = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let cancel = AtomicBool::new(false);
    let hash = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    assert!(crate::models::download_with_client(&client, &url, 5, hash, &dest, &cancel, &mut |_| cancel.store(true, Ordering::Relaxed)).is_err());
    assert_eq!(std::fs::read(&dest).unwrap(), b"existing");
    assert!(!root.path().join("model.bin.part").exists());
}
