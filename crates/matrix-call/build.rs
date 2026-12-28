//! webrtc-sys downloads the prebuilt libwebrtc without checking it: nothing of this crate builds
//! unless the library linked is the one pinned here. Get it with `packaging/fetch-libwebrtc.sh`.

use sha2::{Digest, Sha256};
use std::{env, fs, io, path::PathBuf};

/// (target, library, its SHA-256) of LiveKit's `webrtc-a6e4448` release.
const PINNED: &[(&str, &str, &str)] = &[
    (
        "x86_64-unknown-linux-gnu",
        "lib/libwebrtc.a",
        "538c526a1e160456d1be12c6c89e7750e8cee7e34cea52de48405958f1632b72",
    ),
    (
        "aarch64-linux-android",
        "lib/libwebrtc.a",
        "fadc61504d3ea48309b3dcade9806231b676dad9344cc6551f6e8c2b401f3a84",
    ),
    (
        "x86_64-pc-windows-msvc",
        "lib/webrtc.lib",
        "e689652042882eabab203d3763a2d83095813f9cf62d7cbf0ee0999a431caf86",
    ),
    (
        "aarch64-apple-darwin",
        "lib/libwebrtc.a",
        "f2c2886fa42a87874bfccfcc805527821be8d57cc4865e4a8e9156860b7269f9",
    ),
    (
        "x86_64-apple-darwin",
        "lib/libwebrtc.a",
        "151e255629ae6c8571feda23a4c00cbe8d900fc955acbb2b0c5b89b0e3bfff4c",
    ),
    (
        "aarch64-apple-ios",
        "lib/libwebrtc.a",
        "289bec39d475230e6ef078208b02fd11953e2e2f85199cbcc71a9e4e92807837",
    ),
    (
        "aarch64-apple-ios-sim",
        "lib/libwebrtc.a",
        "8c61802288b404f24cf81cefa9486b68842be251ce682302d6d4787883cd8072",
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
        .expect("calls: set LK_CUSTOM_WEBRTC to the output of packaging/fetch-libwebrtc.sh");
    let lib = PathBuf::from(dir).join(name);
    println!("cargo:rerun-if-changed={}", lib.display());
    let mut hash = Sha256::new();
    let mut file = fs::File::open(&lib).expect("calls: libwebrtc not found");
    io::copy(&mut file, &mut hash).expect("calls: libwebrtc not readable");
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        &found,
        pinned,
        "calls: {} is not the pinned libwebrtc",
        lib.display()
    );
}
