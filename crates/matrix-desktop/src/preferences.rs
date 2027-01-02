//! User preferences in `settings.json` inside the config dir. Never holds secrets.
use crate::{Accent, AppDirs, DARK, DAY, DesignTokens, LIGHT, NIGHT};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::Write;
use std::sync::atomic::{AtomicU8, Ordering};

/// The four themes; each maps to one semantic palette in `DesignTokens`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Classic,
    Day,
    Dark,
    Night,
}

impl Theme {
    pub const ALL: [Theme; 4] = [Theme::Classic, Theme::Day, Theme::Dark, Theme::Night];

    /// Saved value; `light`/`dark` are the names written before the four themes existed.
    fn name(self) -> &'static str {
        match self {
            Theme::Classic => "light",
            Theme::Day => "day",
            Theme::Dark => "dark",
            Theme::Night => "night",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Theme::Classic => crate::i18n::t("Classic"),
            Theme::Day => crate::i18n::t("Day"),
            Theme::Dark => crate::i18n::t("Dark"),
            Theme::Night => crate::i18n::t("Night"),
        }
    }
    /// The palette with the accent chosen in Settings.
    pub fn tokens(self) -> DesignTokens {
        self.tokens_with(crate::current_accent())
    }
    pub(crate) fn base_tokens(self) -> DesignTokens {
        match self {
            Theme::Classic => LIGHT,
            Theme::Day => DAY,
            Theme::Dark => DARK,
            Theme::Night => NIGHT,
        }
    }
    pub fn is_dark(self) -> bool {
        matches!(self, Theme::Dark | Theme::Night)
    }
    fn parse(s: &str) -> Option<Theme> {
        Self::ALL.into_iter().find(|t| t.name() == s)
    }
}

impl Preferences {
    /// iOS and Android (an `std::env::consts::OS` value): no tray and no window or Dock.
    pub fn phone_os(os: &str) -> bool {
        matches!(os, "ios" | "android")
    }

    /// «Close to tray» as `os` applies it: a saved «on» does nothing on a phone.
    pub fn closes_to_tray(&self, os: &str) -> bool {
        self.close_to_tray && !Self::phone_os(os)
    }

    /// The «Icon» choice as `os` applies it: Android has none and keeps the default one.
    pub fn icon_on(&self, os: &str) -> IconChoice {
        if os == "android" { IconChoice::default() } else { self.icon }
    }

    /// The accent to paint with: the chosen one, or the OS accent (blue if unreadable).
    pub fn effective_accent(&self) -> Accent {
        self.accent.unwrap_or_else(|| crate::system_accent().unwrap_or(Accent::Blue))
    }
}

/// «Notte automatica»: when it applies, the Night theme replaces the chosen one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutoNight {
    #[default]
    Off,
    /// Local time between 20:00 and 07:00.
    Schedule,
    /// The OS appearance is dark.
    System,
}

impl AutoNight {
    pub const ALL: [AutoNight; 3] = [AutoNight::Off, AutoNight::Schedule, AutoNight::System];
    fn name(self) -> &'static str {
        match self {
            AutoNight::Off => "off",
            AutoNight::Schedule => "schedule",
            AutoNight::System => "system",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            AutoNight::Off => crate::i18n::t("No"),
            AutoNight::Schedule => crate::i18n::t("Schedule"),
            AutoNight::System => crate::i18n::t("System"),
        }
    }
    fn parse(s: &str) -> Option<AutoNight> {
        Self::ALL.into_iter().find(|a| a.name() == s)
    }
}

/// «Sfondo chat»: the pattern under the bubbles (the gradient follows the theme); `None` keeps the plain fill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wallpaper {
    #[default]
    Gnomes,
    Woods,
    Waves,
    None,
}

impl Wallpaper {
    pub const ALL: [Wallpaper; 4] = [Wallpaper::Gnomes, Wallpaper::Woods, Wallpaper::Waves, Wallpaper::None];
    fn name(self) -> &'static str {
        match self {
            Wallpaper::Gnomes => "gnomes",
            Wallpaper::Woods => "woods",
            Wallpaper::Waves => "waves",
            Wallpaper::None => "none",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Wallpaper::Gnomes => crate::i18n::t("Gnomes"),
            Wallpaper::Woods => crate::i18n::t("Woods"),
            Wallpaper::Waves => crate::i18n::t("Waves"),
            Wallpaper::None => crate::i18n::t("None"),
        }
    }
    fn parse(s: &str) -> Option<Wallpaper> {
        Self::ALL.into_iter().find(|w| w.name() == s)
    }
}

/// «Dimensione testo»: scales the whole interface (egui zoom factor on top of the display's own scale), so text, icons, buttons,
/// spacing and rail grow together and never truncate. `System` follows the OS text-size setting; the others are fixed overrides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextSize {
    #[default]
    System,
    Small,
    Normal,
    Large,
}

/// The interface scale stays in this range whatever the system or the choice says.
pub const SCALE_RANGE: (f32, f32) = (0.8, 3.2); // up to iOS accessibility XXXL (3.12)

/// Narrowest layout (UI points) the phone screens keep usable (composer, headers, rail); a bigger zoom would push buttons off screen.
const MIN_UI_WIDTH: f32 = 300.; // measured on a 402 pt iPhone: 250 pushes the composer microphone off screen, 290 clips it, 298 (xxxL) fits

/// `zoom` limited so a screen `screen_width` points wide (unzoomed, 0 = unknown) still lays out in `MIN_UI_WIDTH`. Touch screens only.
pub fn fit_zoom(zoom: f32, screen_width: f32) -> f32 {
    if screen_width > 0. { zoom.min((screen_width / MIN_UI_WIDTH).max(1.)) } else { zoom }
}

/// Apple's Dynamic Type curve for body text (17 pt = 1.0, `UIFontMetrics`), from a `UIContentSizeCategory` name.
/// Unknown or unreadable = 1.0.
pub fn dynamic_type_scale(category: &str) -> f32 {
    match category.trim_start_matches("UICTContentSizeCategory") {
        "XS" => 0.82,
        "S" => 0.88,
        "M" => 0.94,
        "XL" => 1.12,
        "XXL" => 1.24,
        "XXXL" => 1.35,
        "AccessibilityM" => 1.6,
        "AccessibilityL" => 1.9,
        "AccessibilityXL" => 2.35,
        "AccessibilityXXL" => 2.76,
        "AccessibilityXXXL" => 3.12,
        _ => 1.,
    }
}

impl TextSize {
    pub const ALL: [TextSize; 4] = [TextSize::System, TextSize::Small, TextSize::Normal, TextSize::Large];
    fn name(self) -> &'static str {
        match self {
            TextSize::System => "system",
            TextSize::Small => "small",
            TextSize::Normal => "normal",
            TextSize::Large => "large",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            TextSize::System => crate::i18n::t("Follow the system"),
            TextSize::Small => crate::i18n::t("Small"),
            TextSize::Normal => crate::i18n::t("Normal"),
            TextSize::Large => crate::i18n::t("Large"),
        }
    }
    /// Final egui zoom factor; `system` is the OS text scale (1.0 when unknown or unreadable).
    pub fn zoom(self, system: f32) -> f32 {
        let system = if system.is_finite() && system > 0. { system } else { 1. };
        match self {
            TextSize::System => system.clamp(SCALE_RANGE.0, SCALE_RANGE.1),
            TextSize::Small => 0.9,
            TextSize::Normal => 1.,
            TextSize::Large => 1.15,
        }
    }
    fn parse(s: &str) -> Option<TextSize> {
        Self::ALL.into_iter().find(|a| a.name() == s)
    }
}

/// `gsettings get org.gnome.desktop.interface text-scaling-factor` output («1.25»).
pub fn parse_gsettings_scale(out: &str) -> Option<f32> {
    out.trim().parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.)
}

