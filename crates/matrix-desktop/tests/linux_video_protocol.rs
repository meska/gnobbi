#![cfg(target_os = "linux")]
use matrix_desktop::linux_video_protocol::{read_response, write_request, write_response, Request, Response, VideoError, MAX_VIDEO_BYTES};

#[test]
fn the_volume_round_trips_and_stays_within_percent() {
    use matrix_desktop::linux_video_protocol::{read_request, OwnedRequest};
    for percent in [0, 1, 55, 100] {
        let mut wire = Vec::new();
        write_request(&mut wire, Request::Volume(percent)).unwrap();
        assert_eq!(read_request(&mut &wire[..]), Ok(OwnedRequest::Volume(percent)));
    }
    assert_eq!(read_request(&mut &[11, 1, 0, 0, 0, 101][..]), Err(VideoError::BackendFault));
}

#[test]
fn typed_response_roundtrips_and_rejects_bad_frame() {
    let mut wire = Vec::new();
    let frame = Response::Frame { pts_ms: 4, width: 1, height: 1, rgba: vec![1,2,3,4] };
    write_response(&mut wire, &frame).unwrap();
    assert_eq!(read_response(&mut &wire[..]), Ok(frame));
    wire.clear();
    let bad = Response::Frame { pts_ms: 0, width: 1, height: 1, rgba: vec![0] };
    assert_eq!(write_response(&mut wire, &bad), Err(VideoError::BackendFault));
    assert!(wire.is_empty());
}


#[test]
fn sound_messages_roundtrip() {
    use matrix_desktop::linux_video_protocol::{read_request, OwnedRequest};
    for on in [true, false] {
        let mut wire = Vec::new();
        write_response(&mut wire, &Response::Sound(on)).unwrap();
        assert_eq!(read_response(&mut &wire[..]), Ok(Response::Sound(on)));
        wire.clear();
        write_request(&mut wire, Request::Mute(on)).unwrap();
        assert_eq!(read_request(&mut &wire[..]), Ok(OwnedRequest::Mute(on)));
    }
    assert_eq!(read_response(&mut &[6, 1, 0, 0, 0, 2][..]), Err(VideoError::BackendFault));
    let mut wire = Vec::new();
    write_request(&mut wire, Request::OpenPictures(b"abc")).unwrap();
    assert_eq!(read_request(&mut &wire[..]), Ok(OwnedRequest::OpenPictures(b"abc".to_vec())));
}

#[test]
fn typed_requests_use_protocol_tags_and_enforce_video_limit() {
    let mut bytes = Vec::new();
    write_request(&mut bytes, Request::Seek(42)).unwrap();
    assert_eq!(bytes, [6, 8, 0, 0, 0, 42, 0, 0, 0, 0, 0, 0, 0]);
    bytes.clear();
    write_request(&mut bytes, Request::Poster(b"abc")).unwrap();
    assert_eq!(bytes, [2, 3, 0, 0, 0, b'a', b'b', b'c']);
    assert_eq!(matrix_desktop::linux_video_protocol::read_request(&mut &bytes[..]), Ok(matrix_desktop::linux_video_protocol::OwnedRequest::Poster(b"abc".to_vec())));
    let bad_length = [3, 255, 255, 255, 255];
    assert_eq!(matrix_desktop::linux_video_protocol::read_request(&mut &bad_length[..]), Err(VideoError::InvalidMedia));
    let oversized = vec![0; MAX_VIDEO_BYTES + 1];
    bytes.clear();
    assert_eq!(write_request(&mut bytes, Request::Open(&oversized)), Err(VideoError::InvalidMedia));
    assert!(bytes.is_empty());
}

#[cfg(feature = "linux-video-helper")]
use std::{io::Write, process::{Command, Stdio}};
use matrix_desktop::linux_video_helper::{verify_helper, probe, Backend, Pin, Session, SessionState};

