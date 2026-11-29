//! Telegram-style big emoji: a message made only of 1-3 emoji is drawn larger than the body text.

use unicode_segmentation::UnicodeSegmentation;

/// Text-size multiplier for a message of `n` emoji: 1 → 3×, 2 → 2.5×, 3 → 2×, more → none.
pub fn scale_for(n: usize) -> Option<f32> {
    match n {
        1 => Some(3.),
        2 => Some(2.5),
        3 => Some(2.),
        _ => None,
    }
}

/// Multiplier for the whole message body, or `None` when it is not emoji-only (after trimming) or has more than 3 emoji.
pub fn scale(text: &str) -> Option<f32> {
    let mut n = 0;
    for g in text.trim().graphemes(true) {
        if g.chars().all(char::is_whitespace) {
            continue; // spaces between emoji are allowed
        }
        if !is_emoji(g) {
            return None;
        }
        n += 1;
        if n > 3 {
            return None;
        }
    }
    scale_for(n)
}

/// One grapheme cluster that is a single emoji (any fully-qualified emoji of the Unicode set, incl. tones, ZWJ, flags, keycaps).
pub fn is_emoji(g: &str) -> bool {
    // `get` also accepts the unqualified form (bare © ❤), which stays text.
    emojis::get(g).is_some_and(|e| e.as_str() == g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_and_factors() {
        assert_eq!(scale("😀"), Some(3.));
        assert_eq!(scale("😀😀"), Some(2.5));
        assert_eq!(scale("😀 😀 😀"), Some(2.));
        assert_eq!(scale("😀😀😀😀"), None);
        assert_eq!(scale_for(0), None);
        assert_eq!(scale_for(4), None);
    }

    #[test]
    fn trims_and_allows_spaces() {
        assert_eq!(scale("  \n😀\n "), Some(3.));
        assert_eq!(scale("😀 \u{a0} 😀"), Some(2.5));
    }

    #[test]
    fn sequences_are_one_emoji() {
        assert_eq!(scale("👨‍👩‍👧"), Some(3.)); // ZWJ family
        assert_eq!(scale("👍🏽"), Some(3.)); // skin tone
        assert_eq!(scale("🇮🇹"), Some(3.)); // flag
        assert_eq!(scale("🇮🇹🇩🇪"), Some(2.5));
        assert_eq!(scale("1️⃣"), Some(3.)); // keycap
        assert_eq!(scale("❤️"), Some(3.)); // FE0F
        assert_eq!(scale("🏴\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}"), Some(3.)); // tag sequence (England)
        assert_eq!(scale("👨‍👩‍👧👍🏽🇮🇹"), Some(2.));
    }

    #[test]
    fn rejects_everything_else() {
        assert_eq!(scale(""), None);
        assert_eq!(scale("   \n"), None);
        assert_eq!(scale("1"), None);
        assert_eq!(scale("#"), None);
        assert_eq!(scale("*"), None);
        assert_eq!(scale("12"), None);
        assert_eq!(scale("©"), None);
        assert_eq!(scale("®"), None);
        assert_eq!(scale("™"), None);
        assert_eq!(scale("❤"), None); // text default without FE0F
        assert_eq!(scale("ciao"), None);
        assert_eq!(scale("😀 ciao"), None);
        assert_eq!(scale("😀 https://a.it"), None);
        assert_eq!(scale("🇮"), None); // lone regional indicator
        assert_eq!(scale("\u{200D}😀"), None);
        // Other scripts next to emoji never count as emoji-only.
        assert_eq!(scale("مرحبا 😀"), None);
        assert_eq!(scale("שלום"), None);
        assert_eq!(scale("😀שלום"), None);
        assert_eq!(scale("你好"), None);
        assert_eq!(scale("😀 こんにちは"), None);
    }

    #[test]
    fn symbols_with_selector_count() {
        assert_eq!(scale("©️"), Some(3.));
        assert_eq!(scale("✅"), Some(3.));
    }
}