/// `reg query HKCU\SOFTWARE\Microsoft\Accessibility /v TextScaleFactor` output (percent as REG_DWORD, 100..225).
pub fn parse_windows_text_scale(out: &str) -> Option<f32> {
    let hex = out.split_whitespace().skip_while(|w| *w != "REG_DWORD").nth(1)?.strip_prefix("0x")?;
    u32::from_str_radix(hex, 16).ok().filter(|p| *p > 0).map(|p| p as f32 / 100.)
}

/// «Dimensione pulsanti e icone».
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Density {
    /// Follows the text: the standard measures, which the interface zoom already scales.
    #[default]
    System,
    Compact,
    Normal,
    Comfortable,
}

/// The one scale of buttons, icons, spacing and fonts (points); every control reads it through `Density::metrics`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// Height of a standard button; an icon-only button is a square of this side (44 on touch, applied by the caller).
    pub button: f32,
    pub pad_x: f32,
    pub radius: f32,
    /// Standard icon size inside a button.
    pub icon: f32,
    /// Space between neighbouring elements.
    pub gap: f32,
    pub body: f32,
    pub secondary: f32,
    pub title: f32,
}

impl Density {
    pub const ALL: [Density; 4] = [Density::System, Density::Compact, Density::Normal, Density::Comfortable];
    fn name(self) -> &'static str {
        match self {
            Density::System => "system",
            Density::Compact => "compact",
            Density::Normal => "normal",
            Density::Comfortable => "comfortable",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Density::System => crate::i18n::t("Follow the text"),
            Density::Compact => crate::i18n::t("Compact"),
            Density::Normal => crate::i18n::t("Normal"),
            Density::Comfortable => crate::i18n::t("Comfortable"),
        }
    }
    pub fn metrics(self) -> Metrics {
        let (button, pad_x, icon, gap) = match self {
            Density::Compact => (28., 10., 16., 6.),
            Density::System | Density::Normal => (32., 12., 18., 8.),
            Density::Comfortable => (36., 14., 20., 10.),
        };
        Metrics { button, pad_x, radius: 6., icon, gap, body: 14., secondary: 12., title: 18. }
    }
    fn parse(s: &str) -> Option<Density> {
        Self::ALL.into_iter().find(|a| a.name() == s)
    }
}

/// Size of the photo, video, GIF and album previews in the chat; `Normal` is the look there always was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewSize {
    Small,
    #[default]
    Normal,
    Large,
    ExtraLarge,
}

impl PreviewSize {
    pub const ALL: [PreviewSize; 4] = [PreviewSize::Small, PreviewSize::Normal, PreviewSize::Large, PreviewSize::ExtraLarge];
    fn name(self) -> &'static str {
        match self {
            PreviewSize::Small => "small",
            PreviewSize::Normal => "normal",
            PreviewSize::Large => "large",
            PreviewSize::ExtraLarge => "extra_large",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            PreviewSize::Small => crate::i18n::t("Small"),
            PreviewSize::Normal => crate::i18n::t("Normal"),
            PreviewSize::Large => crate::i18n::t("Large"),
            PreviewSize::ExtraLarge => crate::i18n::t("Extra large"),
        }
    }
    /// Percent of the default preview box.
    pub fn percent(self) -> u32 {
        match self {
            PreviewSize::Small => 75,
            PreviewSize::Normal => 100,
            PreviewSize::Large => 130,
            PreviewSize::ExtraLarge => 160,
        }
    }
    fn parse(s: &str) -> Option<PreviewSize> {
        Self::ALL.into_iter().find(|a| a.name() == s)
    }
}

/// Font family of the interface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FontChoice {
    #[default]
    Sans,
    Serif,
    Mono,
}

impl FontChoice {
    pub const ALL: [FontChoice; 3] = [FontChoice::Sans, FontChoice::Serif, FontChoice::Mono];
    fn name(self) -> &'static str {
        match self {
            FontChoice::Sans => "sans",
            FontChoice::Serif => "serif",
            FontChoice::Mono => "mono",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            FontChoice::Sans => "Sans",
            FontChoice::Serif => "Serif",
            FontChoice::Mono => "Mono",
        }
    }
    pub fn family(self) -> &'static str {
        match self {
            FontChoice::Sans => crate::UI_FONT,
            FontChoice::Serif => crate::SERIF_FONT,
            FontChoice::Mono => crate::MONO_FONT,
        }
    }
    fn parse(s: &str) -> Option<FontChoice> {
        Self::ALL.into_iter().find(|f| f.name() == s)
    }
}

/// App icon variants (assets from the icon set); the minimal mark is the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconChoice {
    #[default]
    MinimalMark,
    Gnome,
    Monster,
}

impl IconChoice {
    pub const ALL: [IconChoice; 3] = [IconChoice::MinimalMark, IconChoice::Gnome, IconChoice::Monster];
    fn name(self) -> &'static str {
        match self {
            IconChoice::MinimalMark => "segno-minimo",
            IconChoice::Gnome => "gnomo",
            IconChoice::Monster => "mostriciattolo",
        }
    }
    /// Accessible name; the interface shows only the thumbnail.
    pub fn label(self) -> &'static str {
        match self {
            IconChoice::MinimalMark => crate::i18n::t("Minimal mark"),
            IconChoice::Gnome => crate::i18n::t("Gnome"),
            IconChoice::Monster => crate::i18n::t("Little monster"),
        }
    }
    /// The iOS alternate icon set (packaging/ios/app-icons.sh); `None` is the primary icon.
    pub fn ios_alternate(self) -> Option<&'static str> {
        (self != Self::default()).then(|| self.name())
    }
    /// 64 px PNG thumbnail.
    pub fn thumbnail(self) -> &'static [u8] {
        match self {
            IconChoice::MinimalMark => include_bytes!("../assets/icon-segno-minimo-64.png"),
            IconChoice::Gnome => include_bytes!("../assets/icon-gnomo-64.png"),
            IconChoice::Monster => include_bytes!("../assets/icon-mostriciattolo-64.png"),
        }
    }
    fn parse(s: &str) -> Option<IconChoice> {
        Self::ALL.into_iter().find(|i| i.name() == s)
    }
}

static FONT: AtomicU8 = AtomicU8::new(0);

/// The font is process-wide, like the accent, so every view reads it while rendering.
pub fn set_font(f: FontChoice) {
    FONT.store(f as u8, Ordering::Relaxed);
}

pub fn ui_font() -> &'static str {
    FontChoice::ALL[usize::from(FONT.load(Ordering::Relaxed)).min(2)].family()
}

/// Hours 20..24 and 0..7 are night.
pub fn is_night_hour(hour: u32) -> bool {
    !(7..20).contains(&hour)
}

pub fn local_hour() -> u32 {
    chrono::Timelike::hour(&chrono::Local::now())
}

#[cfg(test)]
#[test]
fn keyboard_appearance_follows_theme_and_automatic_night() {
    let mut p = Preferences::default();
    p.auto_night = AutoNight::Off;
    p.theme = None;
    assert_eq!(p.keyboard_appearance(false, 12), None);
    assert_eq!(p.keyboard_appearance(true, 12), None);
    for t in [Theme::Classic, Theme::Day] {
        p.theme = Some(t);
        assert_eq!(p.keyboard_appearance(true, 12), Some(false));
    }
    for t in [Theme::Dark, Theme::Night] {
        p.theme = Some(t);
        assert_eq!(p.keyboard_appearance(false, 12), Some(true));
    }
    p.theme = None;
    p.auto_night = AutoNight::Schedule;
    assert_eq!(p.keyboard_appearance(false, 23), Some(true));
    assert_eq!(p.keyboard_appearance(false, 12), None);
    p.theme = Some(Theme::Day);
    p.auto_night = AutoNight::System;
    assert_eq!(p.keyboard_appearance(true, 12), Some(true));
    assert_eq!(p.keyboard_appearance(false, 12), Some(false));
}

impl Preferences {
    /// The origin labels of the timeline: debug mode on and their own switch on.
    pub fn shows_origin_labels(&self) -> bool { self.debug && self.origin_labels }

