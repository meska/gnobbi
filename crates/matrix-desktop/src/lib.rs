//! App layer shared by the egui frontend (bin `gnobbi`): state, preferences, projections; no UI toolkit.
// The call service is a deep future over the SDK sync types; the settings `json!` is as deep.
#![recursion_limit = "256"]

pub mod audio_session;
#[cfg(feature = "calls")]
pub mod call;
pub mod call_state;
#[cfg(feature = "calls")]
pub mod call_test;
pub mod build_info;
pub mod calendar;
#[cfg(target_os = "linux")]
pub mod linux_video_protocol;
#[cfg(target_os = "linux")]
pub mod linux_video_helper;
pub mod chat_windows;

/// Every tracing subscriber of the app starts here: tracing-subscriber reports write failures with `eprintln!`, which panics on a closed stderr.
pub fn quiet_fmt() -> tracing_subscriber::fmt::SubscriberBuilder { tracing_subscriber::fmt().log_internal_errors(false) }


/// Keeps a console child from flashing a black window when the GUI app launches it (Windows only; no-op elsewhere).
pub fn no_console_window(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}
pub mod diagnostics;
pub mod feedback;
pub mod hooks;
pub mod a11y_dump;
pub mod http;
pub mod verified_download;
#[cfg(feature = "stt-whisper")]
pub mod models;
#[cfg(all(test, feature = "stt-whisper"))]
mod models_tests;
#[cfg(all(test, feature = "stt-whisper"))]
mod models_tests_extra;
#[cfg(all(test, feature = "stt-whisper"))]
mod models_tests_extra_cases;
#[cfg(test)]
mod verified_download_tests;
pub mod crash_log;
pub mod clipboard_image;
pub mod error_log;
pub mod composer_image;
pub mod paste_files;

pub mod i18n;
pub mod new_chat;
pub mod notification_avatar;
pub mod notifications;
pub mod taskbar_badge;
#[cfg(target_os = "linux")]
pub mod launcher_badge;
pub mod push;
pub mod room_chain;
pub mod share_intake;
pub mod search_list;
pub mod soft_keyboard;
#[cfg(feature = "stt-whisper")]
pub mod speech_models;
#[cfg(feature = "stt-whisper")]
pub mod translation_models;
// «Nuova versione» of the store builds (logic builds everywhere; the checker thread runs on Apple only).
pub mod store_update;
pub mod thread_badges;
pub mod thread_nav;
// In-app updater: Windows, Linux, the macOS Developer ID app (the DMG; the App Store/TestFlight build has a receipt and is left to Apple) and the Android `direct` flavor (iOS and the Play build go through the stores).
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos"))]
pub mod update;

/// The Linux build pins DejaVu; Windows has no DejaVu.
#[cfg(not(windows))]
pub const UI_FONT: &str = "DejaVu Sans";
#[cfg(windows)]
pub const UI_FONT: &str = "Segoe UI";
#[cfg(not(windows))]
pub const SERIF_FONT: &str = "DejaVu Serif";
#[cfg(windows)]
pub const SERIF_FONT: &str = "Georgia";
#[cfg(not(windows))]
pub const MONO_FONT: &str = "DejaVu Sans Mono";
#[cfg(windows)]
pub const MONO_FONT: &str = "Consolas";
mod verification;
mod credential_input;
pub use credential_input::{CredentialInput, LoginInput, line_range, word_range};
pub mod app_icon;
pub mod directory_rooms;
mod link_requests;
pub use link_requests::{LinkMenu, LinkSource, MessageLinkRequests, MessageLinkTarget, link_at};
pub mod inactive;
pub mod identity_reset;
pub mod key_export;
pub mod app_id;
pub use matrix_engine::verification::DevicePlatform;
pub use verification::{DeviceVerification, EmailPage, email_error_line, WAIT_FALLBACK_SECS, waiting_status, PopupBody, PopupButton, PopupView, device_detail, device_label, device_title};
mod signin_form;
pub use signin_form::{FormStatus, SetupPhase, SignInForm, SignInSource, visible_fields};
mod account_catalog;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod account_cli;
mod account_list;
mod app_dirs;
pub mod app_group;
pub mod desktop_entry;
// Linux only: the uid comes from /proc/self, and on macOS nothing calls it (the OS opens links itself).
#[cfg(target_os = "linux")]
pub mod single_instance;
pub mod windows_link;