#[test]
fn backend_falls_back_when_unavailable_and_starts_verified_helper() {
    let missing = std::path::Path::new("/no-such-gnobbi-helper");
    let pin = Pin { len: 1, sha256: [0; 32] };
    let backend = Backend::detect(missing.to_owned(), pin, Duration::from_secs(1));
    assert!(!backend.available());
    assert!(matches!(backend.start(), Err(VideoError::Unavailable)));
    let path = std::path::Path::new("/usr/bin/cat");
    let backend = Backend::detect(path.to_owned(), pin_file(path), Duration::from_secs(1));
    assert!(backend.available());
    assert!(backend.start().is_ok());
}


#[test]
fn session_rejects_bad_response_and_closes_without_restart() {
    let path = std::path::Path::new("/usr/bin/cat");
    let mut session = Session::start(path, &pin_file(path), Duration::from_secs(3)).unwrap();
    assert_eq!(session.state(), SessionState::Waiting);
    session.send(Request::Open(b"bad video")).unwrap();
    assert_eq!(session.receive(), Err(VideoError::BackendFault));
    assert_eq!(session.state(), SessionState::Closed);
    assert_eq!(session.send(Request::Play), Err(VideoError::BackendFault));
}

#[test]
fn helper_does_not_inherit_non_cloexec_descriptors() {
    use std::os::fd::AsRawFd;
    let (_tmp, path) = fake_helper();
    let null = std::fs::File::open("/dev/null").unwrap();
    let fd = unsafe { libc::fcntl(null.as_raw_fd(), libc::F_DUPFD, 100) };
    assert!(fd >= 100);
    let mut session = Session::start(&path, &pin_file(&path), Duration::from_secs(3)).unwrap();
    session.send(Request::Open(format!("fd:{fd}").as_bytes())).unwrap();
    let result = session.receive();
    unsafe { libc::close(fd) };
    assert_eq!(result, Ok(Some(Response::Ready(0))));
}

use std::time::Duration;

fn fake_helper() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("fake-helper");
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/linux_video_fake.rs");
    assert!(std::process::Command::new("rustc").arg("--edition=2024").arg(source).arg("-o").arg(&path).status().unwrap().success());
    (tmp, path)
}

#[test]
fn session_kills_and_closes_after_timeout_or_child_death() {
    let (_tmp, path) = fake_helper();
    for (media, expected) in [(b"stall".as_slice(), VideoError::Timeout), (b"die".as_slice(), VideoError::BackendFault)] {
        let mut session = Session::start(&path, &pin_file(&path), Duration::from_millis(300)).unwrap();
        session.send(Request::Open(media)).unwrap();
        assert_eq!(session.receive(), Err(expected));
        assert_eq!(session.state(), SessionState::Closed);
        assert_eq!(session.send(Request::Play), Err(VideoError::BackendFault));
    }
}

#[test]
fn session_times_out_when_helper_stops_reading_media() {
    let (_tmp, path) = fake_helper();
    let mut session = Session::start(&path, &pin_file(&path), Duration::from_millis(300)).unwrap();
    assert_eq!(session.send(Request::Open(&vec![0; 1024 * 1024])), Err(VideoError::Timeout));
    assert_eq!(session.state(), SessionState::Closed);
}

#[test]
fn opening_and_poster_deadline_starts_with_request() {
    let (_tmp, path) = fake_helper();
    for poster in [false, true] {
        let mut session = Session::start(&path, &pin_file(&path), Duration::from_millis(300)).unwrap();
        session.send(if poster { Request::Poster(b"ok") } else { Request::Open(b"ok") }).unwrap();
        std::thread::sleep(Duration::from_millis(450));
        assert_eq!(session.receive(), Err(VideoError::Timeout));
    }
}

#[test]
fn play_deadline_survives_delayed_receive_but_idle_pause_does_not_expire() {
    let (_tmp, path) = fake_helper();
    let mut session = Session::start(&path, &pin_file(&path), Duration::from_millis(300)).unwrap();
    session.send(Request::Open(b"ok")).unwrap();
    assert_eq!(session.receive(), Ok(Some(Response::Ready(0))));
    std::thread::sleep(Duration::from_millis(450));
    assert_eq!(session.receive(), Ok(None));
    session.send(Request::Play).unwrap();
    std::thread::sleep(Duration::from_millis(450));
    assert_eq!(session.receive(), Err(VideoError::Timeout));
}