    /// None leaves UIKit following the system unless automatic night is active.
    pub fn keyboard_appearance(&self, system_dark: bool, hour: u32) -> Option<bool> {
        let effective = self.effective_theme(system_dark, hour);
        if self.theme.is_none() && !(effective.is_dark() && !system_dark) {
            None
        } else {
            Some(effective.is_dark())
        }
    }

    pub fn call_filter(&self) -> matrix_engine::push::CallFilter {
        matrix_engine::push::CallFilter { receive: self.receive_calls }
    }

    /// The theme to paint now: the saved one (or the OS appearance), Night when «notte automatica» applies.
    pub fn effective_theme(&self, system_dark: bool, hour: u32) -> Theme {
        let night = match self.auto_night {
            AutoNight::Off => false,
            AutoNight::Schedule => is_night_hour(hour),
            AutoNight::System => system_dark,
        };
        match (night, self.theme) {
            (true, _) => Theme::Night,
            (_, Some(t)) => t,
            (_, None) if system_dark => Theme::Dark,
            _ => Theme::Classic,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preferences {
    /// `None` follows the OS appearance (first start, or a missing/unknown saved value).
    pub theme: Option<Theme>,
    /// `None` follows the OS accent (falling back to blue).
    pub accent: Option<Accent>,
    pub debug: bool,
    /// «Frame times» overlay; only has an effect while `debug` is on.
    pub frame_times: bool,
    /// «Layout boxes» overlay; only has an effect while `debug` is on.
    pub layout_boxes: bool,
    /// «Etichette di origine» on messages; only has an effect while `debug` is on.
    pub origin_labels: bool,
    /// «Conferme di lettura»: on by default, also when the saved value is missing or not a boolean.
    pub read_receipts: bool,
    /// «Receive calls»: on by default. Off: nothing rings and no call notification.
    pub receive_calls: bool,
    /// Devices, processing and bitrate of the calls.
    pub call_audio: matrix_domain::call::AudioSettings,
    pub auto_night: AutoNight,
    pub wallpaper: Wallpaper,
    pub font: FontChoice,
    pub icon: IconChoice,
    /// «Nascondi messaggi eliminati»: on by default, also when the saved value is missing or not a boolean.
    pub hide_redacted: bool,
    /// «Mostra messaggi di stato»: on by default (the old behaviour), also when the saved value is missing or not a boolean.
    pub show_status: bool,
    /// «Riduci nel tray alla chiusura»: off by default, so closing the window keeps quitting.
    pub close_to_tray: bool,
    /// «Notifiche» (tray and panel): one choice for all accounts; mobile enables it on permission if unset.
    pub notifications: bool,
    /// «Non chiedere più» on the launcher-entry proposal (Linux); «Aggiungi al menu» clears it.
    pub desktop_entry_dont_ask: bool,
    /// «Cerca aggiornamenti»: on by default, also when the saved value is missing or not a boolean.
    pub update_check_enabled: bool,
    /// Unix seconds of the last update check; `None` = never.
    pub last_check: Option<u64>,
    /// Highest manifest `build` seen (anti-rollback); 0 = none yet.
    pub max_build_seen: u64,
    /// Builds that failed the self-test or the restore; never offered again.
    pub bad_builds: BTreeSet<u64>,
    /// Download base override (LAN), hand-edited in settings.json; no UI.
    pub update_base: Option<String>,
    /// Width of the room list as dragged by the user; `None` = the design default. Per installation.
    pub list_width: Option<u32>,
    /// «Anteprima messaggi»: on by default, also when the saved value is missing or not a boolean.
    pub message_preview: bool,
    /// «Anteprime dei link»: on by default, also when the saved value is missing or not a boolean. Encrypted rooms stay off (engine rule).
    pub link_previews: bool,
    /// The sound chosen in the video viewer (`true` = muted); `None` until the user picks one.
    pub video_viewer_muted: Option<bool>,
    /// The volume chosen in the video viewer, percent (1..=100).
    pub video_viewer_volume: u8,
    /// The viewer's videos cover the screen (cropped) instead of fitting inside it.
    pub video_viewer_fill: bool,
    /// Every map bubble loads its tiles by itself (off: after a tap).
    pub auto_maps: bool,
    /// Linux: videos open in the system's player on Play instead of the in-app one.
    pub system_video: bool,
    /// The Autoplay switch of the video viewer: at the end of a video the next one starts. Off by default.
    pub video_autoplay: bool,
    /// «Lista unica per tutti gli account»: on by default, also when the saved value is missing or not a boolean.
    pub unified_list: bool,
    /// «Mostra le stanze di tutti gli account»: the list stays the merged one when another account is picked. Off by default (also when missing or not a boolean); only matters while `unified_list` is on.
    pub unified_all: bool,
    /// Width of the thread drawer as dragged by the user; `None` = the default. Per installation.
    pub thread_width: Option<u32>,
    /// The Emoji | Sticker drawer above the composer on wide desktop: open or closed, remembered.
    pub emoji_dock: bool,
    /// The tab the drawer opens on: Sticker (true) or Emoji (false, also when the saved value is missing).
    pub emoji_sticker_tab: bool,
    /// «Conteggio» per account: catalog IDs with it on. Stored as `notification_accounts`, which
    /// `encode` never writes, so only `set_count_preview` touches it.
    pub count_preview_accounts: BTreeSet<u64>,
    /// Accounts for which «Non chiedere più» was chosen on the recovery-key offer; written only by
    /// `suppress_recovery_offer` (`encode` leaves the key alone).
    pub no_recovery_offer_accounts: BTreeSet<u64>,
    /// Interface language; `Auto` follows the system.
    pub language: crate::i18n::Preference,
    /// «Dimensione testo» and «Dimensione pulsanti e icone»: absent from older files, then the default.
    pub text_size: TextSize,
    pub density: Density,
    pub media_preview: PreviewSize,
    /// «Download automatico»: limits by kind and network.
    pub auto_download: crate::auto_download::AutoDownload,
    /// «Cache dei media»: its largest size on this device, one of `MEDIA_CACHE_MB` (in MiB).
    pub media_cache_mb: u32,
    /// Rooms with «Translate automatically» on (ids only, never text).
    pub translate_rooms: BTreeSet<String>,
    /// The language messages are translated into; `None` = the app language.
    pub translate_to: Option<String>,
    /// The language last chosen to translate what is written, by room.
    pub translate_out: std::collections::BTreeMap<String, String>,
    /// «Translate into» picked on the translation bar, by room; else `translate_to`.
    pub translate_into: std::collections::BTreeMap<String, String>,
    /// Languages never translated by themselves, in any room.
    pub translate_skip: BTreeSet<String>,
    /// Rooms where the translation bar was hidden.
    pub translate_hidden: BTreeSet<String>,
}

/// The sizes «Cache dei media» offers, in MiB: 500 MB, 1, 2, 5, 10 GB.
pub const MEDIA_CACHE_MB: [u32; 5] = [500, 1024, 2048, 5120, 10240];
const MEDIA_CACHE_DEFAULT_MB: u32 = 2048;

impl Default for Preferences {
    fn default() -> Self {
        Preferences {
            theme: None,
            accent: Some(Accent::Blue),
            debug: false,
            frame_times: false,
            layout_boxes: false,
            origin_labels: false,
            read_receipts: true,
            receive_calls: true,
            call_audio: Default::default(),
            auto_night: AutoNight::Off,
            wallpaper: Wallpaper::default(),
            font: FontChoice::Sans,
            icon: IconChoice::MinimalMark,
            hide_redacted: true,
            show_status: true,
            close_to_tray: false,
            notifications: false,
            desktop_entry_dont_ask: false,
            update_check_enabled: true,
            last_check: None,
            max_build_seen: 0,
            bad_builds: BTreeSet::new(),
            update_base: None,
            list_width: None,
            message_preview: true,
            link_previews: true,
            video_viewer_muted: None,
            video_viewer_volume: 100,
            video_viewer_fill: false,
            auto_maps: false,
            system_video: false,
            video_autoplay: false,
            unified_list: true,
            unified_all: false,
            thread_width: None,
            emoji_dock: false,
            emoji_sticker_tab: false,
            count_preview_accounts: BTreeSet::new(),
            no_recovery_offer_accounts: BTreeSet::new(),
            language: Default::default(),
            text_size: TextSize::System,
            density: Density::System,
            media_preview: PreviewSize::Normal,
            auto_download: Default::default(),
            media_cache_mb: MEDIA_CACHE_DEFAULT_MB,
            translate_rooms: BTreeSet::new(),
            translate_to: None,
            translate_out: Default::default(),
            translate_into: Default::default(),
            translate_skip: Default::default(),
            translate_hidden: Default::default(),
        }
    }
}

const FILE: &str = "settings.json";

/// Tests only. A process spawned while another thread holds the settings lock inherits that fd
/// until its exec completes (seen on macOS), so the lock reads as held and the write fails with
/// WouldBlock. Lock holders (`no_spawn`) hold this shared, a spawn holds it exclusively (`spawn_gate`).
#[cfg(test)]
static SPAWN_GATE: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[cfg(test)]
pub(crate) fn no_spawn() -> std::sync::RwLockReadGuard<'static, ()> {
    SPAWN_GATE.read().unwrap_or_else(|e| e.into_inner())
}

/// Polls instead of queueing as a writer: a queued writer would block the second shared reader of
/// a test that nests two writers (one waits on the other) and deadlock it.
#[cfg(test)]
pub(crate) fn spawn_gate() -> std::sync::RwLockWriteGuard<'static, ()> {
    loop {
        match SPAWN_GATE.try_write() {
            Ok(guard) => return guard,
            Err(std::sync::TryLockError::Poisoned(e)) => return e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    }
}

impl Preferences {
    /// Missing, corrupt or invalid input yields defaults, field by field; unknown keys are ignored.
    pub fn load(dirs: &AppDirs) -> Preferences {
        let read = || -> std::io::Result<Option<serde_json::Map<String, Value>>> {
            match std::fs::read(dirs.config.join(FILE)) {
                Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                    Ok(Value::Object(map)) => Ok(Some(map)),
                    _ => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid settings")),
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        };
        // Steady state: current schema, no lock needed. Otherwise migrate once (best effort: a busy
        // lock or invalid update fields must not hide the user's notification choices).
        let current = |m: &serde_json::Map<String, Value>| m.get("settings_version").and_then(Value::as_u64) == Some(1);
        if let Ok(Some(map)) = read()
            && current(&map)
        {
            return Self::from_map(&map);
        }
        if let Err(error) = prepare_settings(dirs, None) {
            matrix_domain::qeprintln!("{}", diag("settings_migrate", &error));
        }
        match read() {
            Ok(Some(map)) => Self::from_map(&map),
            _ => Self::default(),
        }
    }

    /// Strict read for automatic network operations; only a missing file uses defaults.
    pub fn load_checked(dirs: &AppDirs) -> std::io::Result<Preferences> {
        let bytes = match std::fs::read(dirs.config.join(FILE)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(map)) => {
                validate_update_settings(&map)?;
                Ok(Self::from_map(&map))
            },
            _ => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid settings")),
        }
    }

    fn from_map(map: &serde_json::Map<String, Value>) -> Preferences {
        Preferences {
            theme: map
                .get("theme")
                .and_then(Value::as_str)
                .and_then(Theme::parse),
            // Missing or unknown: blue, as before accents existed; "system" follows the OS.
            accent: match map.get("accent").and_then(Value::as_str) {
                Some("system") => None,
                v => Some(v.and_then(Accent::parse).unwrap_or(Accent::Blue)),
            },
            debug: map
                .get("debug")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            frame_times: map
                .get("frame_times")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            layout_boxes: map
                .get("layout_boxes")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            origin_labels: map
                .get("origin_labels")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            read_receipts: map
                .get("read_receipts")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            receive_calls: map.get("receive_calls").and_then(Value::as_bool).unwrap_or(true),
            call_audio: call_audio(map),
            auto_night: map
                .get("auto_night")
                .and_then(Value::as_str)
                .and_then(AutoNight::parse)
                .unwrap_or_default(),
            wallpaper: map
                .get("wallpaper")
                .and_then(Value::as_str)
                .and_then(Wallpaper::parse)
                .unwrap_or_default(),
            font: map
                .get("font")
                .and_then(Value::as_str)
                .and_then(FontChoice::parse)
                .unwrap_or_default(),
            icon: map
                .get("icon")
                .and_then(Value::as_str)
                .and_then(IconChoice::parse)
                .unwrap_or_default(),
            // Key renamed from "hide_redacted": old files always saved false (the old default),
            // so reading them would pin everyone to «show»; this resets once to the new default.
            hide_redacted: map
                .get("hide_deleted")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            show_status: map.get("show_status").and_then(Value::as_bool).unwrap_or(true),
            close_to_tray: map
                .get("close_to_tray")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            notifications: map
                .get("notifications")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            desktop_entry_dont_ask: map
                .get("desktop_entry_dont_ask")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            update_check_enabled: map
                .get("update_check_enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            last_check: map.get("last_check").and_then(Value::as_u64),
            max_build_seen: map
                .get("max_build_seen")
                .and_then(Value::as_u64)
                .unwrap_or_default(),
            bad_builds: map
                .get("bad_builds")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_u64).collect())
                .unwrap_or_default(),
            update_base: map
                .get("update_base")
                .and_then(Value::as_str)
                .filter(|b| !b.trim().is_empty())
                .map(str::to_owned),
            list_width: map.get("list_width").and_then(Value::as_u64).and_then(|w| u32::try_from(w).ok()),
            message_preview: map.get("message_preview").and_then(Value::as_bool).unwrap_or(true),
            link_previews: map.get("link_previews").and_then(Value::as_bool).unwrap_or(true),
            video_viewer_muted: map.get("video_viewer_muted").and_then(Value::as_bool),
            video_viewer_volume: map.get("video_viewer_volume").and_then(Value::as_u64).filter(|v| (1..=100).contains(v)).map_or(100, |v| v as u8),
            video_viewer_fill: map.get("video_viewer_fill").and_then(Value::as_bool).unwrap_or(false),
            auto_maps: map.get("auto_maps").and_then(Value::as_bool).unwrap_or(false),
            system_video: map.get("system_video").and_then(Value::as_bool).unwrap_or(false),
            video_autoplay: map.get("video_autoplay").and_then(Value::as_bool).unwrap_or(false),
            unified_list: map.get("unified_list").and_then(Value::as_bool).unwrap_or(true),
            unified_all: map.get("unified_all").and_then(Value::as_bool).unwrap_or(false),
            emoji_dock: map.get("emoji_dock").and_then(Value::as_bool).unwrap_or(false),
            emoji_sticker_tab: map.get("emoji_sticker_tab").and_then(Value::as_bool).unwrap_or(false),
            thread_width: map.get("thread_width").and_then(Value::as_u64).and_then(|w| u32::try_from(w).ok()),
            text_size: map.get("text_size").and_then(Value::as_str).and_then(TextSize::parse).unwrap_or_default(),
            density: map.get("density").and_then(Value::as_str).and_then(Density::parse).unwrap_or_default(),
            media_preview: map.get("media_preview").and_then(Value::as_str).and_then(PreviewSize::parse).unwrap_or_default(),
            auto_download: crate::auto_download::AutoDownload::from_json(map.get("auto_download")),
            media_cache_mb: map.get("media_cache_mb").and_then(Value::as_u64)
                .and_then(|mb| MEDIA_CACHE_MB.into_iter().find(|&offered| u64::from(offered) == mb))
                .unwrap_or(MEDIA_CACHE_DEFAULT_MB),
            translate_rooms: map.get("translate_rooms").and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
            translate_to: map.get("translate_to").and_then(Value::as_str).map(str::to_owned),
            translate_out: map.get("translate_out").and_then(Value::as_object)
                .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect()).unwrap_or_default(),
            translate_into: map.get("translate_into").and_then(Value::as_object)
                .map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned()))).collect()).unwrap_or_default(),
            translate_skip: map.get("translate_skip").and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
            translate_hidden: map.get("translate_hidden").and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
            no_recovery_offer_accounts: map
                .get("no_recovery_offer")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_u64).collect())
                .unwrap_or_default(),
            count_preview_accounts: map
                .get("notification_accounts")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .filter(|(_, v)| v.get("count_preview").and_then(Value::as_bool) == Some(true))
                        .filter_map(|(k, _)| k.parse().ok())
                        .collect()
                })
                .unwrap_or_default(),
            language: map.get("language").and_then(Value::as_str).and_then(crate::i18n::Preference::parse).unwrap_or_default(),
        }
    }

    /// Saves «Conteggio» for one catalog account; other accounts and unknown keys stay as they are.
    pub fn set_count_preview(dirs: &AppDirs, account: u64, on: bool) -> std::io::Result<Preferences> {
        let mut saved = None;
        update_settings(dirs, |map| {
            let accounts = map.entry("notification_accounts").or_insert_with(|| json!({}));
            if !accounts.is_object() {
                *accounts = json!({});
            }
            let entry = accounts.as_object_mut().expect("object").entry(account.to_string()).or_insert_with(|| json!({}));
            if !entry.is_object() {
                *entry = json!({});
            }
            entry["count_preview"] = json!(on);
            saved = Some(Self::from_map(map));
        })?;
        Ok(saved.expect("transaction closure executed"))
    }

    /// «Non chiedere più per questo account»: local to this device, never sent to the server.
    pub fn suppress_recovery_offer(dirs: &AppDirs, account: u64) -> std::io::Result<Preferences> {
        let mut saved = None;
        update_settings(dirs, |map| {
            let mut ids = Self::from_map(map).no_recovery_offer_accounts;
            ids.insert(account);
            map.insert("no_recovery_offer".into(), json!(ids));
            saved = Some(Self::from_map(map));
        })?;
        Ok(saved.expect("transaction closure executed"))
    }

    pub fn update(dirs: &AppDirs, change: impl FnOnce(&mut Preferences)) -> std::io::Result<Preferences> {
        let mut saved = None;
        update_settings(dirs, |map| {
            let mut prefs = Self::from_map(map);
            change(&mut prefs);
            prefs.encode(map);
            saved = Some(prefs);
        })?;
        Ok(saved.expect("transaction closure executed"))
    }

    /// `update` off the UI thread: the atomic write syncs the file and the directory, which stalls a frame for up to seconds on a loaded disk.
    /// One writer thread runs the changes in call order; a failure goes to `on_error`.
    pub fn update_later(dirs: &AppDirs, change: impl FnOnce(&mut Preferences) + Send + 'static, on_error: impl FnOnce(std::io::Error) + Send + 'static) {
        let dirs = dirs.clone();
        write_later(Box::new(move || if let Err(e) = Self::update(&dirs, change) { on_error(e) }));
    }

    /// Legacy snapshot writer; runtime callers migrate to field-level updates.
    pub fn save(&self, dirs: &AppDirs) -> std::io::Result<()> {
        update_settings(dirs, |map| self.encode(map))
    }

    fn encode(&self, map: &mut serde_json::Map<String, Value>) {
        let body = json!({ "theme": self.theme.map_or("system", Theme::name), "accent": self.accent.map_or("system", Accent::name), "debug": self.debug, "frame_times": self.frame_times, "layout_boxes": self.layout_boxes, "origin_labels": self.origin_labels, "read_receipts": self.read_receipts, "receive_calls": self.receive_calls, "call_microphone": self.call_audio.microphone, "call_speaker": self.call_audio.speaker, "call_echo_cancellation": self.call_audio.echo_cancellation, "call_noise_suppression": self.call_audio.noise_suppression, "call_auto_gain": self.call_audio.auto_gain, "call_kbps": self.call_audio.kbps, "auto_night": self.auto_night.name(), "wallpaper": self.wallpaper.name(), "font": self.font.name(), "icon": self.icon.name(), "hide_deleted": self.hide_redacted, "show_status": self.show_status, "close_to_tray": self.close_to_tray, "notifications": self.notifications, "desktop_entry_dont_ask": self.desktop_entry_dont_ask, "update_check_enabled": self.update_check_enabled, "last_check": self.last_check, "max_build_seen": self.max_build_seen, "bad_builds": self.bad_builds, "update_base": self.update_base, "list_width": self.list_width, "message_preview": self.message_preview, "link_previews": self.link_previews, "video_viewer_muted": self.video_viewer_muted, "video_viewer_volume": self.video_viewer_volume, "auto_maps": self.auto_maps, "system_video": self.system_video, "video_autoplay": self.video_autoplay, "unified_list": self.unified_list, "unified_all": self.unified_all, "thread_width": self.thread_width, "emoji_dock": self.emoji_dock, "emoji_sticker_tab": self.emoji_sticker_tab, "language": self.language.code(), "text_size": self.text_size.name(), "density": self.density.name(), "media_preview": self.media_preview.name(), "auto_download": self.auto_download.to_json(), "media_cache_mb": self.media_cache_mb, "translate_rooms": self.translate_rooms, "translate_to": self.translate_to, "translate_out": self.translate_out });
        if let Value::Object(own) = body {
            map.extend(own);
        }
        // Outside the literal above: one more key there passes the macro's recursion limit.
        map.insert("video_viewer_fill".into(), json!(self.video_viewer_fill));
        map.insert("call_input_volume".into(), json!(self.call_audio.input_volume));
        map.insert("call_output_volume".into(), json!(self.call_audio.output_volume));
        map.insert("translate_into".into(), json!(self.translate_into));
        map.insert("translate_skip".into(), json!(self.translate_skip));
        map.insert("translate_hidden".into(), json!(self.translate_hidden));
    }
}

