//! Emoji picker data without UI: groups, search and recents (persisted in `settings.json`).
//! Names are English only (no cheap Italian source). Glyph filter for the UI: `.filter(|e| fonts.has_glyphs(&font, e.as_str()))`
//! (egui `Fonts::has_glyphs`, ignoring U+FE0F, absent from the font); the few codepoints newer than the bundled Noto stay dropped.

use crate::{AppDirs, EMOJI_SET};
use emojis::{Emoji, Group};
use serde_json::{Value, json};

/// Recents cap.
pub const RECENT_MAX: usize = 24;
const KEY: &str = "emoji_recent";

/// Tab order of the picker (the crate's own order puts Travel before Activities).
pub const GROUPS: [Group; 9] = [
    Group::SmileysAndEmotion,
    Group::PeopleAndBody,
    Group::AnimalsAndNature,
    Group::FoodAndDrink,
    Group::Activities,
    Group::TravelAndPlaces,
    Group::Objects,
    Group::Symbols,
    Group::Flags,
];

/// i18n key of the tab, shown through `t`.
pub fn group_label(g: Group) -> &'static str {
    match g {
        Group::SmileysAndEmotion => "Smileys",
        Group::PeopleAndBody => "People",
        Group::AnimalsAndNature => "Animals and nature",
        Group::FoodAndDrink => "Food",
        Group::Activities => "Activities",
        Group::TravelAndPlaces => "Travel",
        Group::Objects => "Objects",
        Group::Symbols => "Symbols",
        Group::Flags => "Flags",
    }
}

/// Emoji of one group in Unicode order (base emoji only: tone variants come from `skin_tones`).
pub fn group_emojis(g: Group) -> impl Iterator<Item = &'static Emoji> {
    g.emojis().filter(|e| e.skin_tone().is_none_or(|t| t == emojis::SkinTone::Default))
}

/// Every emoji, tab order.
pub fn all() -> impl Iterator<Item = &'static Emoji> {
    GROUPS.into_iter().flat_map(group_emojis)
}

/// Emoji shown on the tab of a group.
pub fn group_icon(g: Group) -> &'static Emoji {
    group_emojis(g).next().expect("every group has emoji")
}

/// Case-insensitive substring match on the English name and the shortcodes; empty query → nothing.
pub fn search(query: &str) -> Vec<&'static Emoji> {
    let q = query.trim().trim_matches(':').to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    all().filter(|e| e.name().to_lowercase().contains(&q) || e.shortcodes().any(|s| s.to_lowercase().contains(&q))).collect()
}

/// Skin-tone variants (the base one included), `None` when the emoji has none.
pub fn tones(e: &'static Emoji) -> Option<Vec<&'static Emoji>> {
    e.skin_tones().map(Iterator::collect)
}

/// Most recently used first, no duplicates, at most `RECENT_MAX`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recents(Vec<String>);

impl Default for Recents {
    /// First start: the quick set.
    fn default() -> Self {
        Recents(EMOJI_SET.iter().map(|(_, e)| e.to_string()).collect())
    }
}

impl Recents {
    pub fn items(&self) -> &[String] {
        &self.0
    }

    pub fn push(&mut self, emoji: &str) {
        self.0.retain(|e| e != emoji);
        self.0.insert(0, emoji.to_string());
        self.0.truncate(RECENT_MAX);
    }

    fn from_map(map: &serde_json::Map<String, Value>) -> Recents {
        match map.get(KEY).and_then(Value::as_array) {
            Some(list) => {
                let mut out: Vec<String> = Vec::new();
                for e in list.iter().filter_map(Value::as_str).filter(|e| crate::big_emoji::is_emoji(e)) {
                    if !out.iter().any(|o| o == e) {
                        out.push(e.to_string());
                    }
                }
                out.truncate(RECENT_MAX);
                Recents(out)
            }
            None => Recents::default(),
        }
    }

    pub fn load(dirs: &AppDirs) -> Recents {
        Self::from_map(&crate::preferences::read_settings(dirs))
    }

    /// `record` off the caller's thread (the save syncs to disk), in order with the other queued settings writes.
    pub fn record_later(dirs: &AppDirs, emoji: &str) {
        let (dirs, emoji) = (dirs.clone(), emoji.to_owned());
        crate::preferences::write_later(Box::new(move || if let Err(e) = Self::record(&dirs, &emoji) { matrix_domain::qeprintln!("emoji recents not saved: {:?}", e.kind()) }));
    }

    /// Records a use and saves it; other settings stay as they are.
    pub fn record(dirs: &AppDirs, emoji: &str) -> std::io::Result<Recents> {
        let mut saved = None;
        crate::preferences::update_settings(dirs, |map| {
            let mut r = Self::from_map(map);
            r.push(emoji);
            map.insert(KEY.into(), json!(r.0));
            saved = Some(r);
        })?;
        Ok(saved.expect("transaction closure executed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_search_and_recents() {
        assert_eq!(group_icon(Group::SmileysAndEmotion).as_str(), "😀");
        assert!(search("THUMBS up").iter().any(|e| e.as_str() == "👍"));
        assert!(search(":joy:").iter().any(|e| e.as_str() == "😂"));
        assert!(search(" ").is_empty());
        assert!(tones(emojis::get("👍").unwrap()).is_some());
        let mut r = Recents::default();
        assert_eq!(r.items().len(), 32); // the quick set, trimmed to the cap on first push
        r.push("🦀");
        r.push("👍");
        assert_eq!(&r.items()[..2], ["👍", "🦀"]);
        assert_eq!(r.items().iter().filter(|e| *e == "👍").count(), 1);
        for e in all().take(40) {
            r.push(e.as_str());
        }
        assert_eq!(r.items().len(), RECENT_MAX);
    }
}