#[test]
fn playing_frame_extends_progress_deadline() {
    let (_tmp, path) = fake_helper();
    let mut session = Session::start(&path, &pin_file(&path), Duration::from_millis(400)).unwrap();
    session.send(Request::Open(b"progress")).unwrap();
    assert_eq!(session.receive(), Ok(Some(Response::Ready(0))));
    session.send(Request::Play).unwrap();
    std::thread::sleep(Duration::from_millis(250));
    assert!(matches!(session.receive(), Ok(Some(Response::Frame { pts_ms: 7, .. }))));
    assert!(matches!(session.receive(), Ok(Some(Response::Frame { pts_ms: 8, .. }))));
}

#[test]
fn seek_requires_known_duration_without_writing_a_request() {
    let (_tmp, path) = fake_helper();
    let mut session = Session::start(&path, &pin_file(&path), Duration::from_secs(3)).unwrap();
    session.send(Request::Open(b"ok")).unwrap();
    assert_eq!(session.receive(), Ok(Some(Response::Ready(0))));
    assert_eq!(session.send(Request::Seek(1)), Err(VideoError::BackendFault));
    assert_eq!(session.state(), SessionState::Paused);
    session.send(Request::Play).unwrap();
    assert!(matches!(session.receive(), Ok(Some(Response::Frame { .. }))));
}

#[test]
#[ignore = "requires a built GStreamer helper"]
fn asynchronous_player_decodes_real_video_in_memory() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    let path = std::path::PathBuf::from(std::env::var_os("GNOBBI_TEST_GST_HELPER").unwrap());
    let backend = Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(15));
    assert!(backend.available());
    let player = LinuxPlayback::open(backend, std::sync::Arc::from(&include_bytes!("../../matrix-engine/tests/fixtures/red.mp4")[..]));
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while !player.ready() { assert!(std::time::Instant::now() < deadline && player.error().is_none()); std::thread::yield_now(); }
    player.play();
    let mut image = None;
    while image.is_none() { assert!(std::time::Instant::now() < deadline && player.error().is_none()); image = player.frame(); std::thread::yield_now(); }
    let image = image.unwrap();
    assert_eq!((image.width, image.height), (64, 48));
    assert!(image.rgba[(24 * 64 + 32) * 4] > 200);
    while !player.ended() { assert!(std::time::Instant::now() < deadline && player.error().is_none()); std::thread::yield_now(); }
    player.seek(0.5);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while player.ended() || (player.position() - 0.5).abs() > 0.15 {
        assert!(std::time::Instant::now() < deadline && player.error().is_none(), "seek after end not reflected: {}", player.position());
        std::thread::yield_now();
    }
    player.set_looping(true);
    player.play();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while player.ended() || player.position() > 0.5 { assert!(std::time::Instant::now() < deadline && player.error().is_none()); std::thread::yield_now(); }
    let mut previous = 0.0;
    loop {
        assert!(std::time::Instant::now() < deadline && player.error().is_none());
        let position = player.position();
        if previous > 0.5 && position + 0.2 < previous { break; }
        previous = position;
        std::thread::yield_now();
    }
    assert!(!player.ended());
    player.stop();
}

#[test]
fn asynchronous_player_reports_end_replay_and_codec_error() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !condition() { assert!(std::time::Instant::now() < deadline); std::thread::yield_now(); }
    }
    let (_tmp, path) = fake_helper();
    let backend = Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3));
    let ended = LinuxPlayback::open(backend.clone(), std::sync::Arc::from(&b"finish"[..]));
    wait_for(|| ended.ready());
    ended.play();
    wait_for(|| ended.ended());
    ended.play();
    wait_for(|| ended.position() == 0.002 && ended.ended());
    let error = LinuxPlayback::open(backend, std::sync::Arc::from(&b"codec-error"[..]));
    wait_for(|| error.ready());
    error.play();
    wait_for(|| error.stopped());
    assert_eq!(error.error(), Some(VideoError::UnsupportedCodec));
}