/// Waits (3 s at most) for the queued writes: called on exit so the last change is not lost.
pub fn flush_writes() {
    let (tx, rx) = std::sync::mpsc::channel();
    write_later(Box::new(move || { let _ = tx.send(()); }));
    // Tests read the file right after: on a loaded disk they wait longer than a closing app would.
    let limit = if cfg!(any(test, feature = "test-thread-writer")) { 60 } else { 3 };
    let _ = rx.recv_timeout(std::time::Duration::from_secs(limit));
}

pub(crate) fn write_later(job: Box<dyn FnOnce() + Send>) {
    type Writer = std::sync::mpsc::Sender<Box<dyn FnOnce() + Send>>;
    fn spawn() -> Writer {
        let (tx, rx) = std::sync::mpsc::channel::<Box<dyn FnOnce() + Send>>();
        std::thread::spawn(move || rx.into_iter().for_each(|job| job()));
        tx
    }
    // Tests run in parallel: one writer per test thread, or the fsyncs of every test queue behind each other and a loaded disk
    // delays a test's own `flush_writes` past its timeout.
    #[cfg(any(test, feature = "test-thread-writer"))]
    {
        thread_local!(static WRITER: Writer = spawn());
        WRITER.with(|tx| { let _ = tx.send(job); });
    }
    #[cfg(not(any(test, feature = "test-thread-writer")))]
    {
        static WRITER: std::sync::OnceLock<Writer> = std::sync::OnceLock::new();
        let _ = WRITER.get_or_init(spawn).send(job);
    }
}

