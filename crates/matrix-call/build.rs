//! webrtc-sys downloads the prebuilt libwebrtc without checking it: nothing of this crate builds
//! unless the library linked is the one expected here. Android and iOS: LiveKit's prebuilt, pinned by
//! hash (`packaging/fetch-libwebrtc.sh`). Desktop: LiveKit's carries FFmpeg and H.264, so only what
//! `packaging/build-libwebrtc.sh` built from the pinned revision.

use sha2::{Digest, Sha256};
use std::{env, fs, io, path::PathBuf};

/// Holds the WebRTC revision that `packaging/build-libwebrtc.sh` builds.
const GCLIENT: &str = include_str!("../../vendor/webrtc-sys-0.4.2/libwebrtc/.gclient");

/// (target, library, its SHA-256 in LiveKit's `webrtc-a6e4448` release; `None`: built by us).
const PINNED: &[(&str, &str, Option<&str>)] = &[
    ("x86_64-unknown-linux-gnu", "lib/libwebrtc.a", None),
    (
        "aarch64-linux-android",
        "lib/libwebrtc.a",
        Some("fadc61504d3ea48309b3dcade9806231b676dad9344cc6551f6e8c2b401f3a84"),
    ),
    ("x86_64-pc-windows-msvc", "lib/webrtc.lib", None),
    ("aarch64-apple-darwin", "lib/libwebrtc.a", None),
    ("x86_64-apple-darwin", "lib/libwebrtc.a", None),
    (
        "aarch64-apple-ios",
        "lib/libwebrtc.a",
        Some("289bec39d475230e6ef078208b02fd11953e2e2f85199cbcc71a9e4e92807837"),
    ),
    (
        "aarch64-apple-ios-sim",
        "lib/libwebrtc.a",
        Some("8c61802288b404f24cf81cefa9486b68842be251ce682302d6d4787883cd8072"),
    ),
];

fn main() {
    println!("cargo:rerun-if-env-changed=LK_CUSTOM_WEBRTC");
    let target = env::var("TARGET").unwrap();
    let Some((_, name, pinned)) = PINNED.iter().find(|(t, ..)| *t == target) else {
        panic!("calls: no pinned libwebrtc for {target}");
    };
    let features = env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    assert!(
        !target.ends_with("windows-msvc") || features.split(',').any(|f| f == "crt-static"),
        "calls: libwebrtc needs the static C runtime, build with -C target-feature=+crt-static"
    );
    let dir = env::var_os("LK_CUSTOM_WEBRTC")
        .expect("calls: set LK_CUSTOM_WEBRTC, see packaging/build-libwebrtc.sh (desktop) or fetch-libwebrtc.sh");
    let dir = PathBuf::from(dir);
    let lib = dir.join(name);
    println!("cargo:rerun-if-changed={}", lib.display());
    let mut hash = Sha256::new();
    let mut file = fs::File::open(&lib).expect("calls: libwebrtc not found");
    io::copy(&mut file, &mut hash).expect("calls: libwebrtc not readable");
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let Some(pinned) = pinned else {
        let info = dir.join("gnobbi-libwebrtc.txt");
        println!("cargo:rerun-if-changed={}", info.display());
        let text = fs::read_to_string(&info).unwrap_or_else(|_| {
            panic!(
                "calls: {} missing: build libwebrtc with packaging/build-libwebrtc.sh",
                info.display()
            )
        });
        let value = |key| text.lines().find_map(|l| l.strip_prefix(key)).unwrap_or("");
        assert!(
            GCLIENT.contains(&format!("webrtc.git@{}'", value("revision "))),
            "calls: {} is not built from the pinned WebRTC revision",
            lib.display()
        );
        assert_eq!(
            found,
            value("sha256 "),
            "calls: {} changed after it was built",
            lib.display()
        );
        return;
    };
    assert_eq!(
        &found,
        pinned,
        "calls: {} is not the pinned libwebrtc",
        lib.display()
    );
}
