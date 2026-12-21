#![cfg(target_os = "linux")]
use matrix_desktop::linux_video_helper::{Backend, Pin};
use matrix_desktop::linux_video_playback::LinuxPlayback;
use matrix_desktop::video_backend::Playback;
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::Arc, time::{Duration, Instant}};

#[test]
#[ignore = "requires real GStreamer helper and 1200 ms video"]
fn right_edge_seek_is_not_invalid_media() {
    let path = PathBuf::from(std::env::var_os("GNOBBI_TEST_GST_HELPER").unwrap());
    let executable = std::fs::read(&path).unwrap();
    let pin = Pin { len: executable.len() as u64, sha256: Sha256::digest(&executable).into() };
    let backend = Backend::detect(path, pin, Duration::from_secs(8));
    assert!(backend.available());
    let video = std::fs::read(std::env::var_os("GNOBBI_TEST_GST_VIDEO").unwrap()).unwrap();
    let player = LinuxPlayback::open(backend, Arc::from(video));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !player.ready() {
        assert!(Instant::now() < deadline && player.error().is_none());
        std::thread::yield_now();
    }
    player.seek(0.5);
    while player.frame().is_none() {
        assert!(Instant::now() < deadline && player.error().is_none());
        std::thread::yield_now();
    }
    let target = f64::from(player.duration() as f32);
    assert!(target > player.duration(), "fixture must round upward: {target:?} vs {:?}", player.duration());
    player.seek(target);
    let deadline = Instant::now() + Duration::from_secs(5);
    while player.position() < 1.1 && !player.ended() && !player.failed() && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(!player.failed(), "right-edge seek at {target:?} on {:?} s: {:?}", player.duration(), player.error());
    assert!(player.ended() || player.position() >= 1.1, "no end frame: {:?}", player.position());
    player.seek(0.5);
    let deadline = Instant::now() + Duration::from_secs(5);
    while (player.position() - 0.5).abs() > 0.1 && Instant::now() < deadline && !player.failed() { std::thread::yield_now(); }
    assert!(!player.failed() && (player.position() - 0.5).abs() <= 0.1);
}
