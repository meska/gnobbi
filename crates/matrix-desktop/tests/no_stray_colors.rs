//! Colours live in the theme model (`lib.rs`): UI files must not hardcode them.
use std::fs;

#[test]
fn ui_sources_hold_no_literal_colours() {
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    let mut found = Vec::new();
    for entry in fs::read_dir(src).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // lib.rs is the theme module; *_test(s).rs are test-only code.
        if path.extension().is_none_or(|e| e != "rs") || name == "lib.rs" || name.contains("_test") {
            continue;
        }
        for (n, line) in fs::read_to_string(&path).unwrap().lines().enumerate() {
            if line.contains("rgb(0x") || line.contains("rgba(0x") || line.contains("hsla(") || line.contains("hsl(") || line.contains("color: 0x") {
                found.push(format!("{name}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    assert!(found.is_empty(), "literal colours outside lib.rs:\n{}", found.join("\n"));
}

/// The background files live under `src/bin/gnobbi`, which the scan above does not reach: their colours come from the tokens only.
#[test]
fn wallpaper_sources_hold_no_literal_colours() {
    for name in ["wallpaper.rs", "customize.rs"] {
        let path = format!("{}/src/bin/gnobbi/{name}", env!("CARGO_MANIFEST_DIR"));
        let code = fs::read_to_string(&path).unwrap();
        let code = code.split("#[cfg(test)]").next().unwrap();
        let hex = code.lines().filter(|l| !l.trim_start().starts_with("//")).any(|l| l.contains("0x") && l.chars().filter(char::is_ascii_hexdigit).count() >= 6 && (l.contains("rgb") || l.contains("Color32")));
        assert!(!hex && !code.contains("Color32::from_rgb(0") && !code.contains("Color32::from_rgb(1") && !code.contains("Color32::from_rgb(2"), "{name}: literal colour");
    }
}
