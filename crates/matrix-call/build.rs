//! webrtc-sys downloads the prebuilt libwebrtc without checking it: nothing of this crate builds
//! unless the library linked is the one pinned here. Get it with `packaging/fetch-libwebrtc.sh`.

use sha2::{Digest, Sha256};
use std::{env, fs, io, path::PathBuf};

/// (target, SHA-256 of `lib/libwebrtc.a` of LiveKit's `webrtc-a6e4448` release).
const PINNED: &[(&str, &str)] = &[(
    "x86_64-unknown-linux-gnu",
    "538c526a1e160456d1be12c6c89e7750e8cee7e34cea52de48405958f1632b72",
)];

fn main() {
    println!("cargo:rerun-if-env-changed=LK_CUSTOM_WEBRTC");
    let target = env::var("TARGET").unwrap();
    let Some((_, pinned)) = PINNED.iter().find(|(t, _)| *t == target) else {
        panic!("calls: no pinned libwebrtc for {target}");
    };
    let dir = env::var_os("LK_CUSTOM_WEBRTC")
        .expect("calls: set LK_CUSTOM_WEBRTC to the output of packaging/fetch-libwebrtc.sh");
    let lib = PathBuf::from(dir).join("lib/libwebrtc.a");
    println!("cargo:rerun-if-changed={}", lib.display());
    let mut hash = Sha256::new();
    let mut file = fs::File::open(&lib).expect("calls: libwebrtc.a not found");
    io::copy(&mut file, &mut hash).expect("calls: libwebrtc.a not readable");
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        &found,
        pinned,
        "calls: {} is not the pinned libwebrtc",
        lib.display()
    );
}
