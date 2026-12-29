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

    // WebM from memory: VP9 with Opus plays (pictures, length, seek); what has no decoder fails instead of staying black.
    let webm = VideoPlayer::open_memory(std::sync::Arc::from(&include_bytes!("fixtures/vp9_opus.webm")[..]));
    // The iOS Simulator has no VP9 decoder: there the sound plays alone, and the player says so.
    if cfg!(target_abi = "sim") {
        let webm = webm.expect("the Opus alone opens");
        webm.mute(true);
        webm.play();
        let start = Instant::now();
        while start.elapsed().as_secs() < 8 && !webm.failed() && webm.position() < 0.3 { turn(); }
        assert!(!webm.failed() && webm.blind() && !webm.silent() && webm.position() >= 0.3, "sound alone: at {}", webm.position());
        assert!(webm.frame().is_none() && (0.9..1.2).contains(&webm.duration()), "length {}", webm.duration());
        println!("webm sound alone: ok");
    } else {
        let webm = webm.expect("VP9 and Opus open");
        webm.mute(true);
        webm.play();
        let start = Instant::now();
        let mut red = 0;
        while start.elapsed().as_secs() < 8 && !webm.failed() && red < 3 {
            turn();
            if let Some(f) = webm.frame() {
                assert_eq!((f.width, f.height), (320, 240));
                if f.rgba[0] > 200 && f.rgba[1] < 60 && f.rgba[2] < 60 { red += 1; }
            }
        }
        assert!(!webm.failed() && red >= 3, "red {red}");
        assert!((0.9..1.2).contains(&webm.duration()), "length {}", webm.duration());
        webm.pause();
        webm.seek(0.7);
        for _ in 0..30 { turn(); }
        // The default tolerance may land on the keyframe at 0.5, as for any MP4.
        assert!((0.45..0.8).contains(&webm.position()), "seek {}", webm.position());
        println!("webm: ok");
    }
    // VP9 with Vorbis: converted off the main thread, the sound as PCM. With a sound nobody decodes: the pictures, mute.
    let tone = &include_bytes!("fixtures/vp9_vorbis_tone.webm")[..];
    let mut mute = tone.to_vec();
    let at = mute.windows(7).position(|w| w == b"\x01vorbis").expect("the header");
    mute[at] = 0;
    for (name, bytes, silent) in [("vp9+vorbis", tone.to_vec(), false), ("vp9+damaged vorbis", mute, true)] {
        if cfg!(target_abi = "sim") {
            break;
        }
        let player = VideoPlayer::open_memory(bytes.into()).unwrap_or_else(|| panic!("{name} opens"));
        player.mute(true);
        player.play();
        let start = Instant::now();
        let mut red = 0;
        while start.elapsed().as_secs() < 8 && !player.failed() && red < 3 {
            turn();
            if let Some(f) = player.frame() {
                if f.rgba[0] > 200 && f.rgba[1] < 60 && f.rgba[2] < 60 { red += 1; }
            }
        }
        assert!(!player.failed() && red >= 3, "{name}: red {red}");
        assert_eq!(player.silent(), silent, "{name}");
        assert!((0.9..1.2).contains(&player.duration()), "{name}: length {}", player.duration());
        println!("{name}: ok");
    }
    // A bubble asks for small pictures: the player scales, the shape stays, a small video is not enlarged.
    for (side, size) in [(160, (160, 120)), (4000, (320, 240))] {
        let player = VideoPlayer::open_memory(std::sync::Arc::from(&include_bytes!("fixtures/h264_aac.mkv")[..])).expect("opens");
        player.limit(side);
        player.mute(true);
        player.play();
        let start = Instant::now();
        let mut red = 0;
        while start.elapsed().as_secs() < 8 && !player.failed() && red < 3 {
            turn();
            if let Some(f) = player.frame() {
                assert_eq!((f.width, f.height), size, "limit {side}");
                if f.rgba[0] > 200 && f.rgba[1] < 60 && f.rgba[2] < 60 { red += 1; }
            }
        }
        assert!(!player.failed() && red >= 3, "limit {side}: red {red}");
        println!("limit {side}: ok");
    }
    // MKV with H.264 and Opus, AAC or a sound nobody takes (AC-3, played mute): system decoders only, so the Simulator too.
    for (name, bytes, silent) in [
        ("h264+opus", &include_bytes!("fixtures/h264_opus.mkv")[..], false),
        ("h264+aac", &include_bytes!("fixtures/h264_aac.mkv")[..], false),
        ("h264+ac3", &include_bytes!("fixtures/h264_ac3.mkv")[..], true),
    ] {
        let player = VideoPlayer::open_memory(std::sync::Arc::from(bytes)).unwrap_or_else(|| panic!("{name} opens"));
        player.mute(true);
        player.play();
        let start = Instant::now();
        let mut red = 0;
        while start.elapsed().as_secs() < 8 && !player.failed() && red < 3 {
            turn();
            if let Some(f) = player.frame() {
                assert_eq!((f.width, f.height), (320, 240), "{name}");
                if f.rgba[0] > 200 && f.rgba[1] < 60 && f.rgba[2] < 60 { red += 1; }
            }
        }
        assert!(!player.failed() && red >= 3, "{name}: red {red}");
        assert_eq!(player.silent(), silent, "{name}");
        assert!((0.9..1.2).contains(&player.duration()), "{name}: length {}", player.duration());
        println!("{name}: ok");
    }
    // VP8 (no system decoder, `vp8` feature): the player opens at once and the pictures arrive once it is converted.
    // With Opus, with a sound that cannot be played (silent), with an alpha channel (ignored) and odd sides (cut to even).
    #[cfg(not(feature = "vp8"))]
    {
        // No VP8 in this build: the Opus plays alone, and the player says so.
        let player = VideoPlayer::open_memory(std::sync::Arc::from(&include_bytes!("fixtures/vp8_opus.webm")[..])).expect("the Opus alone opens");
        player.mute(true);
        player.play();
        let start = Instant::now();
        while start.elapsed().as_secs() < 8 && !player.failed() && player.position() < 0.3 { turn(); }
        assert!(!player.failed() && player.blind() && player.frame().is_none(), "sound alone: at {}", player.position());
        println!("vp8 sound alone: ok");
    }
    #[cfg(feature = "vp8")]
    {
        for (name, bytes, size) in [
            ("vp8+opus", &include_bytes!("fixtures/vp8_opus.webm")[..], (320, 240)),
            ("vp8+vorbis", &include_bytes!("fixtures/vp8_vorbis.webm")[..], (320, 240)),
            ("vp8+alpha", &include_bytes!("fixtures/vp8_alpha.webm")[..], (160, 120)),
        ] {
            let player = VideoPlayer::open_memory(std::sync::Arc::from(bytes)).unwrap_or_else(|| panic!("{name} opens"));
            player.mute(true);
            player.play();
            let start = Instant::now();
            let mut red = 0;
            while start.elapsed().as_secs() < 15 && !player.failed() && red < 3 {
                turn();
                if let Some(f) = player.frame() {
                    assert_eq!((f.width, f.height), size, "{name}");
                    let middle = &f.rgba[(f.height / 2 * f.width + f.width / 2) * 4..];
                    if middle[0] > 200 && middle[1] < 60 && middle[2] < 60 { red += 1; }
                }
            }
            assert!(!player.failed() && red >= 3, "{name}: red {red}");
            assert!((0.9..1.2).contains(&player.duration()), "{name}: length {}", player.duration());
            println!("{name}: ok after {:?}", start.elapsed());
        }
        // A damaged picture: the player fails, the app goes on.
        let mut broken = include_bytes!("fixtures/vp8_opus.webm").to_vec();
        let at = broken.windows(3).position(|w| w == [0x9d, 0x01, 0x2a]).expect("a keyframe");
        broken[at] = 0;
        let player = VideoPlayer::open_memory(broken.into()).expect("the header is sound");
        let start = Instant::now();
        while start.elapsed().as_secs() < 8 && !player.failed() { turn(); }
        assert!(player.failed(), "a damaged VP8 picture must be reported");
        // Closing while it is being converted is harmless.
        drop(VideoPlayer::open_memory(std::sync::Arc::from(&include_bytes!("fixtures/vp8_opus.webm")[..])));
        for _ in 0..30 { turn(); }
    }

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
