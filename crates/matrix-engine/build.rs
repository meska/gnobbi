// Builds the Swift wrapper of the Apple 26 speech backend (packaging/apple/stt) as a static
// library. Deployment targets stay at the app's minimum (iOS 17, macOS 12) so every symbol of
// the Speech module is weak-linked behind #available(26).
use std::{env, path::PathBuf, process::Command};

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().expect("xcrun");
    assert!(out.status.success(), "{cmd:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// VP8 on Apple (`vp8`): the shim over libvpx, compiled with the headers that come with the libwebrtc the app links.
#[cfg(feature = "vp8")]
fn vp8() {
    if env::var("CARGO_CFG_TARGET_VENDOR").as_deref() != Ok("apple") {
        return;
    }
    println!("cargo:rerun-if-changed=csrc/vp8.c");
    println!("cargo:rerun-if-env-changed=LK_CUSTOM_WEBRTC");
    let webrtc = PathBuf::from(env::var_os("LK_CUSTOM_WEBRTC").expect("vp8: set LK_CUSTOM_WEBRTC, see packaging/build-libwebrtc.sh (desktop) or fetch-libwebrtc.sh"));
    cc::Build::new().file("csrc/vp8.c").include(webrtc.join("include/third_party/libvpx/source/libvpx")).compile("gnobbi_vp8");
    if env::var_os("CARGO_FEATURE_VP8_LINK").is_some() {
        println!("cargo:rustc-link-search=native={}", webrtc.join("lib").display());
        // Not bundled into this crate's rlib: the whole library is hundreds of MB.
        println!("cargo:rustc-link-lib=static:-bundle=webrtc");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "vp8")]
    vp8();
    println!("cargo:rerun-if-changed=../../packaging/apple/stt/gnobbi_stt.swift");
    if env::var_os("CARGO_FEATURE_STT_APPLE").is_none() || env::var("CARGO_CFG_TARGET_VENDOR").as_deref() != Ok("apple") {
        return;
    }
    let (os, abi, arch) = (env::var("CARGO_CFG_TARGET_OS").unwrap(), env::var("CARGO_CFG_TARGET_ABI").unwrap_or_default(), env::var("CARGO_CFG_TARGET_ARCH").unwrap());
    let arch = if arch == "aarch64" { "arm64" } else { arch.as_str() };
    let sim = abi == "sim" || arch == "x86_64" && os == "ios";
    let (sdk, plat, target) = match (os.as_str(), sim) {
        ("macos", _) => ("macosx", "macosx", format!("{arch}-apple-macos{}", env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or("12.0".into()))),
        ("ios", false) => ("iphoneos", "iphoneos", format!("{arch}-apple-ios{}", env::var("IPHONEOS_DEPLOYMENT_TARGET").unwrap_or("17.0".into()))),
        ("ios", true) => ("iphonesimulator", "iphonesimulator", format!("{arch}-apple-ios{}-simulator", env::var("IPHONEOS_DEPLOYMENT_TARGET").unwrap_or("17.0".into()))),
        (other, _) => panic!("stt-apple: unsupported Apple OS {other}"),
    };
    let sdk_path = run(Command::new("xcrun").args(["--sdk", sdk, "--show-sdk-path"]));
    let swiftc = run(Command::new("xcrun").args(["--sdk", sdk, "--find", "swiftc"]));
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let source = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../packaging/apple/stt/gnobbi_stt.swift");
    run(Command::new(&swiftc).args(["-target", &target, "-sdk", &sdk_path, "-swift-version", "5", "-O", "-parse-as-library", "-emit-library", "-static", "-module-name", "gnobbi_stt", "-o"])
        .arg(out.join("libgnobbi_stt.a")).arg(&source));
    // Swift runtime and back-deployment shims (needed when the deployment target is below the OS that ships them).
    let toolchain = PathBuf::from(&swiftc).parent().unwrap().join("../lib/swift").join(plat);
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-search=native={}", toolchain.display());
    println!("cargo:rustc-link-search=native={sdk_path}/usr/lib/swift");
    println!("cargo:rustc-link-lib=static=gnobbi_stt");
    // For this package's own test binaries; the app binary adds the same rpath in its packaging script.
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}
