#![cfg(target_os = "linux")]
#[path = "../../matrix-desktop/src/linux_video_protocol.rs"]
mod protocol;
use protocol::{read_response, write_request, Request, Response, VideoError};
use std::process::{Command, Stdio};

#[test]
fn real_helper_decodes_a_red_poster_from_memory() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Poster(include_bytes!("../../matrix-engine/tests/fixtures/red.mp4"))).unwrap();
    match read_response(&mut output).unwrap() {
        Response::Frame { width, height, rgba, .. } => {
            assert_eq!((width, height), (64, 48));
            let px = &rgba[(24 * 64 + 32) * 4..][..4];
            assert!(px[0] > 200 && px[1] < 60 && px[2] < 60 && px[3] == 255);
        }
        other => panic!("expected a red poster, got {other:?}"),
    }
    drop(input);
    assert!(child.wait().unwrap().success());
}

fn decode(bytes: &[u8]) -> Response {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Poster(bytes)).unwrap();
    let response = read_response(&mut output).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
    response
}

#[test]
fn fading_video_skips_black_frames() {
    let Response::Frame { width, height, rgba, .. } = decode(include_bytes!("../../matrix-engine/tests/fixtures/fade.mp4")) else { panic!("missing frame") };
    let px = &rgba[((height as usize / 2) * width as usize + width as usize / 2) * 4..][..4];
    assert!(px[0] > 200 && px[1] < 60 && px[2] < 60, "{px:?}");
}