/// One log line: stable code + ErrorKind only, never paths, JSON or ids.
fn diag(code: &str, error: &std::io::Error) -> String {
    format!("Gnobbi: {code} {:?}", error.kind())
}

/// The saved sound of the calls; anything missing or not understood is the default.
fn call_audio(map: &serde_json::Map<String, Value>) -> matrix_domain::call::AudioSettings {
    let text = |k| map.get(k).and_then(Value::as_str).map(str::to_owned);
    let on = |k| map.get(k).and_then(Value::as_bool).unwrap_or(true);
    let kbps = map.get("call_kbps").and_then(Value::as_u64).and_then(|v| matrix_domain::call::CALL_KBPS.into_iter().find(|&k| u64::from(k) == v));
    let volume = |k| map.get(k).and_then(Value::as_u64).and_then(|v| u16::try_from(v).ok()).filter(|&v| v <= matrix_domain::call::CALL_VOLUME_MAX).unwrap_or(100);
    matrix_domain::call::AudioSettings {
        input_volume: volume("call_input_volume"),
        output_volume: volume("call_output_volume"),
        microphone: text("call_microphone"),
        speaker: text("call_speaker"),
        echo_cancellation: on("call_echo_cancellation"),
        noise_suppression: on("call_noise_suppression"),
        auto_gain: on("call_auto_gain"),
        kbps: kbps.unwrap_or(matrix_domain::call::AudioSettings::default().kbps),
    }
}

