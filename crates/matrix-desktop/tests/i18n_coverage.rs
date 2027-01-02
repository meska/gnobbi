//! Translation coverage: `cargo i18n` lists, per language (empty catalogs only as a count), the strings used in the source
//! (`t("…")`, `t_ctx("ctx", "…")`, `plural(n, "…", "…")`) that the catalog lacks. Never fails the build.
use matrix_desktop::i18n::{LANGUAGES, parse};
use std::collections::BTreeSet;
use std::path::Path;

/// `(context, source)` for every literal call in `text`. Only direct string literals count.
fn used(text: &str) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for (name, args) in [("t", 1), ("t_ctx", 2)] {
        let needle = format!("{name}(");
        for (at, _) in text.match_indices(&needle) {
            // `at` must start the identifier (`.t(`, `format(` and `at(` are other functions).
            if text[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                continue;
            }
            let mut rest = &text[at + needle.len()..];
            let mut lits = Vec::new();
            for i in 0..args {
                if i > 0 {
                    let Some(r) = rest.trim_start().strip_prefix(',') else { break };
                    rest = r;
                }
                let Some((lit, r)) = literal(rest.trim_start()) else { break };
                lits.push(lit);
                rest = r;
            }
            match (name, lits.as_slice()) {
                ("t", [s]) => found.insert((String::new(), s.clone())),
                ("t_ctx", [c, s]) => found.insert((c.clone(), s.clone())),
                _ => false,
            };
        }
    }
    // plural(n, "one", "other"): the key is the `one` form.
    for (at, _) in text.match_indices("plural(") {
        if text[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
            continue;
        }
        let rest = &text[at + 7..];
        if let Some((_, after)) = rest.split_once(',')
            && let Some((one, _)) = literal(after.trim_start())
        {
            found.insert(("@plural".into(), one));
        }
    }
    found
}

/// A Rust string literal at the start of `s`, unescaped, with the rest after it.
fn literal(s: &str) -> Option<(String, &str)> {
    let mut chars = s.strip_prefix('"')?.char_indices();
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 2..])),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

fn sources(dir: &Path, into: &mut BTreeSet<(String, String)>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, into);
        } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("i18n.rs") && !path.to_string_lossy().ends_with("tests.rs") {
            into.extend(used(&std::fs::read_to_string(&path).unwrap_or_default()));
        }
    }
}

fn keys_used() -> BTreeSet<(String, String)> {
    let mut keys = BTreeSet::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut keys);
    keys
}

#[test]
fn finds_literal_calls_only() {
    let code = r#"ui.label(t("Cancel")); x.t("no"); t_ctx("menu", "View"); format("no"); plural(n, "{n} file", "{n} files"); t(var); t("a\"b\n")"#;
    let keys: Vec<_> = used(code).into_iter().collect();
    let want = [("", "Cancel"), ("", "a\"b\n"), ("@plural", "{n} file"), ("menu", "View")].map(|(c, s)| (c.to_string(), s.to_string()));
    assert_eq!(keys, want);
}

#[test]
fn picker_and_shared_tab_labels_exist_in_every_catalog() {
    for l in LANGUAGES.iter().filter(|l| l.code != "en") {
        let (catalog, errors) = parse(l.source, l.plural_forms);
        assert!(errors.is_empty(), "{}: {errors:?}", l.code);
        for key in ["Emoji", "Sticker", "GIF", "Photos", "Videos"] {
            assert!(catalog.get("").is_some_and(|rows| rows.contains_key(key)), "{}: {key}", l.code);
        }
    }
}

/// Every label of the Settings pages exists in every catalog, even when it is the same word as in English.
/// Labels reach `tr` through ternaries and tables too: any literal of those files that is an Italian key counts.
#[test]
fn settings_labels_exist_in_every_catalog() {
    let italian = parse(LANGUAGES.iter().find(|l| l.code == "it").unwrap().source, 2).0;
    let mut labels = BTreeSet::new();
    for file in ["bin/gnobbi/settings.rs", "bin/gnobbi/customize.rs", "preferences.rs"] {
        let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file)).unwrap();
        for mut line in text.lines() {
            while let Some(at) = line.find('"') {
                let Some((lit, rest)) = literal(&line[at..]) else { break };
                if italian[""].contains_key(&lit) {
                    labels.insert(lit);
                }
                line = rest;
            }
        }
    }
    assert!(labels.contains("Chat background") && labels.contains("Gnomes"), "the scan found nothing: {labels:?}");
    let mut missing = Vec::new();
    for l in LANGUAGES.iter().filter(|l| l.code != "en") {
        let (catalog, _) = parse(l.source, l.plural_forms);
        let gaps: Vec<_> = labels.iter().filter(|s| !catalog.get("").is_some_and(|m| m.contains_key(*s))).collect();
        if !gaps.is_empty() {
            missing.push(format!("{}: {} {gaps:?}", l.code, gaps.len()));
        }
    }
    assert!(missing.is_empty(), "missing Settings labels:\n{}", missing.join("\n"));
}

/// German and Russian have every string the Italian catalog has.
#[test]
fn de_ru_match_italian_keys() {
    let load = |code: &str| {
        let l = LANGUAGES.iter().find(|l| l.code == code).unwrap();
        parse(l.source, l.plural_forms).0
    };
    let italian = load("it");
    for code in ["de", "ru"] {
        let catalog = load(code);
        let missing: Vec<_> = italian.iter().flat_map(|(c, rows)| rows.keys().map(move |s| (c, s))).filter(|(c, s)| !catalog.get(*c).is_some_and(|m| m.contains_key(*s))).collect();
        assert!(missing.is_empty(), "{code}: {} missing: {missing:?}", missing.len());
    }
}