#[test]
fn open_video_prepares_paused_before_playback() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Open(include_bytes!("../../matrix-engine/tests/fixtures/red.mp4"))).unwrap();
    assert!(matches!(read_response(&mut output), Ok(Response::Ready(_))));
    write_request(&mut input, Request::Close).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn playing_real_video_emits_frames_and_end() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Open(include_bytes!("../../matrix-engine/tests/fixtures/red.mp4"))).unwrap();
    assert!(matches!(read_response(&mut output), Ok(Response::Ready(_))));
    write_request(&mut input, Request::Play).unwrap();
    let mut frames = 0;
    loop {
        match read_response(&mut output).unwrap() {
            Response::Frame { width: 64, height: 48, .. } => frames += 1,
            Response::Ended => break,
            other => panic!("unexpected playback response {other:?}"),
        }
    }
    assert!(frames > 0);
    write_request(&mut input, Request::Close).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn looping_real_video_restarts_without_ending() {
    use std::{os::fd::AsRawFd, time::{Duration, Instant}};
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Open(include_bytes!("../../matrix-engine/tests/fixtures/red.mp4"))).unwrap();
    assert!(matches!(read_response(&mut output), Ok(Response::Ready(_))));
    write_request(&mut input, Request::Loop(true)).unwrap();
    write_request(&mut input, Request::Play).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut last = 0;
    let mut restarted = false;
    while Instant::now() < deadline {
        let mut poll = libc::pollfd { fd: output.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        if unsafe { libc::poll(&mut poll, 1, 200) } != 1 { continue; }
        match read_response(&mut output).unwrap() {
            Response::Frame { pts_ms, .. } => { if pts_ms < last { restarted = true; break; } last = pts_ms; }
            other => panic!("unexpected loop response: {other:?}"),
        }
    }
    if !restarted { let _ = child.kill(); let _ = child.wait(); panic!("video did not loop"); }
    write_request(&mut input, Request::Close).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn replay_after_end_produces_another_frame() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Open(include_bytes!("../../matrix-engine/tests/fixtures/red.mp4"))).unwrap();
    assert!(matches!(read_response(&mut output), Ok(Response::Ready(_))));
    write_request(&mut input, Request::Play).unwrap();
    while !matches!(read_response(&mut output).unwrap(), Response::Ended) {}
    write_request(&mut input, Request::Play).unwrap();
    assert!(matches!(read_response(&mut output), Ok(Response::Frame { .. })));
    write_request(&mut input, Request::Close).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn seek_after_end_emits_a_new_paused_frame() {
    use std::os::fd::AsRawFd;
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Open(include_bytes!("../../matrix-engine/tests/fixtures/red.mp4"))).unwrap();
    assert!(matches!(read_response(&mut output), Ok(Response::Ready(_))));
    write_request(&mut input, Request::Play).unwrap();
    while !matches!(read_response(&mut output), Ok(Response::Ended)) {}
    write_request(&mut input, Request::Seek(500)).unwrap();
    let mut poll = libc::pollfd { fd: output.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    if unsafe { libc::poll(&mut poll, 1, 3000) } != 1 { let _ = child.kill(); let _ = child.wait(); panic!("no frame after seek at end"); }
    let response = read_response(&mut output).unwrap();
    assert!(matches!(response, Response::Frame { pts_ms: 450..=550, .. }), "unexpected PTS: {:?}", match response { Response::Frame { pts_ms, .. } => Some(pts_ms), _ => None });
    write_request(&mut input, Request::Close).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn seek_while_paused_emits_the_requested_frame() {
    use std::os::fd::AsRawFd;
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Open(include_bytes!("../../matrix-engine/tests/fixtures/fade.mp4"))).unwrap();
    let Ok(Response::Ready(duration)) = read_response(&mut output) else { panic!("missing ready") };
    assert!(duration > 2000);
    write_request(&mut input, Request::Seek(2000)).unwrap();
    let mut poll = libc::pollfd { fd: output.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let available = unsafe { libc::poll(&mut poll, 1, 3000) };
    if available != 1 { let _ = child.kill(); let _ = child.wait(); panic!("no frame after paused seek"); }
    assert!(matches!(read_response(&mut output), Ok(Response::Frame { pts_ms: 1900..=2100, .. })));
    write_request(&mut input, Request::Close).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn seek_to_exact_duration_does_not_show_an_old_frame() {
    use std::os::fd::AsRawFd;
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Open(include_bytes!("../../matrix-engine/tests/fixtures/fade.mp4"))).unwrap();
    let Ok(Response::Ready(duration)) = read_response(&mut output) else { panic!("missing ready") };
    write_request(&mut input, Request::Seek(duration)).unwrap();
    let mut poll = libc::pollfd { fd: output.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    if unsafe { libc::poll(&mut poll, 1, 3000) } != 1 { let _ = child.kill(); let _ = child.wait(); panic!("no end or frame at duration"); }
    let result = read_response(&mut output).unwrap();
    assert!(matches!(result, Response::Ended) || matches!(result, Response::Frame { pts_ms, .. } if pts_ms >= duration.saturating_sub(100)), "wrong response at {duration} ms: {:?}", match result { Response::Frame { pts_ms, .. } => Some(pts_ms), _ => None });
    write_request(&mut input, Request::Close).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn seek_then_pause_delivers_the_requested_frame() {
    use std::{io::Write, os::fd::AsRawFd};
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Open(include_bytes!("../../matrix-engine/tests/fixtures/fade.mp4"))).unwrap();
    assert!(matches!(read_response(&mut output), Ok(Response::Ready(_))));
    write_request(&mut input, Request::Play).unwrap();
    assert!(matches!(read_response(&mut output), Ok(Response::Frame { .. })));
    let mut commands = Vec::new();
    write_request(&mut commands, Request::Seek(2000)).unwrap();
    write_request(&mut commands, Request::Pause).unwrap();
    input.write_all(&commands).unwrap();
    input.flush().unwrap();
    let mut poll = libc::pollfd { fd: output.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    if unsafe { libc::poll(&mut poll, 1, 3000) } != 1 { let _ = child.kill(); let _ = child.wait(); panic!("no paused frame after seek"); }
    let response = read_response(&mut output).unwrap();
    assert!(matches!(response, Response::Frame { pts_ms: 1900..=2100, .. }), "unexpected response: {response:?}");
    write_request(&mut input, Request::Seek(1000)).unwrap();
    if unsafe { libc::poll(&mut poll, 1, 3000) } != 1 { let _ = child.kill(); let _ = child.wait(); panic!("session unusable after seek and pause"); }
    assert!(matches!(read_response(&mut output), Ok(Response::Frame { pts_ms: 900..=1100, .. })));
    write_request(&mut input, Request::Close).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn oversized_seek_is_a_managed_error_not_a_panic() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::Open(include_bytes!("../../matrix-engine/tests/fixtures/red.mp4"))).unwrap();
    assert!(matches!(read_response(&mut output), Ok(Response::Ready(_))));
    write_request(&mut input, Request::Seek(u64::MAX)).unwrap();
    assert!(matches!(read_response(&mut output), Ok(Response::Error(_))));
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn corrupt_video_returns_a_managed_error() {
    assert!(matches!(decode(b"not a video"), Response::Error(VideoError::InvalidMedia | VideoError::UnsupportedCodec)));
}

#[test]
fn missing_plugins_report_unavailable() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .env("GST_PLUGIN_SYSTEM_PATH_1_0", "").env("GST_PLUGIN_PATH_1_0", "")
        .env("GST_REGISTRY_1_0", "/dev/null")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    write_request(&mut child.stdin.take().unwrap(), Request::Hello).unwrap();
    assert_eq!(read_response(&mut child.stdout.take().unwrap()), Ok(Response::Error(VideoError::Unavailable)));
    assert!(child.wait().unwrap().success());
}

#[test]
fn theora_posters_decode_every_time() {
    let theora = include_bytes!("../../matrix-engine/tests/fixtures/theora.ogv");
    for run in 0..30 {
        assert!(matches!(decode(theora), Response::Frame { width: 320, height: 180, .. }), "run {run}");
    }
}

#[test]
fn hevc_decodes_with_the_system_decoder_like_h264() {
    assert!(matches!(decode(include_bytes!("../../matrix-engine/tests/fixtures/hevc.mp4")), Response::Frame { width: 64, height: 48, .. }));
}

#[path = "../../matrix-engine/tests/fixtures/quad_turns.rs"]
mod quad_turns;

/// A phone's recording is shown as the system player shows it: poster and played pictures follow the track matrix.
#[test]
fn posters_and_played_pictures_follow_the_track_matrix() {
    use quad_turns::{corners, turned, TURNS};
    let quad = include_bytes!("../../matrix-engine/tests/fixtures/quad.mp4");
    let mut wrong = Vec::new();
    for (name, matrix, size, expected) in TURNS {
        let clip = turned(quad, matrix);
        let shape = |response: Response| match response {
            Response::Frame { width, height, rgba, .. } => ((width as usize, height as usize), corners(width as usize, height as usize, &rgba)),
            other => panic!("{name}: expected a picture, got {other:?}"),
        };
        let poster = shape(decode(&clip));
        let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = child.stdout.take().unwrap();
        write_request(&mut input, Request::Hello).unwrap();
        assert_eq!(read_response(&mut output), Ok(Response::Available));
        write_request(&mut input, Request::Open(&clip)).unwrap();
        assert!(matches!(read_response(&mut output), Ok(Response::Ready(_))));
        write_request(&mut input, Request::Play).unwrap();
        let played = shape(read_response(&mut output).unwrap());
        drop(input);
        let _ = child.kill();
        let _ = child.wait();
        for (what, got) in [("poster", poster), ("played", played)] {
            if got != (size, expected.to_owned()) {
                wrong.push(format!("{name} {what}: {got:?}, expected {size:?} {expected}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A keyframe larger than 64 KiB, as in any 1080p video at a high bitrate: the demuxer asks for it in one read.
#[test]
fn a_video_with_a_large_keyframe_opens_and_reaches_the_end() {
    let video = include_bytes!("fixtures/big_keyframe.webm");
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = child.stdout.take().unwrap();
    write_request(&mut input, Request::Hello).unwrap();
    assert_eq!(read_response(&mut output), Ok(Response::Available));
    write_request(&mut input, Request::OpenPictures(video)).unwrap();
    let ready = read_response(&mut output);
    assert!(matches!(ready, Ok(Response::Ready(_))), "{ready:?}");
    write_request(&mut input, Request::Play).unwrap();
    let mut frames = 0;
    loop {
        match read_response(&mut output).unwrap() {
            Response::Frame { width: 320, height: 240, .. } => frames += 1,
            Response::Ended => break,
            other => panic!("unexpected playback response {other:?}"),
        }
    }
    assert!(frames > 0);
    write_request(&mut input, Request::Close).unwrap();
    drop(input);
    assert!(child.wait().unwrap().success());
}
