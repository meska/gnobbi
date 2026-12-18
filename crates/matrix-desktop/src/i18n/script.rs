//! Scripts, fonts and text direction per language. egui 0.37 (eframe `system_fonts`) already loads a system
//! font on demand for any glyph the bundled ones lack, so nothing is bundled: a language whose script has no
//! system font is not usable and `apply` falls back to English (no tofu).
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Script {
    Latin,
    Han,
    Kana,
    Hangul,
    Arabic,
    Hebrew,
    Georgian,
    Devanagari,
    Thai,
}

/// Script of a language code (primary subtag). Unknown codes count as Latin.
pub fn script_of(code: &str) -> Script {
    match code.split(['-', '_']).next().unwrap_or("") {
        "zh" => Script::Han,
        "ja" => Script::Kana,
        "ko" => Script::Hangul,
        "ar" | "fa" | "ur" => Script::Arabic,
        "he" | "iw" | "yi" => Script::Hebrew,
        "ka" => Script::Georgian,
        "hi" | "mr" | "ne" => Script::Devanagari,
        "th" => Script::Thai,
        _ => Script::Latin,
    }
}

pub fn is_rtl(code: &str) -> bool {
    matches!(script_of(code), Script::Arabic | Script::Hebrew)
}

fn sample(script: Script) -> &'static str {
    match script {
        Script::Latin => "a",
        Script::Han => "中",
        Script::Kana => "あ",
        Script::Hangul => "한",
        Script::Arabic => "ع",
        Script::Hebrew => "א",
        Script::Georgian => "ა",
        Script::Devanagari => "अ",
        Script::Thai => "ก",
    }
}

/// Does the system have a font with a glyph for the script? Asked once per script (the lookup enumerates the fonts).
fn system_has_font(script: Script) -> bool {
    static CACHE: Mutex<Option<HashMap<Script, bool>>> = Mutex::new(None);
    if script == Script::Latin {
        return true;
    }
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    *cache.get_or_insert_default().entry(script).or_insert_with(|| {
        use eframe::egui::{FallbackRequest, FontFamily, FontProvider};
        egui_system_font_provider::SystemFontProvider::new()
            .font_for(&FallbackRequest { cluster: sample(script), family: &FontFamily::Proportional })
            .is_some()
    })
}

/// Picks system fallback fonts by the app language, not the system locale: otherwise Han characters missing from the
/// system-locale font (e.g. 复 in a Japanese font, 戻 in a Chinese one) come from a second font of another weight.
pub fn use_locale_fonts(ctx: &eframe::egui::Context, code: &str) {
    let provider = egui_system_font_provider::SystemFontProvider::new().with_locale(Some(code));
    ctx.set_font_providers(vec![std::sync::Arc::new(provider)]);
}

/// `code` when its script can be drawn, else `en`.
pub fn usable(code: &'static str) -> &'static str {
    usable_with(code, system_has_font)
}

fn usable_with(code: &'static str, has_font: impl Fn(Script) -> bool) -> &'static str {
    if has_font(script_of(code)) { code } else { "en" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_per_language() {
        for c in ["ar", "ar-EG", "he", "fa", "ur"] {
            assert!(is_rtl(c), "{c}");
        }
        for c in ["en", "it", "ja", "zh-Hans", "ka", "hi", "th", ""] {
            assert!(!is_rtl(c), "{c}");
        }
    }

    #[test]
    fn language_without_font_falls_back_to_english() {
        assert_eq!(usable_with("ar", |_| false), "en");
        assert_eq!(usable_with("ar", |s| s == Script::Arabic), "ar");
        assert_eq!(usable_with("it", |s| s == Script::Latin), "it");
        assert_eq!(usable_with("ja", |s| s == Script::Kana), "ja");
    }

    #[test]
    fn latin_never_needs_a_probe() {
        assert!(system_has_font(Script::Latin));
        assert_eq!(usable("it"), "it");
    }

    /// Symbols without a script (Dingbats) must find a system font: on iOS fontique's generic families lack one.
    #[test]
    fn dingbats_have_a_system_font() {
        use eframe::egui::{FallbackRequest, FontFamily, FontProvider};
        let provider = egui_system_font_provider::SystemFontProvider::new();
        for c in ["\u{273C}", "\u{2713}", "\u{2714}", "\u{2726}", "\u{2764}"] {
            let request = FallbackRequest { cluster: c, family: &FontFamily::Proportional };
            assert!(provider.font_for(&request).is_some(), "no system font for {c:?}");
        }
    }
}