/// `tlh`, `vec` and `la` are complete: every used string is translated, and differs from the English and Italian text
/// unless it is a name, unit or file name.
#[test]
fn tlh_vec_la_are_complete() {
    // Names, units, file names and loanwords that are the same word in the language.
    const SAME: &[&str] = &["Emoji", "File", "Media", "Moderator", "Sepia", "Server", "Thread", "Video", "video", "Audio", "error", "example.org", "gnobbi-keys.txt", "gnobbi-recovery-key.txt", "{text} in {path}", "±{n} m", "Zoom", "Matrix ID", "Wi-Fi", "🎥 Video", "🎵 Audio", "📎 File", "Info", "Original", "Menu", "Volume", "Gnomes", "Invite", "local", "No", "Zoom {n}", "{n} m", "{n} km", "GIF", "Recover", "(you)", "Language", "{month} {year}", "September", "October", "November", "December"];
    let keys = keys_used();
    let italian = parse(LANGUAGES.iter().find(|l| l.code == "it").unwrap().source, 2).0;
    let mut bad = Vec::new();
    for l in LANGUAGES.iter().filter(|l| ["tlh", "vec", "la"].contains(&l.code)) {
        let (catalog, _) = parse(l.source, l.plural_forms);
        // The Matrix spec has no emoji names for these three: the English ones show, as in other clients.
        for (c, rows) in italian.iter().filter(|(c, _)| *c != "emoji") {
            for s in rows.keys() {
                if !catalog.get(c).is_some_and(|m| m.contains_key(s)) {
                    bad.push(format!("{}: missing Italian key {c:?} {s:?}", l.code));
                }
            }
        }
        for (c, s) in &keys {
            let Some(t) = catalog.get(c).and_then(|m| m.get(s)) else {
                bad.push(format!("{}: missing {c:?} {s:?}", l.code));
                continue;
            };
            let same_as_italian = italian.get(c).and_then(|m| m.get(s)).is_some_and(|i| i == t);
            if (t == s || same_as_italian && l.code != "vec") && !SAME.contains(&s.as_str()) && t.chars().any(char::is_alphabetic) {
                bad.push(format!("{}: untranslated {c:?} {s:?} = {t:?}", l.code));
            }
        }
    }
    // Veneto shares many words with Italian: only a catalog that is mostly Italian is rejected.
    let (vec, _) = parse(LANGUAGES.iter().find(|l| l.code == "vec").unwrap().source, 2);
    let same = keys.iter().filter(|(c, s)| vec.get(c).and_then(|m| m.get(s)) == italian.get(c).and_then(|m| m.get(s))).count();
    assert!(same * 100 < keys.len() * 15, "vec equals Italian in {same} of {} strings", keys.len());
    assert!(bad.is_empty(), "{} problems:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn transcription_labels_are_translated_in_italian() {
    let italian = LANGUAGES.iter().find(|l| l.code == "it").unwrap();
    let (catalog, errors) = parse(italian.source, italian.plural_forms);
    assert!(errors.is_empty(), "{errors:?}");
    for key in ["Italian", "English", "French", "German", "Spanish", "Transcription", "Language", "Auto", "Download speech model ({n} MB)",
        "Not installed", "Installed · {n} MB", "Download {n} %", "In progress {n} %",
        "In progress", "No speech", "Too long", "CPU not supported (no AVX2)", "Unsupported language", "Network unavailable",
        "Not enough space", "Invalid download", "Transcription failed", "Retry", "Cancel", "Delete",
        "Transcribe", "Hide transcription"] {
        assert!(catalog.get("").is_some_and(|rows| rows.contains_key(key)), "missing Italian transcription key: {key}");
    }
}

/// The device verification compares the names: a catalog that has them has all 64.
#[test]
fn emoji_names_are_complete_where_present() {
    for l in LANGUAGES.iter() {
        let (catalog, _) = parse(l.source, l.plural_forms);
        if let Some(rows) = catalog.get("emoji") {
            assert_eq!(rows.len(), 64, "{}", l.code);
        }
    }
    let italian = parse(LANGUAGES.iter().find(|l| l.code == "it").unwrap().source, 2).0;
    assert_eq!(italian["emoji"]["Dog"], "Cane");
}

/// `cargo i18n`
#[test]
#[ignore = "report; run with `cargo i18n`"]
fn translation_gaps() {
    let keys = keys_used();
    println!("{} strings used in the source", keys.len());
    for l in LANGUAGES.iter().filter(|l| l.code != "en") {
        let (catalog, errors) = parse(l.source, l.plural_forms);
        let missing: Vec<_> = keys.iter().filter(|(c, s)| !catalog.get(c).is_some_and(|m| m.contains_key(s))).collect();
        println!("\n[{}] {} missing, {} malformed rows", l.code, missing.len(), errors.len());
        for e in errors {
            println!("  row error: {e}");
        }
        if catalog.is_empty() {
            println!("  (no translations yet: not listed)");
            continue;
        }
        for (c, s) in missing {
            println!("  {}\t{}", c, s.replace('\t', "\\t").replace('\n', "\\n"));
        }
    }
}
