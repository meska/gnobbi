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