#[test]
fn asynchronous_player_rejects_unrepresentable_seek() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    let (_tmp, path) = fake_helper();
    let player = LinuxPlayback::open(Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3)), std::sync::Arc::from(&b"interactive"[..]));
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !player.ready() { assert!(std::time::Instant::now() < deadline); std::thread::yield_now(); }
    player.seek(f64::MAX);
    while player.error().is_none() { assert!(std::time::Instant::now() < deadline, "invalid seek was silently accepted"); std::thread::yield_now(); }
    assert_eq!(player.error(), Some(VideoError::InvalidMedia));
}

#[test]
fn asynchronous_player_rejects_seek_beyond_duration() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    let (_tmp, path) = fake_helper();
    let player = LinuxPlayback::open(Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3)), std::sync::Arc::from(&b"interactive"[..]));
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !player.ready() { assert!(std::time::Instant::now() < deadline); std::thread::yield_now(); }
    player.seek(1.001);
    while !player.stopped() { assert!(std::time::Instant::now() < deadline); std::thread::yield_now(); }
    assert_eq!(player.error(), Some(VideoError::InvalidMedia));
}

#[test]
fn asynchronous_player_controls_and_unknown_duration() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !condition() { assert!(std::time::Instant::now() < deadline); std::thread::yield_now(); }
    }
    let (_tmp, path) = fake_helper();
    let player = LinuxPlayback::open(Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3)), std::sync::Arc::from(&b"interactive"[..]));
    player.set_looping(true);
    wait_for(|| player.ready());
    assert_eq!(player.duration(), 1.0);
    player.play();
    wait_for(|| player.position() == 0.2);
    let mut frame = None;
    wait_for(|| { frame = player.frame(); frame.is_some() });
    assert_eq!(frame.unwrap().rgba, [9, 8, 7, 6]);
    player.pause();
    wait_for(|| !player.playing());
    player.seek(0.5);
    wait_for(|| player.position() == 0.5);
    player.play();
    wait_for(|| player.playing());
    player.stop();
    wait_for(|| player.stopped());
    let unknown = LinuxPlayback::open(Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3)), std::sync::Arc::from(&b"unknown"[..]));
    wait_for(|| unknown.ready());
    assert_eq!(unknown.duration(), 0.0);
    unknown.seek(0.5);
    unknown.play();
    wait_for(|| unknown.position() == 0.1);
    assert_eq!(unknown.error(), None);
}

#[test]
fn asynchronous_player_stops_while_playing_and_reports_helper_death() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    let (_tmp, path) = fake_helper();
    let backend = Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3));
    let player = LinuxPlayback::open(backend, std::sync::Arc::from(&b"silent-playing"[..]));
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !player.ready() && std::time::Instant::now() < deadline { std::thread::yield_now(); }
    assert!(player.ready());
    player.play();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !player.playing() && std::time::Instant::now() < deadline { std::thread::yield_now(); }
    assert!(player.playing());
    player.stop();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !player.stopped() && std::time::Instant::now() < deadline { std::thread::yield_now(); }
    assert!(player.stopped());
    let backend = Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3));
    let dead = LinuxPlayback::open(backend, std::sync::Arc::from(&b"die"[..]));
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while dead.error().is_none() && std::time::Instant::now() < deadline { std::thread::yield_now(); }
    assert_eq!(dead.error(), Some(VideoError::BackendFault));
}

