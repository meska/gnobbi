//! Environment-driven test hooks (GNOBBI_EGUI_*, GNOBBI_DEBUG_*): live only in debug builds or with the `test-hooks` feature.
//! Release builds always see them as unset, so the environment cannot trigger auto-login, screenshots or forced views.

#[cfg(any(debug_assertions, feature = "test-hooks"))]
pub fn var(name: &str) -> Result<String, std::env::VarError> { std::env::var(name) }
#[cfg(not(any(debug_assertions, feature = "test-hooks")))]
pub fn var(_: &str) -> Result<String, std::env::VarError> { Err(std::env::VarError::NotPresent) }

#[cfg(any(debug_assertions, feature = "test-hooks"))]
pub fn var_os(name: &str) -> Option<std::ffi::OsString> { std::env::var_os(name) }
#[cfg(not(any(debug_assertions, feature = "test-hooks")))]
pub fn var_os(_: &str) -> Option<std::ffi::OsString> { None }

/// Diagnostic trace of the long-press menu (debug/test-hooks builds, env `GNOBBI_EGUI_MENU_TRACE` set): one stderr line per gesture/popup step, technical ids only, never message content.
/// shortcut: stderr in hook builds; a release build keeps nothing, upgrade to a ring buffer in the diagnostics log when a device report needs it.
#[macro_export]
macro_rules! menu_trace {
    ($($arg:tt)*) => {
        if $crate::hooks::menu_trace_on() { eprintln!("menu-trace t={:.3} {}", $crate::hooks::menu_trace_clock(), format_args!($($arg)*)); }
    };
}

pub fn menu_trace_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| var_os("GNOBBI_EGUI_MENU_TRACE").is_some())
}

pub fn menu_trace_clock() -> f64 {
    static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    T0.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}
