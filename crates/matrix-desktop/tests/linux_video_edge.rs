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

fn pin_of(path: &std::path::Path) -> Pin {
    let executable = std::fs::read(path).unwrap();
    Pin { len: executable.len() as u64, sha256: Sha256::digest(&executable).into() }
}

#[test]
fn without_a_helper_there_is_no_poster() {
    assert!(matrix_desktop::linux_video_helper::poster_with(&Backend::Unavailable, include_bytes!("../../matrix-engine/tests/fixtures/red.mp4")).is_none());
}

#[test]
#[ignore = "requires real GStreamer helper"]
fn the_helper_gives_a_lit_first_frame_of_a_clip_even_when_it_fades_in() {
    let path = PathBuf::from(std::env::var_os("GNOBBI_TEST_GST_HELPER").unwrap());
    let backend = Backend::detect(path.clone(), pin_of(&path), Duration::from_secs(8));
    assert!(backend.available());
    for (name, clip) in [("red", &include_bytes!("../../matrix-engine/tests/fixtures/red.mp4")[..]), ("fade", &include_bytes!("../../matrix-engine/tests/fixtures/fade.mp4")[..])] {
        let frame = matrix_desktop::linux_video_helper::poster_with(&backend, clip).unwrap_or_else(|| panic!("{name}: a frame"));
        assert_eq!((frame.width, frame.height), (64, 48), "{name}");
        let px = &frame.rgba[(24 * 64 + 32) * 4..][..4];
        assert!(px[0] > 200 && px[1] < 60 && px[2] < 60, "{name}: lit red frame, got {px:?}");
    }
    assert!(matrix_desktop::linux_video_helper::poster_with(&backend, b"not a video").is_none());
}

// No media in the clear on disk: the video reaches the decoder from memory (appsrc), never through a file or a file source.
#[test]
fn the_poster_and_player_sources_never_write_the_video_to_disk() {
    for (name, src) in [("linux_video_helper.rs", include_str!("../src/linux_video_helper.rs")), ("linux_video_playback.rs", include_str!("../src/linux_video_playback.rs")), ("gnobbi-video-gst", include_str!("../../gnobbi-video-gst/src/main.rs"))] {
        let production = src.split("#[cfg(test)]").next().unwrap();
        for banned in ["temp_dir", "tempfile", "fs::write", "File::create", "filesrc", "filesink", "uridecodebin", "file://"] {
            assert!(!production.contains(banned), "{name} must decode from memory, found `{banned}`");
        }
    }
}
