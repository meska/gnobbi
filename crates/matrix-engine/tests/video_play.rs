//! Apple: the system plays the synthetic fade (black → lit) and its frames arrive as lit RGBA; a file that is no video fails.
//! No libtest harness: AVFoundation answers on the main thread, which has to turn its run loop here.

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn main() {
    use matrix_engine::video_play::VideoPlayer;
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        static kCFRunLoopDefaultMode: *const std::ffi::c_void;
        fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, return_after_source_handled: u8) -> i32;
    }
    let turn = || unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.016, 0) };

    let fade = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fade.mp4");
    let player = VideoPlayer::open(&fade).expect("opens");
    player.mute(true);
    player.play();
    let (mut frames, mut lit) = (0, 0);
    let start = Instant::now();
    while start.elapsed().as_secs() < 8 && !player.failed() && lit < 3 {
        turn();
        if let Some(f) = player.frame() {
            frames += 1;
            assert_eq!(f.rgba.len(), f.width * f.height * 4);
            let mean = f.rgba.chunks_exact(4).map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2])).sum::<u64>() / (f.width * f.height) as u64 / 3;
            println!("frame {frames}: {}x{} mean {mean} at {:.2}s", f.width, f.height, player.position());
            if mean > 32 { lit += 1; }
        }
    }
    assert!(!player.failed(), "the system could not decode the fixture");
    assert!(player.duration() > 0., "no length");
    assert!(frames > 0 && lit >= 3, "frames {frames}, lit {lit}");
    // Pause and the start-over toggle take effect.
    player.pause();
    assert!(!player.playing());
    player.seek(0.);
    player.toggle();
    assert!(player.playing());
    drop(player);

    let path = std::env::temp_dir().join(format!("not-video-{}.mp4", std::process::id()));
    std::fs::write(&path, b"nope").unwrap();
    let broken = VideoPlayer::open(&path).expect("opens, fails a moment later");
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) && !broken.failed() { turn(); }
    let failed = broken.failed();
    let _ = std::fs::remove_file(&path);
    assert!(failed, "a file that is no video must report failure for the fallback");
    println!("video_play: ok ({frames} frames, {lit} lit)");
}

/// Windows: Media Foundation plays the fade from memory in a child process (the file path stays unsupported); bytes that are no
/// video make the player fail, and the poster candidates come from the same child. The executable serves as its own child.
#[cfg(windows)]
fn main() {
    use matrix_engine::video_play::VideoPlayer;
    use std::time::{Duration, Instant};

    matrix_engine::video_child::run_if_requested();
    let until = |what: &str, mut done: Box<dyn FnMut() -> bool>| {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    assert!(VideoPlayer::open(std::path::Path::new("none.mp4")).is_none());
    let junk = VideoPlayer::open_memory(std::sync::Arc::from(&b"not a video at all"[..])).expect("the child starts");
    assert_eq!(junk.duration(), 0., "nothing is waited for");
    until("junk fails", Box::new(|| junk.failed()));

    let fade: std::sync::Arc<[u8]> = std::sync::Arc::from(&include_bytes!("fixtures/fade.mp4")[..]);
    assert_eq!(matrix_engine::video_child::pictures(&fade, &[0.1, 1.]).count(), 2, "poster candidates");
    assert_eq!(matrix_engine::video_child::pictures(b"not a video at all", &[0.1]).count(), 0);

    let player = VideoPlayer::open_memory(fade).expect("opens");
    until("the first picture", Box::new(|| player.duration() > 0.));
    assert!(!player.failed());
    until("paused on the first picture", Box::new(|| player.frame().is_some()));
    player.play();
    let (mut frames, mut lit) = (0, 0);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(8) && !player.failed() && lit < 3 {
        std::thread::sleep(Duration::from_millis(16));
        if let Some(f) = player.frame() {
            frames += 1;
            assert_eq!(f.rgba.len(), f.width * f.height * 4);
            let mean = f.rgba.chunks_exact(4).map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2])).sum::<u64>() / (f.width * f.height) as u64 / 3;
            if mean > 32 { lit += 1; }
        }
    }
    assert!(!player.failed() && frames > 0 && lit >= 3, "frames {frames}, lit {lit}");
    player.pause();
    assert!(!player.playing());
    println!("video_play (windows): ok ({frames} frames, {lit} lit)");
}

#[cfg(not(any(target_os = "ios", target_os = "macos", windows)))]
fn main() {
    assert!(matrix_engine::video_play::VideoPlayer::open(std::path::Path::new("none.mp4")).is_none());
}
