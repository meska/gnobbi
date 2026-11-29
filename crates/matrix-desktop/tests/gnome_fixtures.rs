//! The Rust gnome must equal, byte for byte, the SVG the Go `gnomeSVG` drew (fixtures in tests/fixtures/gnome).
use matrix_desktop::gnome::{accessories, gnome_svg, has_new_beard, has_new_hair, NEW_HAT_PATHS};
use std::path::Path;

fn first_diff(a: &str, b: &str) -> usize {
    a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()))
}

#[test]
fn gnome_svg_equals_the_go_fixtures_byte_for_byte() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gnome");
    let index = std::fs::read_to_string(dir.join("index.tsv")).unwrap();
    let (mut checked, mut compared) = (0, 0);
    for row in index.lines().skip(1) {
        let cols: Vec<&str> = row.split('\t').collect();
        for (female, file) in [(false, cols[2]), (true, cols[3])] {
            if !female && has_new_beard(cols[0]) { continue; } // Rust-only beards differ from Go on purpose
            if has_new_hair(cols[0], female) { continue; } // Rust-only hairstyles differ from Go on purpose
            let want = std::fs::read_to_string(dir.join(file)).unwrap();
            let got = gnome_svg(cols[0], female);
            checked += 1;
            // a seed that drew a hat or an accessory added after the port legitimately differs from Go
            if NEW_HAT_PATHS.iter().any(|p| got.contains(p)) || accessories(cols[0], female) != 0 { continue; }
            compared += 1;
            assert!(got == want, "seed {} ({}): differs from {file} at byte {} (got {} bytes, want {})", cols[0], if female { "f" } else { "m" }, first_diff(&got, &want), got.len(), want.len());
        }
    }
    assert!(compared >= 10, "only {compared} fixtures equal to Go: parity is no longer tested");
    assert!(checked >= 30, "only {checked} fixtures checked: index.tsv shrank?");
}
