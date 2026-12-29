//! Desktop release jobs must embed the same build number as the release manifest.
use std::fs;

/// Text of one top-level job in the release workflow (up to the next job).
fn job(workflow: &str, name: &str) -> String {
    let header = format!("  {name}:");
    let mut lines = workflow.lines().skip_while(|l| l.trim_end() != header).peekable();
    assert!(lines.peek().is_some(), "job `{name}` not found in release.yml");
    let mut body = vec![lines.next().unwrap()];
    // A job ends at the next line indented by exactly two spaces.
    body.extend(lines.take_while(|l| !(l.starts_with("  ") && !l.starts_with("   ") && !l.trim().is_empty())));
    body.join("\n")
}

#[test]
fn desktop_release_jobs_set_gnobbi_build() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.github/workflows/release.yml");
    let workflow = fs::read_to_string(path).unwrap();
    for name in ["linux", "windows", "macos"] {
        let text = job(&workflow, name);
        assert!(
            text.lines().any(|l| l.trim_start().starts_with("GNOBBI_BUILD: ${{ needs.version.outputs.build }}")),
            "release.yml job `{name}` has no GNOBBI_BUILD: the build number would not match the manifest"
        );
    }
}

// The AppImage must run on the oldest supported distributions (glibc 2.35): one build per architecture, on 22.04.
#[test]
fn linux_is_built_once_per_architecture_on_the_oldest_supported_ubuntu() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.github/workflows/release.yml");
    let workflow = fs::read_to_string(path).unwrap();
    let linux = job(&workflow, "linux");
    let runners: Vec<_> = linux.lines().filter_map(|l| l.trim().strip_prefix("- runner: ")).collect();
    assert_eq!(runners, ["ubuntu-22.04", "ubuntu-22.04-arm"]);
    assert!(!workflow.contains(concat!("glibc", "235")));
}

// Without the helper pinned in at build time the in-app video player of a Linux package is never available.
#[test]
fn linux_packages_pin_the_video_helper_and_are_checked() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.github/workflows/release.yml");
    let linux = job(&fs::read_to_string(path).unwrap(), "linux");
    let helper = linux.find("-p gnobbi-video-gst").expect("the helper is not built");
    let pin = linux.find("export GNOBBI_VIDEO_HELPER_LEN GNOBBI_VIDEO_HELPER_SHA256").expect("no pin");
    let app = linux.find("-p matrix-desktop").unwrap();
    assert!(helper < pin && pin < app);
    assert!(linux.contains("check-package.sh dist/*.AppImage dist/*.tar.gz"));
}

#[test]
fn msix_is_a_workflow_artifact_but_not_a_release_asset() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.github/workflows/release.yml");
    let workflow = fs::read_to_string(path).unwrap();
    let windows = job(&workflow, "windows");
    let release = job(&workflow, "release");
    let gate = job(&workflow, "gate");
    assert!(windows.contains("out/*.msix"));
    let remove = release.find("rm -f assets/*.wack.txt assets/*.msix").unwrap();
    assert!(remove < release.find("sha256sum ./*").unwrap());
    assert!(remove < release.find("gh release create nightly ./*").unwrap());
    // Every asset must be present exactly once, not just ten names.
    for suffix in ["SHA256SUMS", "latest.json", "-x86_64.AppImage", "-linux-x86_64.tar.gz", "-aarch64.AppImage", "-linux-aarch64.tar.gz", "-windows-x86_64.zip", "-windows-aarch64.zip", "-macos-universal.dmg", "-android-arm64.apk"] {
        assert!(gate.contains(&format!("\"{suffix}\"")), "gate does not require {suffix}");
    }
    assert!(gate.contains("| length) == 1))"));
    assert!(!gate.contains("-windows-x64.msix"));
}


#[test]
fn macos_universal_check_wants_exactly_both_slices_and_arm_package_skips_foreign_runtime() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.github/workflows/release.yml");
    let mac = job(&fs::read_to_string(path).unwrap(), "macos");
    // `lipo -verify_arch` takes a file only after the archs and accepts a superset: not a two-slice check.
    assert!(!mac.contains("-verify_arch"));
    assert!(mac.contains("lipo -archs target/release/gnobbi"));
    assert!(mac.contains("\"x86_64 arm64\" | \"arm64 x86_64\") ;;"));
    let ps = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/windows/make-tester-package.ps1")).unwrap();
    assert!(ps.contains("x64 = 0x8664; aarch64 = 0xAA64") && ps.contains("-ne $machine"));
}
