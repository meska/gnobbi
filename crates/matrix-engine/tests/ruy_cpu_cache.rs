//! ruy, the matrix library behind local translation, must not abort the process
//! when the CPU reports no cache at all. An abort cannot be caught in Rust, so
//! the vendored source is built with a stub cpuinfo and run as a subprocess.
#![cfg(unix)]

use std::{path::Path, process::Command};

#[test]
fn ruy_cache_params_survive_a_cpu_without_cache_information() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ruy = here.join("../../vendor/ct2rs-sys-0.12.0/CTranslate2/third_party/ruy");
    let exe = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ruy_cpu_cache");
    // No -DNDEBUG: the check that aborted is active, as in the Windows build.
    let built = Command::new(std::env::var_os("CXX").unwrap_or_else(|| "c++".into()))
        .args(["-std=c++17", "-DRUY_HAVE_CPUINFO"])
        .arg("-I")
        .arg(&ruy)
        .arg("-I")
        .arg(ruy.join("third_party/cpuinfo/include"))
        .arg(here.join("tests/ruy_cpu_cache/stub.cc"))
        .arg(ruy.join("ruy/cpuinfo.cc"))
        .arg("-o")
        .arg(&exe)
        .status()
        .expect("C++ compiler");
    assert!(built.success(), "stub build failed");

    let avx = u8::from(cfg!(any(target_arch = "x86", target_arch = "x86_64")));
    // (reported L1d, L3) -> (local, last level); detected sizes are kept as is.
    for ((l1d, l3), (local, last)) in [
        ((0, 0), (32 << 10, 512 << 10)),
        ((48 << 10, 8 << 20), (48 << 10, 8 << 20)),
        ((48 << 10, 0), (48 << 10, 48 << 10)),
        ((0, 8 << 20), (8 << 20, 8 << 20)),
    ] {
        let run = Command::new(&exe)
            .args([l1d.to_string(), l3.to_string()])
            .output()
            .expect("run stub");
        assert!(
            run.status.success(),
            "L1d={l1d} L3={l3}: {} {}",
            run.status,
            String::from_utf8_lossy(&run.stderr)
        );
        // SIMD detection must stay on even when the cache sizes are made up.
        assert_eq!(
            String::from_utf8_lossy(&run.stdout).trim(),
            format!("{local} {last} {avx}"),
            "L1d={l1d} L3={l3}"
        );
    }
}
