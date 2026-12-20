#![cfg(target_os = "linux")]
use matrix_desktop::linux_video_protocol::{read_response, Response, VideoError};
#[cfg(feature = "linux-video-helper")]
use std::{io::Write, process::{Command, Stdio}};
use matrix_desktop::linux_video_helper::{verify_helper, probe, Pin};
use std::time::Duration;

fn pin_file(path: &std::path::Path) -> Pin {
    let data = std::fs::read(path).unwrap();
    Pin { len: data.len() as u64, sha256: Sha256::digest(&data).into() }
}

#[cfg(feature = "linux-video-helper")]
#[test]
fn probe_starts_verified_stub_and_reports_unavailable() {
    let path = std::path::Path::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"));
    assert_eq!(probe(path, &pin_file(path), Duration::from_secs(3)), Err(VideoError::Unavailable));
}

#[test]
fn probe_executes_verified_elf_and_accepts_available() {
    let path = std::path::Path::new("/usr/bin/cat");
    assert_eq!(probe(path, &pin_file(path), Duration::from_secs(3)), Ok(()));
}

#[test]
fn probe_times_out() {
    let path = std::path::Path::new("/usr/bin/tail");
    assert_eq!(probe(path, &pin_file(path), Duration::from_millis(100)), Err(VideoError::Timeout));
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
    let mut child = Command::new(env!("CARGO_BIN_EXE_gnobbi-video-gst"))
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