#[test]
fn playing_read_can_yield_to_pause_and_stop_without_losing_partial_packets() {
    let (_tmp, path) = fake_helper();
    let mut session = Session::start(&path, &pin_file(&path), Duration::from_secs(3)).unwrap();
    session.send(Request::Open(b"silent-playing")).unwrap();
    assert_eq!(session.receive(), Ok(Some(Response::Ready(100))));
    session.start_playback_reader().unwrap();
    session.send(Request::Play).unwrap();
    let start = std::time::Instant::now();
    assert_eq!(session.receive_for(Duration::from_millis(40)), Ok(None));
    session.send(Request::Pause).unwrap();
    session.send(Request::Seek(10)).unwrap();
    session.send(Request::Close).unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn seek_with_known_duration_is_sent() {
    let (_tmp, path) = fake_helper();
    let mut session = Session::start(&path, &pin_file(&path), Duration::from_secs(3)).unwrap();
    session.send(Request::Open(b"known")).unwrap();
    assert_eq!(session.receive(), Ok(Some(Response::Ready(100))));
    assert_eq!(session.send(Request::Seek(1)), Ok(()));
    session.send(Request::Play).unwrap();
    assert!(matches!(session.receive(), Ok(Some(Response::Frame { .. }))));
}

#[test]
fn session_poster_and_playback_deliver_memory_frames() {
    let (_tmp, path) = fake_helper();
    let mut poster = Session::start(&path, &pin_file(&path), Duration::from_secs(3)).unwrap();
    poster.send(Request::Poster(b"ok")).unwrap();
    assert_eq!(poster.receive(), Ok(Some(Response::Frame { pts_ms: 7, width: 1, height: 1, rgba: vec![9,8,7,6] })));
    assert_eq!(poster.state(), SessionState::Closed);
    let mut player = Session::start(&path, &pin_file(&path), Duration::from_secs(3)).unwrap();
    player.send(Request::Open(b"ok")).unwrap();
    assert_eq!(player.receive(), Ok(Some(Response::Ready(0))));
    assert_eq!(player.state(), SessionState::Paused);
    assert_eq!(player.receive(), Ok(None));
    player.send(Request::Play).unwrap();
    assert_eq!(player.receive(), Ok(Some(Response::Frame { pts_ms: 7, width: 1, height: 1, rgba: vec![9,8,7,6] })));
    assert_eq!(player.receive(), Ok(Some(Response::Ended)));
    assert_eq!(player.state(), SessionState::Ended);
}

fn pin_file(path: &std::path::Path) -> Pin {
    let data = std::fs::read(path).unwrap();
    Pin { len: data.len() as u64, sha256: Sha256::digest(&data).into() }
}

#[cfg(feature = "linux-video-helper")]
#[test]
fn probe_starts_verified_stub_and_reports_unavailable() {
    let path = std::path::Path::new(env!("CARGO_BIN_EXE_gnobbi-video-gst-stub"));
    assert_eq!(probe(path, &pin_file(path), Duration::from_secs(3)), Err(VideoError::Unavailable));
}

#[test]
fn probe_executes_verified_elf_and_accepts_available() {
    let path = std::path::Path::new("/usr/bin/cat");
    assert_eq!(probe(path, &pin_file(path), Duration::from_secs(3)), Ok(()));
}

#[test]
fn fifo_helper_is_rejected_without_waiting_for_a_writer() {
    use std::os::unix::ffi::OsStrExt;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("helper");
    let cpath = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o700) }, 0);
    let (tx, rx) = std::sync::mpsc::channel();
    let thread_path = path.clone();
    let thread = std::thread::spawn(move || {
        let result = probe(&thread_path, &Pin { len: 1, sha256: [0; 32] }, Duration::from_millis(100));
        let _ = tx.send(result);
    });
    let result = rx.recv_timeout(Duration::from_secs(1));
    let _wake = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    thread.join().unwrap();
    assert_eq!(result, Ok(Err(VideoError::Unavailable)));
}

#[test]
fn probe_times_out() {
    let path = std::path::Path::new("/usr/bin/tail");
    assert_eq!(probe(path, &pin_file(path), Duration::from_millis(100)), Err(VideoError::Timeout));
}

#[test]
fn invalid_verified_executable_reports_spawn_failure() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("helper");
    std::fs::write(&path, b"not an executable").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(probe(&path, &pin_file(&path), Duration::from_secs(2)), Err(VideoError::Unavailable));
}

#[test]
fn probe_maps_loader_or_early_exit_to_unavailable() {
    let path = std::path::Path::new("/usr/bin/true");
    assert_eq!(probe(path, &pin_file(path), Duration::from_secs(3)), Err(VideoError::Unavailable));
}

use sha2::{Digest, Sha256};

#[test]
fn unpinned_build_does_not_probe_adjacent_helper() {
    assert_eq!(matrix_desktop::linux_video_helper::packaged_probe(), Err(VideoError::Unavailable));
}