#[cfg(windows)]
pub use windows_link as single_instance;
pub use account_catalog::{AccountCatalog, AccountEntry};
pub use account_list::{AccountRow, account_rows, initials};
pub use app_dirs::{AppDirs, Platform, app_dirs};
mod accent;
pub mod gnome;
pub use matrix_engine::svg_raster;
pub use accent::{Accent, current_accent, set_accent, system_accent};
mod preferences;
pub mod quick_search;
pub mod add_server;
pub mod directory_servers;
mod rail_layout;
mod room_status;
pub use room_status::{RoomStatusChoices, StatusChoice};
pub use preferences::{
    AutoNight, Density, FontChoice, IconChoice, Metrics, Preferences, PreviewSize, SCALE_RANGE, TextSize, Wallpaper, dynamic_type_scale, fit_zoom, Theme, parse_gsettings_scale, parse_windows_text_scale, is_night_hour, local_hour, set_font,
    ui_font, flush_writes, MEDIA_CACHE_MB,
};
pub use rail_layout::{RailLayout, RailLayouts};
mod composer;
mod connection_options;
pub use composer::{
    Composer, EMOJI_SET, mention_matches, mention_token, next_boundary, prev_boundary,
};
pub use connection_options::create_private_dir;
pub use connection_options::{
    RestoreOptions, SignInOptions, bundle_launch_args, default_signin_args, linux_launch_args,
    take_matrix_link,
};
mod links;
pub mod mention_gaps;
pub use links::{
    LinkConfirmation, LinkConfirmationRequest, MessageLink, SafeWebUrl, message_links, open_url, open_with,
};
mod voice;
mod audio_device;
pub mod audio_player;
#[cfg(target_os = "linux")]
pub mod linux_video_playback;
pub mod video_backend;
pub mod video_player;
pub mod voice_recorder;
pub mod system_theme;
pub use voice::{max_note_samples, voice_attachment};
pub mod auto_download;
pub mod thumb_cache;
#[cfg(feature = "stt-whisper")]
pub mod transcript_cache;
mod live_media;
pub use live_media::{LiveMedia, RETRY_AFTER};
mod live_operations;
pub use live_operations::{LiveOperations, Wish, overlay as overlay_reactions};
pub mod read_track;
mod live_history;
pub use live_history::{HistorySession, HistoryStatus, SETTLE};
mod history;
pub use history::{reply_label,
    DemoEvent, DemoHistory, DemoSendState, VideoFacts, StampMark, bubble_stamp, stamp_mark, debug_room_line, opens_message_menu,
};
pub mod big_emoji;
pub mod emoji_catalog;
pub mod row_text;
pub mod time_fmt;
pub mod poll_text;
mod sidebar;
mod unified;
pub mod tray_menu;
pub mod typing;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub mod tray; // tray-icon does not exist on iOS or Android
pub use unified::{UnifiedList, carry_view, badge_totals, shows_account_mark, unified_applies, rail_unified};
pub use sidebar::{InviteState, Navigation, group_label, NavigationEntry, Sidebar, SidebarRoom, reading_offset};

#[derive(Clone, Copy, Debug)]
pub struct DesignTokens {
    pub width: f32,
    pub height: f32,
    pub sidebar: f32,
    pub header: f32,
    pub bottom_bar: f32,
    pub surface: u32,
    pub text: u32,
    pub secondary: u32,
    pub placeholder: u32,
    pub accent: u32,
    pub timeline: u32,
    pub thread_background: u32,
    pub outgoing: u32,
    pub selected: u32,
    pub border: u32,
    pub input: u32,
    pub disabled: u32,
    pub selection: u32,
    pub mention_row: u32,
    pub error: u32,
    pub on_accent: u32,
    /// Update offers and other one-off notices: a hue no accent, unread badge or error shares.
    pub notice: u32,
    pub on_notice: u32,
    pub avatar_text: u32,
    /// Chat background gradient: corners clockwise from top left.
    pub wallpaper: [u32; 4],
}


/// Avatar fallback colour: identity, not theme.
pub const AVATAR_FALLBACK: u32 = 0x53936b;




/// Scrim behind dialogs (RGBA): the same in every theme.
pub const SCRIM: u32 = 0x0000_0066;

pub struct DemoRoom {
    pub name: &'static str,
    pub initials: &'static str,
    pub preview: &'static str,
    pub time: &'static str,
    pub color: u32,
}

pub const ROOMS: [DemoRoom; 6] = [
    DemoRoom {
        name: "Laboratorio UI",
        initials: "LU",
        preview: "Una shell originale, senza rete",
        time: "10:46",
        color: 0x609bc2,
    },
    DemoRoom {
        name: "Design desktop",
        initials: "DD",
        preview: "Spazi, colori e leggibilità",
        time: "09:32",
        color: 0xa58ac4,
    },
    DemoRoom {
        name: "Sviluppo Rust",
        initials: "SR",
        preview: "Core separato dalla presentazione",
        time: "Ieri",
        color: 0x6aa68e,
    },
    DemoRoom {
        name: "Idee e appunti",
        initials: "IA",
        preview: "Piccoli dettagli, grandi differenze",
        time: "Ieri",
        color: 0xc99766,
    },
    DemoRoom {
        name: "Percorsi locali",
        initials: "PL",
        preview: "Solo fixture deterministiche",
        time: "Lun",
        color: 0x8a99bc,
    },
    DemoRoom {
        name: "Accessibilità",
        initials: "AC",
        preview: "Un passo alla volta",
        time: "Lun",
        color: 0xb67d8e,
    },
];

/// Colours and measures come from the generated design tokens (matrix-domain, design/tokens.toml): the one source.
const fn from_design(p: matrix_domain::design::Palette) -> DesignTokens {
    let l = matrix_domain::design::LAYOUT;
    DesignTokens {
        width: l.width, height: l.height, sidebar: l.sidebar, header: l.header, bottom_bar: l.bottom_bar,
        surface: p.surface, text: p.text, secondary: p.secondary, placeholder: p.placeholder, accent: p.accent,
        timeline: p.timeline, thread_background: p.thread_background, outgoing: p.outgoing, selected: p.selected, border: p.border, input: p.input,
        disabled: p.disabled, selection: p.selection, mention_row: p.mention_row, error: p.error,
        on_accent: p.on_accent, notice: p.notice, on_notice: p.on_notice, avatar_text: p.avatar_text,
        wallpaper: [p.wallpaper_a, p.wallpaper_b, p.wallpaper_c, p.wallpaper_d],
    }
}

pub const LIGHT: DesignTokens = from_design(matrix_domain::design::THEMES[0].palette);
/// «Giorno»: bright and neutral, stronger text than «Classico».
pub const DAY: DesignTokens = from_design(matrix_domain::design::THEMES[1].palette);
pub const DARK: DesignTokens = from_design(matrix_domain::design::THEMES[2].palette);
/// «Notte»: near-black surfaces for dark rooms.
pub const NIGHT: DesignTokens = from_design(matrix_domain::design::THEMES[3].palette);