fn validate_update_settings(map: &serde_json::Map<String, Value>) -> std::io::Result<()> {
    let valid = map.get("settings_version").is_none_or(|v| v.as_u64().is_some_and(|n| n <= 1))
        && map.get("update_check_enabled").is_none_or(Value::is_boolean)
        && map.get("update_base").is_none_or(|v| v.is_null() || v.is_string())
        && map.get("last_check").is_none_or(|v| v.is_null() || v.as_u64().is_some())
        && map.get("max_build_seen").is_none_or(|v| v.as_u64().is_some())
        && map.get("bad_builds").is_none_or(|v| v.as_array().is_some_and(|a| a.iter().all(|n| n.as_u64().is_some())));
    if valid { Ok(()) } else { Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid update settings")) }
}

/// Reads `settings.json` as an object (empty when missing or corrupt).
pub(crate) fn read_settings(dirs: &AppDirs) -> serde_json::Map<String, Value> {
    match std::fs::read(dirs.config.join(FILE)).map(|b| serde_json::from_slice::<Value>(&b)) {
        Ok(Ok(Value::Object(map))) => map,
        _ => Default::default(),
    }
}

/// Read-modify-write of `settings.json`, atomic and owner-only; several stores share the file.
pub(crate) fn update_settings(
    dirs: &AppDirs,
    change: impl FnOnce(&mut serde_json::Map<String, Value>),
) -> std::io::Result<()> {
    prepare_settings(dirs, Some(Box::new(change)))
}

type SettingsChange<'a> = Box<dyn FnOnce(&mut serde_json::Map<String, Value>) + 'a>;

fn prepare_settings(
    dirs: &AppDirs,
    change: Option<SettingsChange<'_>>,
) -> std::io::Result<()> {
    #[cfg(test)]
    let _no_spawn = no_spawn();
    // Writers of this process queue per config folder (the file lock below is for other processes and would fail them with WouldBlock); reads never wait.
    static IN_PROCESS: std::sync::Mutex<Vec<(std::path::PathBuf, std::sync::Arc<std::sync::Mutex<()>>)>> = std::sync::Mutex::new(Vec::new());
    let turn = change.is_some().then(|| {
        let mut all = IN_PROCESS.lock().unwrap_or_else(|e| e.into_inner());
        match all.iter().find(|(path, _)| *path == dirs.config) {
            Some((_, turn)) => turn.clone(),
            None => { let turn = std::sync::Arc::new(std::sync::Mutex::new(())); all.push((dirs.config.clone(), turn.clone())); turn }
        }
    });
    let _queued = turn.as_ref().map(|turn| turn.lock().unwrap_or_else(|e| e.into_inner()));
    #[cfg(unix)]
    crate::create_private_dir(&dirs.config)?;
    #[cfg(not(unix))]
    std::fs::create_dir_all(&dirs.config)?;
    let path = dirs.config.join(FILE);
    reject_non_file(&path)?;
    let lock_path = dirs.config.join("settings.json.lock");
    reject_non_file(&lock_path)?;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true);
    no_follow(&mut opts);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let lock = opts.open(&lock_path)?;
    validate_regular(&lock.metadata()?)?;
    lock.try_lock().map_err(std::io::Error::from)?;
    let _unlock = Unlock(lock);
    reject_non_file(&path)?;
    let read = |path: &std::path::Path| -> std::io::Result<Vec<u8>> {
        reject_non_file(path)?;
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true);
        no_follow(&mut opts);
        let mut file = opts.open(path)?;
        validate_regular(&file.metadata()?)?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut bytes)?;
        Ok(bytes)
    };
    let legacy = if dirs.config.file_name().is_some_and(|n| n == if cfg!(target_os = "linux") { "gnobbi" } else { "Gnobbi" }) {
        Some(dirs.config.with_file_name(if cfg!(target_os = "linux") { "dime" } else { "Dime" }).join(FILE))
    } else {
        None
    };
    let bytes = match read(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match legacy {
            Some(ref path) => match read(path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                result => Some(result?),
            },
            None => None,
        },
        result => Some(result?),
    };
    let had_file = bytes.is_some();
    let mut map = match bytes {
        Some(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(map)) => map,
            _ => return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid settings")),
        },
        None => Default::default(),
    };
    validate_update_settings(&map)?;
    let needs_migration = had_file && (map.get("settings_version").is_none() || !path.exists());
    if change.is_none() && !needs_migration {
        return Ok(());
    }
    map.insert("settings_version".into(), json!(1));
    let call_filter = |map: &serde_json::Map<String, Value>| matrix_engine::push::CallFilter {
        receive: map.get("receive_calls").and_then(Value::as_bool).unwrap_or(true),
    };
    let calls_before = call_filter(&map);
    if let Some(change) = change { change(&mut map); }
    let calls = call_filter(&map);
    // The iOS notification extension sees only the data dir. Off is mirrored before the save and on after it: a failure in between hides.
    let preview_off = map.get("message_preview").and_then(Value::as_bool) == Some(false);
    let marker = (!dirs.data.as_os_str().is_empty()).then(|| dirs.data.join(matrix_engine::push::NO_PREVIEW_FILE));
    if preview_off && let Some(marker) = &marker {
        #[cfg(unix)]
        crate::create_private_dir(&dirs.data)?;
        #[cfg(not(unix))]
        std::fs::create_dir_all(&dirs.data)?;
        std::fs::write(marker, [])?;
    }
    // Same rule for the call filter: the stricter of old and new before the save, the new one after it.
    let calls_dir = marker.is_some().then_some(dirs.data.as_path());
    let strict = matrix_engine::push::CallFilter {
        receive: calls_before.receive && calls.receive,
    };
    if let Some(data) = calls_dir
        && strict != Default::default()
    {
        #[cfg(unix)]
        crate::create_private_dir(data)?;
        #[cfg(not(unix))]
        std::fs::create_dir_all(data)?;
        strict.write(data)?;
    }
    static NEXT_TEMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let (tmp, mut file) = loop {
        let n = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let tmp = dirs.config.join(format!("{FILE}.{}.{}.tmp", std::process::id(), n));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        match opts.open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = (|| {
        file.write_all(Value::Object(map).to_string().as_bytes())?;
        file.sync_all()?;
        drop(file);
        reject_non_file(&path)?;
        std::fs::rename(&tmp, &path)?;
        #[cfg(unix)]
        std::fs::File::open(&dirs.config)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    } else if !preview_off && let Some(marker) = &marker {
        match std::fs::remove_file(marker) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => (),
        }
    }
    if result.is_ok() && let Some(data) = calls_dir {
        calls.write(data)?;
    }
    result
}

/// A child forked while the lock is held keeps a copy of the descriptor until its exec, and closing
/// ours would leave the lock held through that copy: unlock explicitly, whoever else holds the fd.
struct Unlock(std::fs::File);

impl Drop for Unlock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn reject_non_file(path: &std::path::Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => validate_regular(&metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn validate_regular(metadata: &std::fs::Metadata) -> std::io::Result<()> {
    if !metadata.file_type().is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "hard link rejected"));
        }
    }
    Ok(())
}