#[test]
fn frame_geometry_must_match_payload() {
    let mut packet = vec![3];
    packet.extend_from_slice(&20u32.to_le_bytes());
    packet.extend_from_slice(&7u64.to_le_bytes());
    packet.extend_from_slice(&1u32.to_le_bytes());
    packet.extend_from_slice(&1u32.to_le_bytes());
    packet.extend_from_slice(&[1, 2, 3, 4]);
    assert_eq!(read_response(&mut &packet[..]), Ok(Response::Frame { pts_ms: 7, width: 1, height: 1, rgba: vec![1, 2, 3, 4] }));
    packet[13] = 2;
    assert_eq!(read_response(&mut &packet[..]), Err(VideoError::BackendFault));
}

#[test]
fn helper_is_only_accepted_with_matching_pin_and_executable_file() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("helper");
    let bytes = b"test helper";
    let pin = Pin { len: bytes.len() as u64, sha256: Sha256::digest(bytes).into() };
    assert!(matches!(verify_helper(&path, &pin), Err(VideoError::Unavailable)));
    fs::write(&path, bytes).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(verify_helper(&path, &pin), Err(VideoError::Unavailable)));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(verify_helper(&path, &pin).is_ok());
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(matches!(verify_helper(&link, &pin), Err(VideoError::Unavailable)));
    fs::write(&path, b"evil helper").unwrap();
    assert!(matches!(verify_helper(&path, &pin), Err(VideoError::Unavailable)));
}

#[cfg(feature = "linux-video-helper")]
#[test]
fn helper_stub_rejects_handshake_without_backend() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst-stub"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"\x01\x02\0\0\0\x01\0").unwrap();
    assert_eq!(read_response(child.stdout.as_mut().unwrap()), Ok(Response::Error(VideoError::Unavailable)));
    assert!(child.wait().unwrap().success());
}


#[test]
fn available_v1_is_accepted() {
    assert_eq!(read_response(&mut &b"\x01\x02\0\0\0\x01\0"[..]).unwrap(), Response::Available);
}

#[test]
fn oversized_frame_is_rejected_before_allocation() {
    let mut packet = vec![3];
    packet.extend_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(read_response(&mut &packet[..]), Err(VideoError::BackendFault));
}

fn frame_packet(width: u32, height: u32, payload: usize) -> Vec<u8> {
    let mut packet = vec![3];
    packet.extend_from_slice(&((16 + payload) as u32).to_le_bytes());
    packet.extend_from_slice(&0u64.to_le_bytes());
    packet.extend_from_slice(&width.to_le_bytes());
    packet.extend_from_slice(&height.to_le_bytes());
    packet.extend(std::iter::repeat_n(0u8, payload));
    packet
}

#[test]
fn degenerate_frame_geometry_is_a_fault_never_a_panic() {
    for (w, h, n) in [(0, 0, 0), (0, 1, 4), (1, 0, 4), (1, 1, 0), (1, 1, 3), (1, 1, 5), (2, 2, 4), (4097, 1, 4097 * 4), (1, 4097, 4097 * 4)] {
        assert_eq!(read_response(&mut &frame_packet(w, h, n)[..]), Err(VideoError::BackendFault), "{w}x{h} payload {n}");
    }
    assert!(read_response(&mut &frame_packet(1, 1, 4)[..]).is_ok());
    // Truncated stream: the header promises more bytes than arrive.
    let packet = frame_packet(2, 2, 16);
    assert_eq!(read_response(&mut &packet[..packet.len() - 1]), Err(VideoError::BackendFault));
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !condition() { assert!(std::time::Instant::now() < deadline, "condition not reached"); std::thread::yield_now(); }
}

#[test]
fn the_player_passes_the_mute_on_and_follows_what_the_helper_says_about_the_sound() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    let (_tmp, path) = fake_helper();
    let backend = Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3));
    let player = LinuxPlayback::open(backend, std::sync::Arc::from(&b"sound"[..]));
    assert!(!player.has_sound(), "nothing to mute before the helper says so");
    wait_until(|| player.ready());
    assert!(player.has_sound() && !player.silent());
    player.mute(false);
    wait_until(|| player.silent());
    assert!(!player.has_sound() && !player.failed());
}

