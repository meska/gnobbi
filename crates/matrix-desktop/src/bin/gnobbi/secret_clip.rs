//! Clipboard for a secret: marked sensitive where the OS has a flag (macOS, Windows, Linux), and wiped
//! after `CLIPBOARD_SECONDS` if it still holds the same text. Only a hash of the text is kept.
//! shortcut: the wipe runs from the frame loop, so it waits for a frame if the window is hidden; iOS only copies (no wipe); Android wipes from `MainActivity`.
use std::hash::{Hash, Hasher};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static PENDING: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

fn hash(text: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn copy(ctx: &eframe::egui::Context, text: &str) {
    let mut board = match arboard::Clipboard::new() {
        Ok(b) => b,
        Err(_) => return ctx.copy_text(text.to_owned()),
    };
    let set = board.set();
    #[cfg(target_os = "macos")]
    let set = arboard::SetExtApple::exclude_from_history(set);
    #[cfg(target_os = "windows")]
    let set = arboard::SetExtWindows::exclude_from_history(arboard::SetExtWindows::exclude_from_cloud(set));
    #[cfg(target_os = "linux")]
    let set = arboard::SetExtLinux::exclude_from_history(set);
    if set.text(text.to_owned()).is_err() {
        return ctx.copy_text(text.to_owned());
    }
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now() + Duration::from_secs(matrix_desktop::key_export::CLIPBOARD_SECONDS), hash(text)));
    ctx.request_repaint_after(Duration::from_secs(matrix_desktop::key_export::CLIPBOARD_SECONDS));
}

#[cfg(target_os = "ios")]
pub fn copy(ctx: &eframe::egui::Context, text: &str) {
    ctx.copy_text(text.to_owned());
}

/// egui-winit has no clipboard on Android (`ctx.copy_text` stays inside the app), so it goes to `ClipboardManager` through
/// `MainActivity.copySecret`, flagged sensitive on API 33+. Only the success is logged, never the text.
#[cfg(target_os = "android")]
pub fn copy(_ctx: &eframe::egui::Context, text: &str) {
    use jni::{jni_sig, jni_str};
    let done = crate::pick::call_activity(|env, activity| {
        let text = env.new_string(text)?;
        env.call_method(activity, jni_str!("copySecret"), jni_sig!("(Ljava/lang/String;I)Z"), &[(&text).into(), (matrix_desktop::key_export::CLIPBOARD_SECONDS as i32).into()])?.z()
    });
    if done != Some(true) {
        log::warn!("gnobbi clipboard: copy failed");
    }
}

/// Leaves a wipe that is already due, without touching the real clipboard.
#[cfg(all(test, feature = "calls"))]
pub fn test_arm() {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), 0));
}

#[cfg(all(test, feature = "calls"))]
pub fn test_armed() -> bool {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Every frame: wipes the clipboard once the delay is over and the text is still ours.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn tick(ctx: &eframe::egui::Context) {
    let mut slot = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let Some((due, h)) = *slot else { return };
    if Instant::now() < due {
        ctx.request_repaint_after(due - Instant::now());
        return;
    }
    *slot = None;
    if let Ok(mut board) = arboard::Clipboard::new()
        && board.get_text().is_ok_and(|t| hash(&t) == h)
    {
        let _ = board.clear();
    }
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn tick(_ctx: &eframe::egui::Context) {}

/// Android only: egui-winit keeps `ctx.copy_text` inside the process, so every copy of the frame is also written to
/// `ClipboardManager` (not sensitive; secrets take `copy` above and never emit `CopyText`). The last command wins, as on desktop.
#[cfg(target_os = "android")]
pub fn forward_copies(ctx: &eframe::egui::Context) {
    use jni::{jni_sig, jni_str};
    let last = ctx.output(|o| o.commands.iter().rev().find_map(|c| if let eframe::egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None }));
    let Some(text) = last else { return };
    let done = crate::pick::call_activity(|env, activity| {
        let text = env.new_string(text)?;
        env.call_method(activity, jni_str!("copyText"), jni_sig!("(Ljava/lang/String;)Z"), &[(&text).into()])?.z()
    });
    if done != Some(true) {
        log::warn!("gnobbi clipboard: copy failed");
    }
}

#[cfg(not(target_os = "android"))]
pub fn forward_copies(_ctx: &eframe::egui::Context) {}
