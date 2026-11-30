//! Emoji picker data, recents and big emoji, without UI.
use matrix_desktop::emoji_catalog::{self, GROUPS, RECENT_MAX, Recents, search};
use matrix_desktop::{AppDirs, EMOJI_SET, big_emoji};

static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn dirs() -> AppDirs {
    let root = std::env::temp_dir().join(format!("gnobbi-emoji-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
    let d = AppDirs { config: root.join("cfg"), data: root.join("data"), cache: root.join("cache") };
    d.ensure().unwrap();
    d
}

#[test]
fn set_is_large_grouped_in_tab_order_and_without_tone_duplicates() {
    let all: Vec<_> = emoji_catalog::all().collect();
    assert!(all.len() > 1000, "only {}", all.len());
    let rank = |g| GROUPS.iter().position(|x| *x == g).unwrap();
    assert!(all.windows(2).all(|w| rank(w[0].group()) <= rank(w[1].group())), "not sorted by group");
    for g in GROUPS {
        assert!(emoji_catalog::group_emojis(g).count() > 0, "{g:?} empty");
    }
    let mut seen = std::collections::HashSet::new();
    assert!(all.iter().all(|e| seen.insert(e.as_str())), "duplicates");
}

#[test]
fn search_cases() {
    let has = |q: &str, e: &str| search(q).iter().any(|x| x.as_str() == e);
    assert!(has("thumbs", "👍"));
    assert!(has("THUMBS", "👍") && has("Thumbs Up", "👍"));
    assert!(has("thumbsup", "👍") && has(":thumbsup:", "👍")); // shortcode
    assert!(has("  flamingo ", "🦩"));
    assert!(search("").is_empty() && search("   ").is_empty() && search("::").is_empty());
    assert!(search("zzzzqqqq").is_empty());
    assert!(search("ñ§\u{0}🦩x").is_empty()); // hostile input must not panic
    assert!(search(&"a".repeat(10_000)).is_empty());
}

#[test]
fn recents_first_start_is_the_quick_set() {
    let d = dirs();
    let r = Recents::load(&d);
    assert_eq!(r, Recents::default());
    assert_eq!(r.items(), EMOJI_SET.iter().map(|(_, e)| e.to_string()).collect::<Vec<_>>());
}

#[test]
fn recents_persist_most_recent_first_without_duplicates_and_capped() {
    let d = dirs();
    Recents::record(&d, "🦩").unwrap();
    Recents::record(&d, "👍").unwrap();
    let r = Recents::record(&d, "🦩").unwrap();
    assert_eq!(&r.items()[..2], ["🦩", "👍"]);
    assert_eq!(Recents::load(&d), r, "reload differs");
    assert_eq!(r.items().iter().filter(|e| *e == "🦩").count(), 1);
    for e in emoji_catalog::all().take(RECENT_MAX * 2) {
        Recents::record(&d, e.as_str()).unwrap();
    }
    let r = Recents::load(&d);
    assert_eq!(r.items().len(), RECENT_MAX);
    assert_eq!(RECENT_MAX, 24);
    assert_eq!(r.items()[0], emoji_catalog::all().nth(RECENT_MAX * 2 - 1).unwrap().as_str());
}

#[test]
fn recents_ignore_corrupt_settings_entries_and_keep_other_settings() {
    let d = dirs();
    let file = d.config.join("settings.json");
    std::fs::write(&file, r#"{"other":7,"emoji_recent":["👍","👍","ciao",5,"","🦩"]}"#).unwrap();
    assert_eq!(Recents::load(&d).items(), ["👍", "🦩"]);
    Recents::record(&d, "🎉").unwrap();
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["other"], 7);
    assert_eq!(saved["emoji_recent"], serde_json::json!(["🎉", "👍", "🦩"]));
    // Not an array, or not JSON at all: back to the quick set.
    std::fs::write(&file, r#"{"emoji_recent":"x"}"#).unwrap();
    assert_eq!(Recents::load(&d), Recents::default());
    std::fs::write(&file, "{garbage").unwrap();
    assert_eq!(Recents::load(&d), Recents::default());
}

#[test]
fn big_emoji_accepts_any_emoji_not_only_the_quick_set() {
    assert!(!EMOJI_SET.iter().any(|(_, e)| *e == "🦩"));
    assert_eq!(big_emoji::scale("🦩"), Some(3.));
    for e in emoji_catalog::all().take(5000) {
        assert_eq!(big_emoji::scale(e.as_str()), Some(3.), "{}", e.as_str());
    }
    for e in ["🧑‍🚀", "👩🏽‍💻", "🏳️‍🌈", "🇮🇹", "👍🏿", "🫠", "🧑‍🤝‍🧑"] {
        assert_eq!(big_emoji::scale(e), Some(3.), "{e}");
    }
    assert_eq!(big_emoji::scale("🦩 🦩"), Some(2.5));
    assert_eq!(big_emoji::scale("🦩🏳️‍🌈👍🏽"), Some(2.));
}

#[test]
fn big_emoji_rejects_mixed_text_and_fragments() {
    for t in ["🦩 hi", "hi 🦩", "🦩a", "🦩🦩🦩🦩", "🇮", "🏽", "\u{200d}", "👨\u{200d}", "🦩\u{200d}", "1", "🦩.", "🦩\u{0}"] {
        assert_eq!(big_emoji::scale(t), None, "{t:?}");
    }
}