#[test]
fn a_player_for_pictures_alone_asks_the_helper_for_no_sound() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    let (_tmp, path) = fake_helper();
    let backend = Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3));
    let player = LinuxPlayback::open_pictures(backend, std::sync::Arc::from(&b"sound"[..]));
    wait_until(|| player.ready());
    assert!(!player.has_sound() && !player.silent() && !player.failed());
}

#[test]
fn unavailable_backend_reports_unavailable_and_every_call_is_inert() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    let player = LinuxPlayback::open(Backend::Unavailable, std::sync::Arc::from(&b"video"[..]));
    wait_until(|| player.stopped());
    assert_eq!(player.error(), Some(VideoError::Unavailable));
    assert!(player.failed());
    for _ in 0..3 { player.play(); player.pause(); player.seek(0.5); player.set_looping(true); player.mute(true); }
    assert!(!player.ready() && !player.playing() && !player.ended());
    assert_eq!((player.position(), player.duration()), (0.0, 0.0));
    assert!(player.frame().is_none());
    assert_eq!(player.error(), Some(VideoError::Unavailable));
}

#[test]
fn player_state_machine_ignores_invalid_transitions() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    let (_tmp, path) = fake_helper();
    let open = |media: &'static [u8]| LinuxPlayback::open(Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3)), std::sync::Arc::from(media));
    // Paused -> pause: nothing happens; repeated play while playing: still one clean playing state.
    let player = open(b"interactive");
    wait_until(|| player.ready());
    assert!(!player.playing() && !player.ended());
    player.pause(); player.pause();
    player.play(); player.play(); player.play();
    wait_until(|| player.playing() && player.position() == 0.1);
    player.pause(); player.pause();
    wait_until(|| !player.playing());
    player.play();
    wait_until(|| player.playing());
    assert_eq!(player.error(), None);
    // After stop every call is inert and nothing panics.
    player.stop(); player.stop();
    wait_until(|| player.stopped());
    player.play(); player.pause(); player.seek(0.2); player.set_looping(false);
    assert!(player.stopped());
    // End of stream: pause is ignored (not playing), play restarts, a negative or NaN seek is a clean InvalidMedia.
    let ended = open(b"finish");
    wait_until(|| ended.ready());
    ended.play();
    wait_until(|| ended.ended());
    ended.pause();
    ended.pause();
    ended.play();
    wait_until(|| ended.position() == 0.002 && ended.ended());
    assert_eq!(ended.error(), None);
    for bad in [-1.0, f64::NAN, f64::INFINITY] {
        let p = open(b"interactive");
        wait_until(|| p.ready());
        p.seek(bad);
        wait_until(|| p.error().is_some());
        assert_eq!(p.error(), Some(VideoError::InvalidMedia), "seek {bad}");
    }
}

#[test]
fn flooding_commands_faults_the_player_instead_of_blocking_the_ui() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    let (_tmp, path) = fake_helper();
    let player = LinuxPlayback::open(Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3)), std::sync::Arc::from(&b"silent-playing"[..]));
    let start = std::time::Instant::now();
    for _ in 0..10_000 { player.pause(); }
    assert!(start.elapsed() < Duration::from_secs(1), "command() must never block the UI thread");
    wait_until(|| player.stopped());
    assert_eq!(player.error(), Some(VideoError::BackendFault));
}

#[test]
fn dropping_the_player_while_playing_releases_it_without_blocking() {
    use matrix_desktop::linux_video_playback::LinuxPlayback;
    use matrix_desktop::video_backend::Playback;
    let (_tmp, path) = fake_helper();
    let player = LinuxPlayback::open(Backend::detect(path.clone(), pin_file(&path), Duration::from_secs(3)), std::sync::Arc::from(&b"silent-playing"[..]));
    wait_until(|| player.ready());
    player.play();
    wait_until(|| player.playing());
    let start = std::time::Instant::now();
    drop(player);
    assert!(start.elapsed() < Duration::from_millis(500), "drop must only signal the worker");
}