fn no_follow(opts: &mut std::fs::OpenOptions) {
    #[cfg(target_os = "linux")]
    std::os::unix::fs::OpenOptionsExt::custom_flags(opts, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(target_os = "macos")]
    std::os::unix::fs::OpenOptionsExt::custom_flags(opts, 0x100 | 0x4);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(opts, 0x0020_0000);
}

#[cfg(test)]
mod diag_tests {
    #[test]
    fn diag_line_has_code_and_kind_only() {
        let e = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "/home/u/secret.json @user:srv");
        assert_eq!(super::diag("settings_migrate", &e), "Gnobbi: settings_migrate PermissionDenied");
    }
}

#[cfg(test)]
mod scale_tests {
    use super::*;
    use serde_json::json;

    fn from(v: Value) -> Preferences {
        Preferences::from_map(v.as_object().unwrap())
    }

    #[test]
    fn missing_or_unknown_scale_fields_mean_follow_the_system() {
        for v in [json!({}), json!({"theme": "dark"}), json!({"text_size": 3, "density": "huge"})] {
            let p = from(v);
            assert_eq!((p.text_size, p.density), (TextSize::System, Density::System));
        }
        let p = from(json!({"text_size": "large", "density": "compact"}));
        assert_eq!((p.text_size, p.density), (TextSize::Large, Density::Compact));
    }

    #[test]
    fn the_drawer_tab_is_remembered_and_defaults_to_emoji() {
        let mut map = serde_json::Map::new();
        Preferences { emoji_sticker_tab: true, ..Preferences::default() }.encode(&mut map);
        assert!(Preferences::from_map(&map).emoji_sticker_tab);
        map.remove("emoji_sticker_tab");
        assert!(!Preferences::from_map(&map).emoji_sticker_tab, "old preferences open on Emoji");
        assert!(!Preferences::default().emoji_sticker_tab);
    }

    #[test]
    fn the_scale_round_trips_through_the_settings_map() {
        let mut map = serde_json::Map::new();
        Preferences { text_size: TextSize::Small, density: Density::Comfortable, ..Preferences::default() }.encode(&mut map);
        let p = Preferences::from_map(&map);
        assert_eq!((p.text_size, p.density), (TextSize::Small, Density::Comfortable));
    }

    #[test]
    fn the_preview_size_is_saved_read_back_and_normal_by_default() {
        for v in [json!({}), json!({"media_preview": 2}), json!({"media_preview": "huge"})] {
            assert_eq!(from(v).media_preview, PreviewSize::Normal);
        }
        for size in PreviewSize::ALL {
            let mut map = serde_json::Map::new();
            Preferences { media_preview: size, ..Preferences::default() }.encode(&mut map);
            assert_eq!(Preferences::from_map(&map).media_preview, size);
        }
        assert_eq!(PreviewSize::ALL.map(PreviewSize::percent), [75, 100, 130, 160]);
    }

    #[test]
    fn debug_mode_round_trips_and_is_off_by_default() {
        let mut map = serde_json::Map::new();
        Preferences { debug: true, ..Preferences::default() }.encode(&mut map);
        assert!(Preferences::from_map(&map).debug);
        assert!(!Preferences::from_map(&serde_json::Map::new()).debug);
        let mut map = serde_json::Map::new();
        Preferences { frame_times: true, ..Preferences::default() }.encode(&mut map);
        assert!(Preferences::from_map(&map).frame_times);
        assert!(!Preferences::from_map(&serde_json::Map::new()).frame_times);
        let mut map = serde_json::Map::new();
        Preferences { layout_boxes: true, ..Preferences::default() }.encode(&mut map);
        assert!(Preferences::from_map(&map).layout_boxes);
        assert!(!Preferences::from_map(&serde_json::Map::new()).layout_boxes);
        let mut map = serde_json::Map::new();
        Preferences { origin_labels: true, ..Preferences::default() }.encode(&mut map);
        assert!(Preferences::from_map(&map).origin_labels);
        assert!(!Preferences::from_map(&serde_json::Map::new()).origin_labels);
        assert!(!Preferences::default().origin_labels);
    }

