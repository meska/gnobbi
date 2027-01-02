#![cfg(target_os = "linux")]
//! The sound of the video helper, started as the app starts it: nothing in its environment but XDG_RUNTIME_DIR.
#[path = "../../matrix-desktop/src/linux_video_protocol.rs"]
#[allow(dead_code)]
mod protocol;
use protocol::{Request, Response, read_response, write_request};
use std::{io::Read, path::{Path, PathBuf}, process::{Child, ChildStdin, Command, Stdio}, sync::mpsc, time::{Duration, Instant}};

/// One second of tone.
const TONE: &[u8] = include_bytes!("../../matrix-engine/tests/fixtures/vp9_vorbis_tone.webm");
/// Twenty seconds of tone, to listen to.
const LONG_TONE: &[u8] = include_bytes!("fixtures/long_tone.webm");

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("gnobbi-sound-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Dir {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

struct Helper { child: Child, input: ChildStdin, output: mpsc::Receiver<(Instant, Response)> }
impl Drop for Helper {
    fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
}
impl Helper {
    fn open(runtime: &Path, video: &[u8], env: &[(&str, &str)]) -> Self {
        Self::start(runtime, Request::Open(video), env)
    }
    fn start(runtime: &Path, open: Request<'_>, env: &[(&str, &str)]) -> Self {
        let binary = std::env::var_os("GNOBBI_TEST_HELPER").unwrap_or_else(|| env!("CARGO_BIN_EXE_gnobbi-video-gst").into());
        let mut child = Command::new(binary)
            .env_clear().env("XDG_RUNTIME_DIR", runtime).envs(env.iter().copied())
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (tx, output) = mpsc::channel();
        std::thread::spawn(move || while let Ok(response) = read_response(&mut stdout) { if tx.send((Instant::now(), response)).is_err() { break; } });
        write_request(&mut input, Request::Hello).unwrap();
        write_request(&mut input, open).unwrap();
        let helper = Self { child, input, output };
        assert_eq!(helper.next(), Response::Available);
        helper
    }
    fn send(&mut self, request: Request<'_>) { write_request(&mut self.input, request).unwrap(); }
    fn next(&self) -> Response { self.next_at().1 }
    /// With the moment it left the helper.
    fn next_at(&self) -> (Instant, Response) { self.output.recv_timeout(Duration::from_secs(20)).expect("the helper answers") }
    /// What it says about the sound before `Ready`.
    fn sound(&self) -> Option<bool> {
        match self.next() {
            Response::Ready(_) => None,
            Response::Sound(on) => { assert!(matches!(self.next(), Response::Ready(_))); Some(on) }
            other => panic!("{other:?}"),
        }
    }
    fn plays_to_the_end(&mut self) {
        self.send(Request::Play);
        let mut frames = 0;
        loop {
            match self.next() {
                Response::Frame { .. } => frames += 1,
                Response::Ended => break,
                other => panic!("{other:?}"),
            }
        }
        assert!(frames > 0);
    }
}

#[test]
fn a_video_without_a_sound_track_says_nothing_about_sound() {
    let dir = Dir::new("silent-file");
    let mut helper = Helper::open(&dir.0, include_bytes!("../../matrix-engine/tests/fixtures/red.mp4"), &[]);
    assert_eq!(helper.sound(), None);
    helper.plays_to_the_end();
}

#[test]
fn without_a_sound_server_the_pictures_play_and_the_sound_is_reported_missing() {
    let dir = Dir::new("no-server");
    let mut helper = Helper::open(&dir.0, TONE, &[]);
    assert_eq!(helper.sound(), Some(false));
    helper.send(Request::Mute(false));
    helper.plays_to_the_end();
}

#[test]
fn a_server_that_never_answers_does_not_keep_the_video_from_starting() {
    let dir = Dir::new("mute-server");
    std::fs::create_dir_all(dir.0.join("pulse")).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(dir.0.join("pulse/native")).unwrap();
    std::thread::spawn(move || { let mut held = Vec::new(); for connection in listener.incoming() { held.push(connection); } });
    let start = Instant::now();
    let mut helper = Helper::open(&dir.0, TONE, &[]);
    assert_eq!(helper.sound(), Some(false));
    // The app gives up after fifteen seconds.
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    helper.plays_to_the_end();
}

struct Server { child: Child, dir: Dir }
impl Drop for Server {
    fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
}
impl Server {
    /// A private PulseAudio with a silent output whose monitor records what would be heard.
    fn start(name: &str) -> Self {
        let dir = Dir::new(name);
        let program = std::env::var_os("GNOBBI_TEST_PULSE").unwrap_or_else(|| "pulseaudio".into());
        let child = Command::new(program).env_clear().env("XDG_RUNTIME_DIR", &dir.0).env("HOME", &dir.0)
            .args(["-n", "--daemonize=no", "--exit-idle-time=-1", "-L", "module-native-protocol-unix", "-L", "module-null-sink sink_name=out"])
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let socket = dir.0.join("pulse/native");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !socket.exists() { assert!(Instant::now() < deadline, "no server"); std::thread::sleep(Duration::from_millis(50)); }
        std::thread::sleep(Duration::from_millis(500));
        Self { child, dir }
    }
    /// Loudest sample of the next second on the output.
    fn loudness(&self) -> u16 {
        let mut record = Command::new("parec").env_clear().env("XDG_RUNTIME_DIR", &self.dir.0).env("HOME", &self.dir.0)
            .args(["-d", "out.monitor", "--raw", "--format=s16le", "--rate=8000", "--channels=1", "--latency-msec=50"])
            .stdout(Stdio::piped()).spawn().unwrap();
        let mut second = vec![0; 16_000];
        record.stdout.take().unwrap().read_exact(&mut second).unwrap();
        let _ = record.kill();
        let _ = record.wait();
        second.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs()).max().unwrap()
    }
}

#[test]
#[ignore = "requires pulseaudio and parec"]
fn the_tone_is_heard_only_while_unmuted() {
    let server = Server::start("mute");
    let mut helper = Helper::open(&server.dir.0, LONG_TONE, &[]);
    assert_eq!(helper.sound(), Some(true));
    helper.send(Request::Mute(false));
    helper.send(Request::Play);
    std::thread::sleep(Duration::from_secs(1));
    assert!(server.loudness() > 500, "unmuted");
    helper.send(Request::Mute(true));
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(server.loudness(), 0, "muted");
    helper.send(Request::Mute(false));
    std::thread::sleep(Duration::from_secs(2));
    assert!(server.loudness() > 500, "unmuted again");
}

#[test]
#[ignore = "requires pulseaudio and parec"]
fn the_volume_scales_the_tone_and_outlives_mute() {
    let server = Server::start("volume");
    let mut helper = Helper::open(&server.dir.0, LONG_TONE, &[]);
    assert_eq!(helper.sound(), Some(true));
    helper.send(Request::Volume(100));
    helper.send(Request::Mute(false));
    helper.send(Request::Play);
    std::thread::sleep(Duration::from_secs(1));
    let full = server.loudness();
    helper.send(Request::Volume(25));
    std::thread::sleep(Duration::from_secs(2));
    let quarter = server.loudness();
    assert!(quarter > full / 8 && quarter < full / 3, "{full} then {quarter}");
    helper.send(Request::Mute(true));
    helper.send(Request::Mute(false));
    std::thread::sleep(Duration::from_secs(2));
    assert!(server.loudness() < full / 3, "unmuted at the chosen level");
}

#[test]
#[ignore = "requires pulseaudio"]
fn a_server_that_goes_away_leaves_the_pictures_playing() {
    let mut server = Server::start("lost");
    let mut helper = Helper::open(&server.dir.0, LONG_TONE, &[]);
    assert_eq!(helper.sound(), Some(true));
    helper.send(Request::Mute(false));
    helper.send(Request::Play);
    assert!(matches!(helper.next(), Response::Frame { .. }));
    server.child.kill().unwrap();
    loop {
        match helper.next() {
            Response::Sound(false) => break,
            Response::Frame { .. } => {}
            other => panic!("{other:?}"),
        }
    }
    for _ in 0..30 { assert!(matches!(helper.next(), Response::Frame { .. })); }
}

#[test]
#[ignore = "requires pulseaudio"]
fn a_bubble_opened_for_its_pictures_says_nothing_about_sound() {
    let server = Server::start("pictures");
    let mut helper = Helper::start(&server.dir.0, Request::OpenPictures(TONE), &[]);
    assert_eq!(helper.sound(), None);
    helper.plays_to_the_end();
}

/// Looping with sound, muted and not.
#[test]
#[ignore = "requires pulseaudio"]
fn a_looping_video_with_sound_keeps_looping() {
    let server = Server::start("loop");
    for run in 0..3 {
        let mut helper = Helper::open(&server.dir.0, TONE, &[]);
        assert_eq!(helper.sound(), Some(true));
        helper.send(Request::Loop(true));
        helper.send(Request::Mute(run == 0));
        helper.send(Request::Play);
        // Ten pictures a second: eight loops.
        for _ in 0..80 { assert!(matches!(helper.next(), Response::Frame { .. })); }
    }
}

#[test]
#[ignore = "requires pulseaudio"]
fn replaying_and_seeking_with_sound_keeps_playing() {
    let server = Server::start("replay");
    let mut helper = Helper::open(&server.dir.0, TONE, &[]);
    assert_eq!(helper.sound(), Some(true));
    for run in 0..20 {
        // Muted and not: muted sound never reaches the output.
        helper.send(Request::Mute(run % 4 < 2));
        helper.send(Request::Play);
        if run % 2 == 1 { std::thread::sleep(Duration::from_millis(300)); helper.send(Request::Seek(100)); }
        loop {
            match helper.next() {
                Response::Ended => break,
                Response::Frame { .. } => {}
                other => panic!("run {run}: {other:?}"),
            }
        }
    }
}

#[test]
#[ignore = "requires pulseaudio"]
fn a_codec_left_out_or_without_decoder_is_reported_and_another_track_still_plays() {
    let server = Server::start("codec");
    let mut ac3 = Helper::open(&server.dir.0, include_bytes!("../../matrix-engine/tests/fixtures/h264_ac3.mkv"), &[]);
    assert_eq!(ac3.sound(), Some(false));
    ac3.plays_to_the_end();
    let mut missing = Helper::open(&server.dir.0, TONE, &[("GST_PLUGIN_FEATURE_RANK", "vorbisdec:NONE,avdec_vorbis:NONE"), ("GST_REGISTRY_FORK", "no")]);
    assert_eq!(missing.sound(), Some(false));
    missing.plays_to_the_end();
    for video in [&include_bytes!("../../matrix-engine/tests/fixtures/h264_ac3_aac.mkv")[..], include_bytes!("../../matrix-engine/tests/fixtures/h264_aac.mkv")] {
        let mut helper = Helper::open(&server.dir.0, video, &[]);
        assert_eq!(helper.sound(), Some(true));
        helper.plays_to_the_end();
    }
}

/// A pause that reaches the helper before the first picture of a replay must not go back to the old end.
#[test]
#[ignore = "requires pulseaudio"]
fn a_pause_right_after_a_replay_keeps_the_video_at_the_start() {
    let server = Server::start("replay-pause");
    let mut helper = Helper::open(&server.dir.0, TONE, &[]);
    assert_eq!(helper.sound(), Some(true));
    helper.send(Request::Mute(false));
    let pictures = |helper: &Helper| {
        let mut shown = Vec::new();
        loop {
            match helper.next() {
                Response::Frame { pts_ms, .. } => shown.push(pts_ms),
                Response::Ended => break shown,
                other => panic!("{other:?}"),
            }
        }
    };
    helper.send(Request::Play);
    let first = pictures(&helper);
    helper.send(Request::Play);
    helper.send(Request::Pause);
    std::thread::sleep(Duration::from_millis(600));
    helper.send(Request::Play);
    let mut again = pictures(&helper);
    // A picture already on its way when the pause arrives comes out a second time.
    again.dedup();
    assert_eq!(again, first);
}

struct Monitor(Child);
impl Drop for Monitor {
    fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
}

/// Black and silent for three seconds, then white and a tone: both must still arrive together after a few pauses.
#[test]
#[ignore = "requires pulseaudio and parec"]
fn sound_and_pictures_stay_together_across_pauses() { check_av("pauses", 5, false); }

#[test]
#[ignore = "requires pulseaudio and parec"]
fn sound_and_pictures_start_together() { check_av("start", 0, false); }

#[test]
#[ignore = "requires pulseaudio and parec"]
fn sound_and_pictures_stay_together_after_one_pause() { check_av("one-pause", 1, false); }

#[test]
#[ignore = "requires pulseaudio and parec"]
fn sound_and_pictures_stay_together_after_ten_pauses() { check_av("ten-pauses", 10, false); }

#[test]
#[ignore = "requires pulseaudio and parec"]
fn sound_and_pictures_stay_together_after_pauses_and_seek() { check_av("pauses-seek", 5, true); }

fn check_av(case: &str, pauses: usize, seek: bool) {
    let server = Server::start(case);
    let mut record = Command::new("parec").env_clear().env("XDG_RUNTIME_DIR", &server.dir.0).env("HOME", &server.dir.0)
        .args(["-d", "out.monitor", "--raw", "--format=s16le", "--rate=8000", "--channels=1", "--latency-msec=10"])
        .stdout(Stdio::piped()).spawn().unwrap();
    let mut recorded = record.stdout.take().unwrap();
    let _record = Monitor(record);
    let (tx, heard) = mpsc::channel();
    std::thread::spawn(move || {
        let mut piece = [0u8; 160];
        while recorded.read_exact(&mut piece).is_ok() {
            let loud = piece.chunks_exact(2).any(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() > 500);
            if loud { let _ = tx.send(Instant::now()); break; }
        }
    });
    // A server and recorder just started lag by about a second.
    std::thread::sleep(Duration::from_secs(6));
    let mut helper = Helper::open(&server.dir.0, include_bytes!("fixtures/flash.webm"), &[]);
    assert_eq!(helper.sound(), Some(true));
    helper.send(Request::Mute(false));
    helper.send(Request::Play);
    for _ in 0..pauses {
        std::thread::sleep(Duration::from_millis(200));
        helper.send(Request::Pause);
        std::thread::sleep(Duration::from_millis(300));
        helper.send(Request::Play);
    }
    if seek {
        std::thread::sleep(Duration::from_millis(200));
        helper.send(Request::Seek(2000));
    }
    // Pictures queue up while the pauses are sent: stamp them on their way out of the helper, not after.
    let white = loop {
        match helper.next_at() {
            (at, Response::Frame { rgba, .. }) => if rgba[0] > 128 { break at },
            (_, other) => panic!("{other:?}"),
        }
    };
    let tone = heard.recv_timeout(Duration::from_secs(5)).expect("the tone is heard");
    let apart = if tone > white { tone - white } else { white - tone };
    println!("{case}: sound vs. picture: {apart:?} apart, sound first: {}", tone < white);
    assert!(apart <= Duration::from_millis(60), "{apart:?} apart, sound first: {}", tone < white);
}
