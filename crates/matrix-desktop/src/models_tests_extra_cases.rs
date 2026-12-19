use std::{io::{Read, Write}, net::TcpListener, sync::atomic::AtomicBool};

const HASH: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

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
fn corrupt_short_and_oversized_downloads_preserve_existing_model() {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    for response in [
        &b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nHELLO"[..],
        &b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nhi"[..],
        &b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nhello-extra"[..],
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("model.bin");
        std::fs::write(&dest, b"existing").unwrap();
        let url = serve(response);
        assert!(crate::models::download_with_client(&client, &url, 5, HASH, &dest, &AtomicBool::new(false), &mut |_| {}).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"existing");
        assert!(!dir.path().join("model.bin.part").exists());
    }
}

#[test]
fn redirect_policy_refuses_local_http_redirect() {
    let url = serve(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let client = reqwest::Client::builder().no_proxy().redirect(crate::models::redirect_policy()).build().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("model.bin");
    assert!(crate::models::download_with_client(&client, &url, 5, HASH, &dest, &AtomicBool::new(false), &mut |_| {}).is_err());
    assert!(!dest.exists());
}
