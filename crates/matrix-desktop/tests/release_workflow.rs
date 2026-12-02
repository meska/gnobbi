//! Desktop jobs that update themselves must build with `GNOBBI_BUILD`: without it build.rs leaves the updater off, silently.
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
fn self_updating_desktop_jobs_set_gnobbi_build() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.github/workflows/release.yml");
    let workflow = fs::read_to_string(path).unwrap();
    for name in ["linux", "windows"] {
        let text = job(&workflow, name);
        assert!(
            text.lines().any(|l| l.trim_start().starts_with("GNOBBI_BUILD:")),
            "release.yml job `{name}` has no GNOBBI_BUILD: the build would ship with the updater off"
        );
    }
}