    #[test]
    fn origin_labels_survives_a_save_and_a_load() {
        let _no_spawn = no_spawn();
        let dir = std::env::temp_dir().join(format!("prefs-origin-labels-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        assert!(!Preferences::load(&dirs).origin_labels, "no file: off");
        Preferences::update(&dirs, |p| p.origin_labels = true).unwrap();
        let p = Preferences::load_checked(&dirs).unwrap();
        assert!(p.origin_labels && !p.debug && !p.layout_boxes, "only its own switch moved");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layout_boxes_is_off_by_default_and_survives_a_save_and_a_load() {
        let _no_spawn = no_spawn();
        let dir = std::env::temp_dir().join(format!("prefs-layout-boxes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        assert!(!Preferences::default().layout_boxes && !Preferences::load(&dirs).layout_boxes, "no file: off");
        Preferences::update(&dirs, |p| p.layout_boxes = true).unwrap();
        let p = Preferences::load_checked(&dirs).unwrap();
        assert!(p.layout_boxes && !p.debug && !p.frame_times, "only its own switch moved");
        Preferences::update(&dirs, |p| p.layout_boxes = false).unwrap();
        assert!(!Preferences::load(&dirs).layout_boxes);
        // A value that is not a boolean reads as off.
        let mut map = serde_json::Map::new();
        map.insert("layout_boxes".into(), json!("yes"));
        assert!(!Preferences::from_map(&map).layout_boxes);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_viewer_sound_choice_round_trips_and_is_unset_until_chosen() {
        assert_eq!(Preferences::from_map(&serde_json::Map::new()).video_viewer_muted, None);
        for choice in [None, Some(false), Some(true)] {
            let mut map = serde_json::Map::new();
            Preferences { video_viewer_muted: choice, ..Preferences::default() }.encode(&mut map);
            assert_eq!(Preferences::from_map(&map).video_viewer_muted, choice);
        }
    }

    #[test]
    fn the_viewer_fill_choice_round_trips_and_is_off_by_default() {
        assert!(!Preferences::default().video_viewer_fill);
        assert!(!Preferences::from_map(&serde_json::Map::new()).video_viewer_fill);
        for choice in [false, true] {
            let mut map = serde_json::Map::new();
            Preferences { video_viewer_fill: choice, ..Preferences::default() }.encode(&mut map);
            assert_eq!(Preferences::from_map(&map).video_viewer_fill, choice);
        }
    }

    #[test]
    fn video_autoplay_is_off_by_default_and_round_trips() {
        assert!(!Preferences::default().video_autoplay);
        assert!(!Preferences::from_map(&serde_json::Map::new()).video_autoplay);
        let mut map = serde_json::Map::new();
        Preferences { video_autoplay: true, ..Preferences::default() }.encode(&mut map);
        assert!(Preferences::from_map(&map).video_autoplay);
    }

    #[test]
    fn system_video_round_trips_and_an_older_file_keeps_the_app_player() {
        let mut map = serde_json::Map::new();
        Preferences { system_video: true, ..Preferences::default() }.encode(&mut map);
        assert_eq!(map.get("system_video"), Some(&json!(true)));
        assert!(Preferences::from_map(&map).system_video);
        assert!(!Preferences::from_map(&serde_json::Map::new()).system_video);
    }

    #[test]
    fn media_cache_size_round_trips_and_only_an_offered_one_is_read() {
        let mut map = serde_json::Map::new();
        Preferences { media_cache_mb: 10240, ..Preferences::default() }.encode(&mut map);
        assert_eq!(Preferences::from_map(&map).media_cache_mb, 10240);
        assert_eq!(Preferences::from_map(&serde_json::Map::new()).media_cache_mb, 2048, "older files: 2 GB");
        for bad in [json!(0), json!(3000), json!(u64::MAX), json!("500")] {
            map.insert("media_cache_mb".into(), bad.clone());
            assert_eq!(Preferences::from_map(&map).media_cache_mb, 2048, "{bad}");
        }
    }

    #[test]
    fn auto_maps_round_trips_and_an_older_file_keeps_it_off() {
        let mut map = serde_json::Map::new();
        Preferences { auto_maps: true, ..Preferences::default() }.encode(&mut map);
        assert_eq!(map.get("auto_maps"), Some(&json!(true)));
        assert!(Preferences::from_map(&map).auto_maps);
        assert!(!Preferences::from_map(&serde_json::Map::new()).auto_maps);
    }

    #[test]
    fn the_auto_download_limits_round_trip_and_an_older_file_keeps_the_defaults() {
        use crate::auto_download::{Kind, Limit, Network};
        let mut p = Preferences::default();
        p.auto_download.set(Kind::Video, Network::Mobile, Limit::Mb5);
        p.auto_download.set(Kind::Photo, Network::Wifi, Limit::Never);
        let mut map = serde_json::Map::new();
        p.encode(&mut map);
        assert_eq!(Preferences::from_map(&map).auto_download, p.auto_download);
        assert_eq!(Preferences::from_map(&serde_json::Map::new()).auto_download, Default::default());
    }

    #[test]
    fn dynamic_type_categories_follow_apples_curve_and_combine_with_the_choice() {
        let f = |c: &str| dynamic_type_scale(&format!("UICTContentSizeCategory{c}"));
        assert_eq!((f("XS"), f("L"), f("XXXL"), f("AccessibilityXL"), f("AccessibilityXXXL")), (0.82, 1., 1.35, 2.35, 3.12));
        assert_eq!(dynamic_type_scale("garbage"), 1.);
        assert_eq!(TextSize::System.zoom(f("AccessibilityXXXL")), 3.12);
        // a manual choice ignores the system size, in both directions
        assert_eq!((TextSize::Large.zoom(f("AccessibilityXL")), TextSize::Small.zoom(f("XS"))), (1.15, 0.9));
    }

    #[test]
    fn zoom_never_squeezes_the_layout_below_the_minimum_width() {
        assert_eq!((fit_zoom(3.12, 402.), fit_zoom(1.2, 402.), fit_zoom(3.12, 0.), fit_zoom(2., 200.)), (402. / 300., 1.2, 3.12, 1.));
    }

    #[test]
    fn levels_map_to_growing_measures() {
        let [s, c, n, k] = Density::ALL.map(Density::metrics);
        assert_eq!(s, n, "follow the text = the standard measures");
        assert_eq!((c.button, n.button, k.button), (28., 32., 36.));
        assert_eq!((c.icon, n.icon, k.icon), (16., 18., 20.));
        assert!(c.pad_x < n.pad_x && n.pad_x < k.pad_x && c.gap < n.gap && n.gap < k.gap);
        assert!(k.button >= k.icon * 1.5, "touch area well above the glyph");
    }

    #[test]
    fn final_scale_is_the_system_factor_or_the_override_clamped() {
        assert_eq!(TextSize::System.zoom(1.25), 1.25);
        assert_eq!(TextSize::System.zoom(5.), 3.2);
        assert_eq!(TextSize::System.zoom(0.5), 0.8);
        for bad in [0., -1., f32::NAN, f32::INFINITY] {
            assert_eq!(TextSize::System.zoom(bad), 1., "unreadable = 1.0");
        }
        assert_eq!((TextSize::Small.zoom(1.5), TextSize::Normal.zoom(1.5), TextSize::Large.zoom(1.5)), (0.9, 1., 1.15));
    }

    #[test]
    fn system_text_scale_readers() {
        assert_eq!(parse_gsettings_scale("1.25\n"), Some(1.25));
        assert_eq!(parse_gsettings_scale("uint32 1\n"), None);
        assert_eq!(parse_gsettings_scale("garbage"), None);
        assert_eq!(parse_windows_text_scale("    TextScaleFactor    REG_DWORD    0x96\n"), Some(1.5));
        assert_eq!(parse_windows_text_scale("ERROR: The system was unable to find the specified registry key"), None);
    }

    #[test]
    fn writes_run_off_the_caller_in_call_order() {
        // Holds off a process spawn (`spawn_gate`) that would stall the shared writer thread past these timeouts.
        let _no_spawn = no_spawn();
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let (out_tx, out_rx) = std::sync::mpsc::channel();
        let caller = std::thread::current().id();
        let out = out_tx.clone();
        // The first write waits for the gate: a synchronous call would stall here until the timeout and fail.
        write_later(Box::new(move || { gate_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(); out.send((1, std::thread::current().id())).unwrap(); }));
        write_later(Box::new(move || out_tx.send((2, std::thread::current().id())).unwrap()));
        assert!(out_rx.try_recv().is_err());
        gate_tx.send(()).unwrap();
        let timeout = std::time::Duration::from_secs(5);
        let (first, second) = (out_rx.recv_timeout(timeout).unwrap(), out_rx.recv_timeout(timeout).unwrap());
        assert_eq!((first.0, second.0), (1, 2));
        assert!(first.1 != caller && first.1 == second.1);
    }

    /// A write from the caller's thread while a queued one is running must wait its turn, not fail with WouldBlock and lose the value.
    #[test]
    fn ui_write_during_background_write_is_kept() {
        // Holds off a process spawn (`spawn_gate`) that would stall the shared writer thread past these timeouts.
        let _no_spawn = no_spawn();
        let dir = std::env::temp_dir().join(format!("prefs-bg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        Preferences::update(&dirs, |p| p.list_width = Some(300)).unwrap();
        let (in_tx, in_rx) = std::sync::mpsc::channel::<()>();
        Preferences::update_later(&dirs, move |p| { p.emoji_dock = true; in_tx.send(()).unwrap(); std::thread::sleep(std::time::Duration::from_millis(300)); }, |e| panic!("background write failed: {e}"));
        in_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        Preferences::update(&dirs, |p| p.list_width = Some(410)).unwrap();
        crate::emoji_catalog::Recents::record(&dirs, "\u{1F980}").unwrap();
        let after = Preferences::load(&dirs);
        assert_eq!((after.list_width, after.emoji_dock), (Some(410), true));
        assert_eq!(crate::emoji_catalog::Recents::load(&dirs).items().first().map(String::as_str), Some("\u{1F980}"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flush_waits_for_queued_writes() {
        // Holds off a process spawn (`spawn_gate`) that would stall the shared writer thread past these timeouts.
        let _no_spawn = no_spawn();
        let dir = std::env::temp_dir().join(format!("prefs-flush-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        Preferences::update_later(&dirs, |p| { std::thread::sleep(std::time::Duration::from_millis(200)); p.list_width = Some(333); }, |e| panic!("{e}"));
        flush_writes();
        assert_eq!(Preferences::load(&dirs).list_width, Some(333));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, unix))]
mod fork_tests {
    use super::*;

    /// A child forked while the settings lock is held (stuck before its exec, as in a `Command`
    /// spawn) must not keep the lock held after the writer is done.
    #[test]
    fn a_child_forked_under_the_lock_does_not_keep_it_held() {
        let root = std::env::temp_dir().join(format!("gnobbi-fork-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let d = AppDirs { config: root.join("cfg"), data: root.join("d"), cache: root.join("c") };
        let mut pipe = [0; 2];
        assert_eq!(unsafe { libc::pipe(pipe.as_mut_ptr()) }, 0);
        let mut pid = 0;
        update_settings(&d, |_| {
            // SAFETY: the child only closes, reads and exits (async-signal-safe calls).
            pid = unsafe { libc::fork() };
            if pid == 0 {
                let mut byte = 0u8;
                unsafe { libc::close(pipe[1]) };
                unsafe { libc::read(pipe[0], (&raw mut byte).cast(), 1) };
                unsafe { libc::_exit(0) };
            }
        })
        .unwrap();
        assert!(pid > 0);
        let second = update_settings(&d, |m| drop(m.insert("probe".into(), json!(1))));
        // The child lives until here (EOF on the pipe), however slow the first write was.
        unsafe { libc::close(pipe[0]) };
        unsafe { libc::close(pipe[1]) };
        unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
        second.unwrap();
    }
}
