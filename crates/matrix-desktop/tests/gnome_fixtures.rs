//! The Rust gnome must equal, byte for byte, the SVG the Go `gnomeSVG` drew (fixtures in tests/fixtures/gnome).
use matrix_desktop::gnome::{gnome_svg, has_new_beard};
use std::path::Path;

fn first_diff(a: &str, b: &str) -> usize {
    a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()))
}

#[test]
fn gnome_svg_equals_the_go_fixtures_byte_for_byte() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gnome");
    let index = std::fs::read_to_string(dir.join("index.tsv")).unwrap();
    let mut checked = 0;
    for row in index.lines().skip(1) {
        let cols: Vec<&str> = row.split('\t').collect();
        for (female, file) in [(false, cols[2]), (true, cols[3])] {
            if !female && has_new_beard(cols[0]) { continue; } // Rust-only beards differ from Go on purpose
            let want = std::fs::read_to_string(dir.join(file)).unwrap();
            let got = gnome_svg(cols[0], female);
            assert!(got == want, "seed {} ({}): differs from {file} at byte {} (got {} bytes, want {})", cols[0], if female { "f" } else { "m" }, first_diff(&got, &want), got.len(), want.len());
            checked += 1;
        }
    }
    assert!(checked >= 36, "only {checked} fixtures checked: index.tsv shrank?");
}
