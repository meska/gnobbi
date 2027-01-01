//! File pickers: NSOpenPanel / xdg portal / Windows dialog through rfd; on iOS UIDocumentPicker and PHPicker
//! (several files: `ios.rs`; one: robius-file-picker), plus the share sheet; on Android the system pickers through
//! `MainActivity.pickFiles`. The iOS pickers answer later, so the API is
//! `start` (on the click) + `done` (every frame): on desktop rfd's async dialog runs beside the frame (a blocking
//! one nests a modal loop inside the winit callback, and AppKit events re-entering it abort the process).
use matrix_desktop::i18n;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The last answer, keyed by the title of the button that asked (one dialog at a time).
static DONE: Mutex<Option<(String, PathBuf)>> = Mutex::new(None);

fn store(title: &str, path: Option<PathBuf>) {
    *DONE.lock().unwrap_or_else(|e| e.into_inner()) = path.map(|p| (title.to_owned(), p));
}

/// Several files at once (desktop multi-select), keyed like `DONE`.
type Many = Option<(String, Vec<PathBuf>)>;
#[cfg(not(test))]
static MANY: Mutex<Many> = Mutex::new(None);
// Per thread in tests: every composer frame polls `done_many`, so a global slot is taken by whichever parallel test frames first.
#[cfg(test)]
thread_local!(static MANY: std::cell::RefCell<Many> = const { std::cell::RefCell::new(None) });

fn with_many<R>(f: impl FnOnce(&mut Many) -> R) -> R {
    #[cfg(not(test))]
    { f(&mut MANY.lock().unwrap_or_else(|e| e.into_inner())) }
    #[cfg(test)]
    { MANY.with_borrow_mut(f) }
}

/// The files chosen for the dialog titled `title`, once; empty while open, closed or taken. A single-file picker
/// answers through `done`, which this also reads.
pub fn done_many(title: &str) -> Vec<PathBuf> {
    if let Some(files) = with_many(|slot| if slot.as_ref().is_some_and(|(t, _)| t == title) { slot.take().map(|(_, p)| p) } else { None }) {
        return files;
    }
    done(title).into_iter().collect()
}

/// Extensions the «Photo or video» entry offers.
const MEDIA: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "avif", "heic", "mp4", "mov", "m4v", "webm", "mkv"];

/// What «Add GIF» offers: one file, without the containers a video GIF cannot be (`clip::is_clip`).
#[cfg(not(any(target_os = "ios", target_os = "android")))]
const GIF_MEDIA: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "avif", "heic", "mp4", "mov", "m4v"];

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn start_gif(ctx: &eframe::egui::Context, title: &str) {
    if cfg!(test) { return; }
    let dialog = rfd::AsyncFileDialog::new().set_title(title).add_filter(i18n::t("Photo or video"), GIF_MEDIA);
    let title = title.to_owned();
    run(ctx, dialog.pick_file(), move |path| store(&title, path));
}

#[cfg(target_os = "ios")]
pub fn start_gif(ctx: &eframe::egui::Context, title: &str) {
    purge_temp(); // the previous pick has been read by now
    let (ctx, t) = (ctx.clone(), title.to_owned());
    ios::pick_many(true, 1, move |files| {
        answer(&t, false, files);
        ctx.request_repaint();
    });
}

#[cfg(target_os = "android")]
pub fn start_gif(ctx: &eframe::egui::Context, title: &str) {
    ask_android(ctx, title, 1, false);
}

/// Pickers for the attach menu: any number of files, or only pictures and videos.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn start_many(ctx: &eframe::egui::Context, title: &str, media_only: bool) {
    if cfg!(test) { return; } // a test click on the paperclip must not open a real dialog
    let mut dialog = rfd::AsyncFileDialog::new().set_title(title);
    if media_only {
        dialog = dialog.add_filter(i18n::t("Photo or video"), MEDIA);
    }
    let (ctx, title, pick) = (ctx.clone(), title.to_owned(), dialog.pick_files());
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("tokio runtime");
        let files = rt.block_on(pick).unwrap_or_default().into_iter().map(|h| h.path().to_path_buf()).collect();
        with_many(|slot| *slot = Some((title, files)));
        ctx.request_repaint();
    });
}

/// iOS: PHPicker for pictures and videos, UIDocumentPicker otherwise, both with a multiple selection.
#[cfg(target_os = "ios")]
pub fn start_many(ctx: &eframe::egui::Context, title: &str, media_only: bool) {
    purge_temp(); // the previous pick has been read by now
    let (ctx, t) = (ctx.clone(), title.to_owned());
    ios::pick_many(media_only, 0, move |files| {
        answer(&t, true, files);
        ctx.request_repaint();
    });
}

/// Android: the system photo picker (documents picker where it does not exist) or the documents picker, several files.
#[cfg(target_os = "android")]
pub fn start_many(ctx: &eframe::egui::Context, title: &str, media_only: bool) {
    ask_android(ctx, title, u8::from(media_only), true);
}

/// The gallery grid's chosen items (`gallery` ids) as files, answered like a picker's: through `done_many`. The preview takes
/// up to 10, one more is exported so that it can say so.
#[cfg(target_os = "ios")]
pub fn start_assets(ctx: &eframe::egui::Context, title: &str, ids: Vec<String>) {
    purge_temp();
    let (ctx, t) = (ctx.clone(), title.to_owned());
    crate::gallery::export(ids, move |files| {
        answer(&t, true, files);
        ctx.request_repaint();
    });
}

/// Runs `f` with the activity on a JNI-attached thread; None when there is no activity or the call failed.
#[cfg(target_os = "android")]
pub(crate) fn call_activity<T>(f: impl FnOnce(&mut jni::Env, &jni::objects::JObject) -> Result<T, jni::errors::Error>) -> Option<T> {
    use jni::objects::JObject;
    let (Ok(vm_ctx), Some(app)) = (std::panic::catch_unwind(ndk_context::android_context), crate::ANDROID_APP.get()) else { return None };
    // SAFETY: as in mobile::set_bar_icons.
    let vm = unsafe { jni::JavaVM::from_raw(vm_ctx.vm().cast()) };
    let res = vm.attach_current_thread(|env| {
        // SAFETY: the activity is a global ref owned by android-activity; JObject has no Drop and is not kept.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        f(env, &activity)
    });
    res.map_err(|_| log::warn!("gnobbi: Android activity call failed")).ok()
}

/// Desktop has no gallery grid; the tests answer with the ids as paths.
#[cfg(not(target_os = "ios"))]
pub fn start_assets(_: &eframe::egui::Context, #[allow(unused)] title: &str, #[allow(unused)] ids: Vec<String>) {
    #[cfg(test)]
    answer(title, true, ids.into_iter().map(PathBuf::from).collect());
}

#[cfg(target_os = "ios")]
pub(crate) mod ios;

/// A finished dialog's files go to the slot its caller reads: `done_many` for a multiple selection, `done` (the first file) otherwise.
#[cfg(any(target_os = "ios", target_os = "android", test))]
fn answer(title: &str, many: bool, files: Vec<PathBuf>) {
    if many {
        with_many(|slot| *slot = Some((title.to_owned(), files)));
    } else {
        store(title, files.into_iter().next());
    }
}

/// The server's upload limit (50 MB until known): Android copies a picked file only up to it, the preview rejects the rest.
pub static UPLOAD_LIMIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(50 << 20);

/// The dialog open on Android: its title, the context to wake and whether it takes several files.
#[cfg(target_os = "android")]
static ASKED: Mutex<Option<(String, eframe::egui::Context, bool)>> = Mutex::new(None);

/// `mode`: 0 any file, 1 photo or video, 2 picture. The answer comes from `Native.onPicked` (`nativeOnPicked`), a file per picked item.
#[cfg(target_os = "android")]
fn ask_android(ctx: &eframe::egui::Context, title: &str, mode: u8, many: bool) {
    ask_android_up_to(ctx, title, mode, many, UPLOAD_LIMIT.load(std::sync::atomic::Ordering::Relaxed));
}

#[cfg(target_os = "android")]
fn ask_android_up_to(ctx: &eframe::egui::Context, title: &str, mode: u8, many: bool, limit: u64) {
    use jni::{jni_sig, jni_str, objects::JObject};
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some((title.to_owned(), ctx.clone(), many));
    let limit = limit as i64;
    let (Ok(vm_ctx), Some(app)) = (std::panic::catch_unwind(ndk_context::android_context), crate::ANDROID_APP.get()) else { return android_done(Vec::new()) };
    // SAFETY: as in mobile::set_bar_icons.
    let vm = unsafe { jni::JavaVM::from_raw(vm_ctx.vm().cast()) };
    let res = vm.attach_current_thread(|env| -> Result<bool, jni::errors::Error> {
        // SAFETY: the activity is a global ref owned by android-activity; JObject has no Drop and is not kept.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        env.call_method(&activity, jni_str!("pickFiles"), jni_sig!("(IZJ)Z"), &[(mode as i32).into(), many.into(), limit.into()])?.z()
    });
    if !matches!(res, Ok(true)) {
        log::warn!("gnobbi pick: {res:?}");
        android_done(Vec::new());
    }
}

/// `MainActivity.requestMic`: true when RECORD_AUDIO is already granted; otherwise the system prompt is raised and the answer
/// comes from `Native.onMicPermission`. A failed JNI call counts as granted so that the recorder reports its own error.
#[cfg(target_os = "android")]
pub fn mic_allowed() -> bool {
    use jni::{jni_sig, jni_str, objects::JObject};
    let (Ok(vm_ctx), Some(app)) = (std::panic::catch_unwind(ndk_context::android_context), crate::ANDROID_APP.get()) else { return true };
    // SAFETY: as in ask_android.
    let vm = unsafe { jni::JavaVM::from_raw(vm_ctx.vm().cast()) };
    let res = vm.attach_current_thread(|env| -> Result<bool, jni::errors::Error> {
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        env.call_method(&activity, jni_str!("requestMic"), jni_sig!("()Z"), &[])?.z()
    });
    res.unwrap_or_else(|e| { log::warn!("gnobbi mic: {e:?}"); true })
}

/// The picked files (empty: closed, or no picker) for the dialog that asked.
#[cfg(target_os = "android")]
fn android_done(files: Vec<PathBuf>) {
    let Some((title, ctx, many)) = ASKED.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    answer(&title, many, files);
    ctx.request_repaint();
}

/// JNI entry of `net.meskatech.gnobbi.Native` (see `MainActivity.onActivityResult`): the app's copies of the picked files, one path per line.
#[cfg(target_os = "android")]
mod jni_entry {
    use jni::{errors::LogErrorAndDefault, objects::{JClass, JString}, EnvUnowned};

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnPicked<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, paths: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            super::android_done(paths.try_to_string(env)?.lines().filter(|p| !p.is_empty()).map(Into::into).collect());
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }
}

/// One file that is not an upload: Android copies it up to `limit` instead of the server's limit.
pub fn start_up_to(ctx: &eframe::egui::Context, title: &str, #[allow(unused)] limit: u64) {
    if cfg!(test) { return; }
    #[cfg(target_os = "android")]
    ask_android_up_to(ctx, title, 0, false, limit);
    #[cfg(not(target_os = "android"))]
    start(ctx, title, false);
}

/// The file chosen for the dialog titled `title`, once; None while open, closed or taken.
pub fn done(title: &str) -> Option<PathBuf> {
    let mut slot = DONE.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|(t, _)| t == title) { slot.take().map(|(_, p)| p) } else { None }
}

/// Runs an rfd dialog future off the frame and files its answer. The future is created by the caller on the
/// main thread (macOS opens the sheet right there); the sheet blocks the window, so one dialog at a time.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn run(ctx: &eframe::egui::Context, dialog: impl std::future::Future<Output = Option<rfd::FileHandle>> + Send + 'static, answer: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().build().expect("tokio runtime");
        answer(rt.block_on(dialog).map(|h| h.path().to_path_buf()));
        ctx.request_repaint();
    });
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn start(ctx: &eframe::egui::Context, title: &str, images_only: bool) {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(title);
    if images_only {
        dialog = dialog.add_filter(i18n::t("Images"), &["png", "jpg", "jpeg", "gif", "webp"]);
    }
    let title = title.to_owned();
    run(ctx, dialog.pick_file(), move |path| store(&title, path));
}

/// Android: one file, from the photo picker for pictures, from the documents picker otherwise.
#[cfg(target_os = "android")]
pub fn start(ctx: &eframe::egui::Context, title: &str, images_only: bool) {
    ask_android(ctx, title, if images_only { 2 } else { 0 }, false);
}

/// Android: `MainActivity.saveFile` opens `ACTION_CREATE_DOCUMENT`; the answer is a `/proc/self/fd/N` path onto the chosen document
/// (the app cannot write a `content://` URI with std::fs), through `Native.onPicked` like the pickers.
#[cfg(target_os = "android")]
pub fn save_start(ctx: &eframe::egui::Context, key: &str, name: &str) {
    use jni::{jni_sig, jni_str};
    *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = Some((key.to_owned(), ctx.clone(), false));
    let res = call_activity(|env, activity| {
        let name = env.new_string(name)?;
        env.call_method(activity, jni_str!("saveFile"), jni_sig!("(Ljava/lang/String;)Z"), &[(&name).into()])?.z()
    });
    if !matches!(res, Some(true)) { android_done(vec![PathBuf::from("/proc/self/fd/-1")]); }
}

/// Photos from the library (PHPicker) for images, any file (UIDocumentPicker) otherwise.
#[cfg(target_os = "ios")]
pub fn start(ctx: &eframe::egui::Context, title: &str, images_only: bool) {
    purge_temp(); // the previous pick has been read by now
    let (ctx, t) = (ctx.clone(), title.to_owned());
    let done = move |r: robius_file_picker::Result<Option<robius_file_picker::PickedFile>>| {
        store(&t, r.ok().flatten().and_then(|f| f.into_path()));
        ctx.request_repaint();
    };
    let dialog = robius_file_picker::FileDialog::new().set_title(title);
    let _ = if images_only { dialog.pick_image(done) } else { dialog.pick_file(done) };
}

/// iOS: picked copies (robius `into_path` drops their cleanup) and shared files stay in tmp until iOS purges it;
/// delete them at the next pick/save and at launch. The share sheet also empties the share folder when it closes.
#[cfg(target_os = "ios")]
pub fn purge_temp() {
    purge_in(&std::env::temp_dir());
}

/// Removes from `tmp` the share folder and the picker copies.
#[cfg(any(target_os = "ios", test))]
pub fn purge_in(tmp: &Path) {
    let Ok(entries) = std::fs::read_dir(tmp) else { return };
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name == SHARE_DIR || name.starts_with("robius-file-picker-") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Deletes `file` if it is a picker's copy (iOS temp folder, Android cache), never a file of the user's: for a caller that
/// has read it into memory.
pub fn discard(file: &Path) {
    let ours = file.starts_with(std::env::temp_dir()) && file.components().any(|c| c.as_os_str().to_string_lossy().starts_with("robius-file-picker-"));
    if ours || (cfg!(target_os = "android") && file.components().any(|c| c.as_os_str() == "picked")) {
        let _ = std::fs::remove_file(file);
    }
}

const SHARE_DIR: &str = "gnobbi-share";

/// Where files wait for the share sheet: nothing in it outlives the sheet (decrypted attachments land here).
pub fn share_root() -> PathBuf {
    std::env::temp_dir().join(SHARE_DIR)
}

/// Removes what one share left: its file, and its own folder when it has one (`stage_share`); the rest of `root` stays,
/// it may be a save still being written (the whole folder is emptied at launch and by the next pick).
#[cfg(any(target_os = "ios", test))]
pub fn clear_share(root: &Path, path: &Path) {
    let _ = std::fs::remove_file(path);
    if let Some(dir) = path.parent().filter(|d| *d != root && d.starts_with(root)) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Puts `src` under its original name (cleaned) in a new folder of its own under `root`; the path to hand to the share sheet.
/// A hard link when possible (no second plaintext copy), else a copy.
#[cfg(any(target_os = "ios", test))]
pub fn stage_share(root: &Path, src: &Path, name: &str) -> std::io::Result<PathBuf> {
    stage_share_with(root, src, name, |s, d| std::fs::hard_link(s, d))
}

/// A real extension: letters or digits with at least one letter («v1.2» and «file.» have none).
#[cfg(any(target_os = "ios", test))]
fn has_extension(name: &str) -> bool {
    Path::new(name).extension().and_then(|e| e.to_str()).is_some_and(|e| e.chars().all(|c| c.is_ascii_alphanumeric()) && e.chars().any(|c| c.is_ascii_alphabetic()))
}

#[cfg(any(target_os = "ios", test))]
fn stage_share_with(root: &Path, src: &Path, name: &str, link: impl Fn(&Path, &Path) -> std::io::Result<()>) -> std::io::Result<PathBuf> {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = root.join(format!("{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::create_dir_all(&dir)?;
    let mut name = safe_name(name);
    // The sender's name may lack one; the source has the extension its type gave it.
    if let (false, Some(ext)) = (has_extension(&name), src.extension()) {
        name.truncate(name.trim_end_matches('.').len());
        name.push('.');
        name.push_str(&ext.to_string_lossy());
    }
    let dest = dir.join(name);
    if link(src, &dest).is_err() {
        if let Err(e) = std::fs::copy(src, &dest) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    }
    Ok(with_extension(&dest))
}

/// Key export keeps its existing picker and answer slot.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn save_start(ctx: &eframe::egui::Context, key: &str, name: &str) {
    let key = key.to_owned();
    let dialog = rfd::AsyncFileDialog::new().set_title(i18n::t("Save as")).set_file_name(name);
    run(ctx, dialog.save_file(), move |path| store(&key, path));
}

/// The answer belongs to this request, not the current room, viewer item or a translated button label.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn attachment_save(ctx: &eframe::egui::Context, server: &str, room: &str, room_id: &str, name: &str) -> std::sync::mpsc::Receiver<Option<PathBuf>> {
    let (send, receive) = std::sync::mpsc::channel();
    #[cfg(test)]
    let downloads = {
        let Some(dir) = ctx.data(|d| d.get_temp::<PathBuf>(eframe::egui::Id::new("test-downloads"))) else { return receive };
        Some(dir)
    };
    #[cfg(not(test))]
    let downloads = system_download_dir();
    let (dir, name) = save_suggestion(downloads.as_deref(), server, room, room_id, name);
    #[cfg(test)]
    ctx.data_mut(|d| d.insert_temp(eframe::egui::Id::new("test-save-proposal"), (dir, name, send)));
    #[cfg(not(test))]
    {
        let mut dialog = rfd::AsyncFileDialog::new().set_title(i18n::t("Save as")).set_file_name(name);
        if let Some(dir) = dir { dialog = dialog.set_directory(dir); }
        run(ctx, dialog.save_file(), move |path| { let _ = send.send(path); });
    }
    receive
}

#[cfg(target_os = "ios")]
pub fn save_start(_ctx: &eframe::egui::Context, key: &str, name: &str) {
    let path = save_dir().join(safe_name(name));
    let _ = std::fs::remove_file(&path);
    store(key, Some(path));
}

#[cfg(target_os = "ios")]
pub fn save_dir() -> PathBuf {
    purge_temp();
    let dir = share_root();
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[cfg(target_os = "android")]
pub fn save_dir() -> PathBuf {
    Path::new(&std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default()).join("Downloads")
}

#[cfg(target_os = "macos")]
fn system_download_dir() -> Option<PathBuf> {
    use objc2_foundation::{NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask};
    NSFileManager::defaultManager()
        .URLsForDirectory_inDomains(NSSearchPathDirectory::DownloadsDirectory, NSSearchPathDomainMask::UserDomainMask)
        .firstObject()?.to_file_path()
}

#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "android")))]
fn system_download_dir() -> Option<PathBuf> { dirs::download_dir() }

#[cfg(any(test, not(any(target_os = "ios", target_os = "android"))))]
fn portable_part(s: &str) -> Option<String> {
    let c: String = s.chars().filter(|&c| !name_format_char(c)).map(|c| {
        if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }
    }).collect();
    let c = c.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if c.is_empty() { return None; }
    let mut name = short_name(c);
    let end = name.trim_end_matches(['.', ' ']).len();
    name.truncate(end);
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
    let numbered = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(numbered, Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
    {
        name.insert(0, '_');
    }
    Some(name)
}

/// `<downloads>/Gnobbi/<server>/<room>`, with portable folder names on every platform.
#[cfg(any(test, not(any(target_os = "ios", target_os = "android"))))]
fn room_dir(downloads: &Path, server: &str, room: &str, room_id: &str) -> PathBuf {
    let local_id = room_id.strip_prefix('!').unwrap_or(room_id).split(':').next().unwrap_or_default();
    let server = portable_part(server).unwrap_or_else(|| "server".into());
    let room = portable_part(room).or_else(|| portable_part(local_id)).unwrap_or_else(|| "room".into());
    downloads.join("Gnobbi").join(server).join(room)
}

/// Prepare only directories, stopping at the first unavailable component. Don't follow links below Downloads.
#[cfg(any(test, not(any(target_os = "ios", target_os = "android"))))]
fn save_suggestion(downloads: Option<&Path>, server: &str, room: &str, room_id: &str, name: &str) -> (Option<PathBuf>, String) {
    let base = portable_part(&safe_name(name)).unwrap_or_else(|| "file".into());
    let Some(downloads) = downloads.filter(|d| std::fs::create_dir_all(d).is_ok()) else { return (None, base) };
    let preferred = room_dir(downloads, server, room, room_id);
    let mut dir = downloads.to_owned();
    for part in preferred.strip_prefix(downloads).expect("room folder under Downloads").components() {
        let next = dir.join(part);
        if std::fs::create_dir(&next).is_err() && !next.symlink_metadata().is_ok_and(|m| m.is_dir()) { break; }
        dir = next;
    }
    let mut name = base.clone();
    for n in 2.. {
        if dir.join(&name).symlink_metadata().is_err() { break; }
        name = format!("{n}-{base}");
    }
    (Some(dir), name)
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn unused_name(dir: &Path, name: &str) -> PathBuf {
    let base = safe_name(name);
    let mut path = dir.join(&base);
    for n in 2.. {
        if !path.exists() { break; }
        path = dir.join(format!("{n}-{base}"));
    }
    path
}

/// Longest file name offered, in bytes (APFS and most filesystems cap a component at 255).
const MAX_NAME: usize = 120;

/// Only the last component of what the sender wrote, never a path; no control characters, never empty or hidden,
/// at most `MAX_NAME` bytes with the extension kept, cut on a character boundary.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).find(|c| !c.trim().is_empty()).unwrap_or("");
    let clean: String = last.chars().filter(|&c| !c.is_control() && !name_format_char(c)).collect();
    let base = clean.trim().trim_start_matches(|c: char| c == '.' || c.is_whitespace());
    if base.is_empty() { return "file".to_owned(); }
    short_name(base)
}

// Format characters that disguise a name (not U+200D: emoji).
fn name_format_char(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200C}' | '\u{200E}'..='\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}' | '\u{FEFF}')
}

fn short_name(base: &str) -> String {
    if base.len() <= MAX_NAME { return base.to_owned(); }
    // shortcut: an "extension" is what follows the last dot when it is short; upgrade if odd names matter.
    let (stem, ext) = match base.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.len() <= 16 => (s, &base[s.len()..]),
        _ => (base, ""),
    };
    let mut end = MAX_NAME - ext.len();
    while !stem.is_char_boundary(end) { end -= 1; }
    format!("{}{ext}", stem[..end].trim_end())
}

/// Seconds UIKit gets to show a sheet before it counts as failed (its completion block never runs if it is not presented).
const PRESENT_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// One share sheet per owner (`who`: «save», «video», …): each owner takes only its own answer.
struct Sheet { who: &'static str, since: std::time::Instant, presented: bool, outcome: Option<Option<bool>> }

/// The open sheets. The outcome is None while open, then Some(Some(true)) an action finished, Some(Some(false)) it failed, Some(None) cancelled.
#[derive(Default)]
struct Sheets(Vec<Sheet>);

impl Sheets {
    fn open(&mut self, who: &'static str, now: std::time::Instant) {
        self.0.retain(|s| s.who != who);
        self.0.push(Sheet { who, since: now, presented: false, outcome: None });
    }
    #[cfg(any(target_os = "ios", test))]
    fn presented(&mut self, who: &'static str) {
        if let Some(s) = self.0.iter_mut().find(|s| s.who == who) { s.presented = true; }
    }
    #[cfg(any(target_os = "ios", test))]
    fn finish(&mut self, who: &'static str, outcome: Option<bool>) {
        if let Some(s) = self.0.iter_mut().find(|s| s.who == who) { s.outcome = Some(outcome); }
    }
    /// The answer of `who`'s sheet, once; a sheet UIKit never presented fails after `PRESENT_WAIT`.
    fn take(&mut self, who: &'static str, now: std::time::Instant) -> Option<Option<bool>> {
        let i = self.0.iter().position(|s| s.who == who)?;
        let s = &self.0[i];
        let out = s.outcome.or_else(|| (!s.presented && now.duration_since(s.since) > PRESENT_WAIT).then_some(Some(false)))?;
        self.0.remove(i);
        Some(out)
    }
}

static SHEETS: Mutex<Sheets> = Mutex::new(Sheets(Vec::new()));

fn sheets() -> std::sync::MutexGuard<'static, Sheets> { SHEETS.lock().unwrap_or_else(|e| e.into_inner()) }

/// The outcome of `who`'s share sheet, once it is closed.
pub fn shared(who: &'static str) -> Option<Option<bool>> {
    sheets().take(who, std::time::Instant::now())
}

/// Opens the share sheet (save to Files, AirDrop, other apps) for a finished file; `shared(who)` tells how it went.
#[cfg(target_os = "ios")]
pub fn share(path: &Path, who: &'static str) {
    use block2::RcBlock;
    use objc2::{MainThreadMarker, MainThreadOnly, rc::Retained, runtime::{AnyObject, Bool}};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSArray, NSError, NSString, NSURL};
    use objc2_ui_kit::{UIActivityType, UIActivityViewController, UIApplication, UIDevice, UIUserInterfaceIdiom};
    sheets().open(who, std::time::Instant::now());
    let failed = || {
        clear_share(&share_root(), path);
        sheets().finish(who, Some(false));
    };
    let Some(mtm) = MainThreadMarker::new() else { return failed() };
    let Some(root) = UIApplication::sharedApplication(mtm).keyWindow().and_then(|w| w.rootViewController()) else { return failed() };
    let mut top = root;
    while let Some(next) = top.presentedViewController() { top = next; }
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let items: Retained<NSArray<AnyObject>> = NSArray::from_retained_slice(&[Retained::into_super(Retained::into_super(url))]);
    let sheet = unsafe { UIActivityViewController::initWithActivityItems_applicationActivities(UIActivityViewController::alloc(mtm), &items, None) };
    let shared_path = path.to_owned();
    // If UIKit never presents the sheet this block is never called: `shared` fails it after `PRESENT_WAIT`; the copy stays until the next pick or launch.
    let done = RcBlock::new(move |_: *mut UIActivityType, completed: Bool, _: *mut NSArray, error: *mut NSError| {
        // Completed, cancelled or failed: the staged copy goes (it may be a decrypted attachment); the session then drops the source.
        clear_share(&share_root(), &shared_path);
        sheets().finish(who, if !error.is_null() { Some(false) } else { completed.as_bool().then_some(true) });
    });
    unsafe { sheet.setCompletionWithItemsHandler(&*done as *const _ as *mut _) };
    // Only the iPad shows the sheet as a popover (and traps without an anchor); on the iPhone an anchor displaces the standard bottom sheet.
    if UIDevice::currentDevice(mtm).userInterfaceIdiom() == UIUserInterfaceIdiom::Pad
        && let (Some(pop), Some(view)) = (sheet.popoverPresentationController(), top.view())
    {
        let b = view.bounds();
        pop.setSourceView(Some(&view));
        pop.setSourceRect(CGRect::new(CGPoint::new(b.size.width / 2., b.size.height / 2.), CGSize::new(0., 0.)));
    }
    let shown = RcBlock::new(move || sheets().presented(who));
    top.presentViewController_animated_completion(&sheet, true, Some(&*shown));
}

#[cfg(not(target_os = "ios"))]
pub fn share(_path: &Path, _who: &'static str) {}

#[cfg(target_os = "ios")]
mod preview_ios {
    use std::{cell::RefCell, path::PathBuf};
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::ProtocolObject};
    use objc2_foundation::{NSObject, NSObjectProtocol};
    use objc2_ui_kit::{UIDocumentInteractionController, UIDocumentInteractionControllerDelegate, UIViewController};

    struct Ivars { path: PathBuf, who: &'static str }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Ivars]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UIDocumentInteractionControllerDelegate for Delegate {
            #[unsafe(method(documentInteractionControllerViewControllerForPreview:))]
            #[allow(non_snake_case)]
            fn documentInteractionControllerViewControllerForPreview(&self, _: &UIDocumentInteractionController) -> *mut UIViewController {
                top_controller(MainThreadMarker::from(self)).map_or(std::ptr::null_mut(), Retained::autorelease_return)
            }

            #[unsafe(method(documentInteractionControllerDidEndPreview:))]
            #[allow(non_snake_case)]
            fn documentInteractionControllerDidEndPreview(&self, _: &UIDocumentInteractionController) {
                // Closed: the staged copy goes (it may be a decrypted attachment); the session then drops the source.
                super::clear_share(&super::share_root(), &self.ivars().path);
                super::sheets().finish(self.ivars().who, Some(true));
                LIVE.with(|l| l.borrow_mut().take());
            }
        }
    );

    thread_local! { static LIVE: RefCell<Option<(Retained<UIDocumentInteractionController>, Retained<Delegate>)>> = const { RefCell::new(None) }; }

    fn top_controller(mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
        let mut top = objc2_ui_kit::UIApplication::sharedApplication(mtm).keyWindow().and_then(|w| w.rootViewController())?;
        while let Some(next) = top.presentedViewController() { top = next; }
        Some(top)
    }

    /// QuickLook preview of `path` over the app; false when UIKit has nothing to show it with (then nothing is shared instead).
    pub fn show(path: &std::path::Path, who: &'static str) -> bool {
        super::sheets().open(who, std::time::Instant::now());
        let fail = || { super::sheets().finish(who, Some(false)); super::clear_share(&super::share_root(), path); false };
        let Some(mtm) = MainThreadMarker::new() else { return fail() };
        if top_controller(mtm).is_none() { return fail(); }
        let url = objc2_foundation::NSURL::fileURLWithPath(&objc2_foundation::NSString::from_str(&path.to_string_lossy()));
        let delegate: Retained<Delegate> = unsafe { msg_send![super(Delegate::alloc(mtm).set_ivars(Ivars { path: path.to_owned(), who })), init] };
        let controller = UIDocumentInteractionController::interactionControllerWithURL(&url, mtm);
        controller.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        if !controller.presentPreviewAnimated(true) { return fail(); }
        super::sheets().presented(who);
        LIVE.with(|l| *l.borrow_mut() = Some((controller, delegate)));
        true
    }
}

/// Previews a finished file in the system's viewer (QuickLook); `shared(who)` answers once it is closed.
#[cfg(target_os = "ios")]
pub fn preview(path: &Path, who: &'static str) -> bool { preview_ios::show(path, who) }

/// Android: the system chooser for `ACTION_SEND` on a file of the app's private folder, through `MainActivity.shareFile`
/// (a FileProvider URI named `name`, read access granted to the chosen app only). True when the call went through.
#[cfg(target_os = "android")]
pub fn share_android(path: &Path, name: &str) -> bool { file_intent_android(true, path, name) }

/// Android: the viewer app for the file's type (`ACTION_VIEW`, same URI as the share), through `MainActivity.viewFile`.
/// False when the call failed or no app opens that type.
#[cfg(target_os = "android")]
pub fn view_android(path: &Path, name: &str) -> bool { file_intent_android(false, path, name) }

#[cfg(target_os = "android")]
fn file_intent_android(share: bool, path: &Path, name: &str) -> bool {
    use jni::{jni_sig, jni_str, objects::JObject};
    let (Ok(ctx), Some(app)) = (std::panic::catch_unwind(ndk_context::android_context), crate::ANDROID_APP.get()) else { return false };
    // SAFETY: as in mobile::set_bar_icons.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) };
    let res = vm.attach_current_thread(|env| -> Result<bool, jni::errors::Error> {
        // SAFETY: the activity is a global ref owned by android-activity; JObject has no Drop and is not kept.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let file = env.new_string(path.to_string_lossy())?;
        let shown = env.new_string(name)?;
        env.call_method(&activity, if share { jni_str!("shareFile") } else { jni_str!("viewFile") }, jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Z"), &[(&file).into(), (&shown).into()])?.z()
    });
    if let Err(e) = &res {
        log::warn!("gnobbi {}: {e:?}", if share { "share" } else { "view" });
    }
    res.unwrap_or(false)
}

/// The file extension the content says it has, for a saved file whose name lacks one (stickers arrive named «Image»).
pub fn extension_of(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("jpg"),
        [b'G', b'I', b'F', b'8', ..] => Some("gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        _ => None,
    }
}

/// Gives a saved extensionless file the extension of its content; returns the path to share.
pub fn with_extension(path: &Path) -> PathBuf {
    if path.extension().is_some() { return path.to_owned(); }
    let mut head = [0u8; 12];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).unwrap_or(0);
    let Some(ext) = extension_of(&head[..n]) else { return path.to_owned() };
    let renamed = path.with_extension(ext);
    if std::fs::rename(path, &renamed).is_ok() { renamed } else { path.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_goes_to_the_button_that_asked_and_only_once() {
        store("Allega un file", Some("/tmp/a.png".into()));
        assert_eq!(done("Foto della stanza"), None, "another button must not take it");
        assert_eq!(done("Allega un file"), Some("/tmp/a.png".into()));
        assert_eq!(done("Allega un file"), None, "taken once");
        store("Allega un file", None); // dialog closed
        assert_eq!(done("Allega un file"), None);
        // Same test: it is the only one that writes or takes the DONE slot.
        answer("Image", false, vec!["/tmp/a.png".into(), "/tmp/b.png".into()]);
        assert_eq!(done("Image"), Some("/tmp/a.png".into()), "a single pick takes the first");
    }

    #[test]
    fn a_multiple_answer_keeps_the_order_and_goes_to_done_many_once() {
        answer("Photo or video", true, vec!["/tmp/1.jpg".into(), "/tmp/2.jpg".into(), "/tmp/3.mp4".into()]);
        assert!(done_many("Attach a file").is_empty(), "another button must not take it");
        assert_eq!(done_many("Photo or video"), ["/tmp/1.jpg", "/tmp/2.jpg", "/tmp/3.mp4"].map(PathBuf::from));
        assert!(done_many("Photo or video").is_empty(), "taken once");
        answer("Photo or video", true, Vec::new()); // closed without a choice
        assert!(done_many("Photo or video").is_empty());
    }

    #[test]
    fn room_dir_is_gnobbi_server_room_with_invalid_characters_replaced() {
        use std::path::Component::Normal;

        let downloads = Path::new("Downloads");
        let root = downloads.join("Gnobbi");
        for (server, room, expected_server, expected_room) in [
            ("example.org", "Team", "example.org", "Team"),
            ("a:8448", "../a/b\\c\n", "a_8448", "_a_b_c_"),
            ("example.org", "../../etc", "example.org", "_.._etc"),
            ("example.org", "CON", "example.org", "_CON"),
            ("example.org", "NUL.txt", "example.org", "_NUL.txt"),
            ("example.org", "What?", "example.org", "What_"),
            ("example.org", "a*b\"<>|", "example.org", "a_b____"),
            ("example.org", "Team.  .", "example.org", "Team"),
            ("example.org", "Squadra 👩‍💻", "example.org", "Squadra 👩‍💻"),
            ("pRn", "cOm9.tar.gz", "_pRn", "_cOm9.tar.gz"),
            ("AUX", "lpt1 .txt", "_AUX", "_lpt1 .txt"),
            ("example.org", "LPT²", "example.org", "_LPT²"),
            ("example.org", "COM0", "example.org", "COM0"),
        ] {
            let path = room_dir(downloads, server, room, "!opaque");
            assert_eq!(path, root.join(expected_server).join(expected_room), "{room:?}");
            assert!(matches!(path.strip_prefix(&root).unwrap().components().collect::<Vec<_>>().as_slice(), [Normal(_), Normal(_)]));
        }
        assert_ne!(room_dir(downloads, "a.test", "Team", "!id"), room_dir(downloads, "b.test", "Team", "!id"));
    }

    #[test]
    fn unnamed_rooms_use_their_cleaned_local_id() {
        let downloads = Path::new("Downloads");
        for (room, id, leaf) in [("", "!alpha:test", "alpha"), ("...  .", "!be?ta", "be_ta"), ("\u{200B}..", "!NUL.txt:test", "_NUL.txt")] {
            assert_eq!(room_dir(downloads, "", room, id), downloads.join("Gnobbi/server").join(leaf));
        }
    }

    #[test]
    fn save_uses_the_nearest_existing_folder_and_numbers_names_there() {
        let downloads = scratch("room-save");
        let room = room_dir(&downloads, "test", "Team", "!id");
        let suggest = || save_suggestion(Some(&downloads), "test", "Team", "!id", "photo.png");
        assert_eq!(suggest(), (Some(room.clone()), "photo.png".into()));
        assert!(room.is_dir());

        for blocked in room.ancestors().take(3) {
            std::fs::remove_dir_all(blocked).unwrap();
            std::fs::write(blocked, b"not a directory").unwrap();
            let parent = blocked.parent().unwrap();
            std::fs::write(parent.join("photo.png"), b"already here").unwrap();
            assert_eq!(suggest(), (Some(parent.to_owned()), "2-photo.png".into()));
        }
        std::fs::remove_dir_all(downloads).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn dangling_link_also_takes_a_slot_in_the_suggested_name() {
        let dir = scratch("room-save-link");
        let room = room_dir(&dir, "test", "Team", "!id");
        std::fs::create_dir_all(&room).unwrap();
        std::os::unix::fs::symlink(dir.join("missing"), room.join("photo.png")).unwrap();
        let suggestion = save_suggestion(Some(&dir), "test", "Team", "!id", "photo.png");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(suggestion, (Some(room), "2-photo.png".into()));
    }

    #[cfg(unix)]
    #[test]
    fn save_suggestion_never_follows_a_room_directory_link() {
        let root = tempfile::tempdir().unwrap();
        let downloads = root.path().join("Downloads");
        let outside = root.path().join("outside");
        let room = room_dir(&downloads, "test", "Team", "!id");
        let server = room.parent().unwrap();
        std::fs::create_dir_all(server).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, &room).unwrap();
        assert_eq!(save_suggestion(Some(&downloads), "test", "Team", "!id", "photo.png"), (Some(server.to_owned()), "photo.png".into()));
        assert_eq!(outside.read_dir().unwrap().count(), 0);
    }

    /// Manual macOS sandbox probe: `GNOBBI_PROBE_EXPECT=allow|deny`; does not exercise the native panel.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    #[ignore]
    fn sandbox_save_probe() {
        let deny = std::env::var("GNOBBI_PROBE_EXPECT").is_ok_and(|v| v == "deny");
        let downloads = system_download_dir().expect("system Downloads directory");
        let root = tempfile::Builder::new().prefix("gnobbi-save-probe-").tempdir_in(downloads);
        if deny {
            assert_eq!(root.unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
            return;
        }
        let root = root.expect("create private probe directory in Downloads");
        let dir = room_dir(root.path(), "probe.test", "Sala prova", "!probe");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["image.png", "report.pdf", "clip.mp4", "voice.ogg", "archive.zip"] {
            use std::io::Write;
            let path = dir.join(name);
            std::fs::File::create_new(&path).unwrap().write_all(name.as_bytes()).unwrap();
            assert_eq!(std::fs::read(path).unwrap(), name.as_bytes());
        }
        root.close().unwrap();
    }

    #[test]
    fn photo_or_video_offers_avif() {
        assert!(MEDIA.contains(&"avif"));
    }

    #[test]
    fn extension_follows_the_content() {
        assert_eq!(extension_of(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(extension_of(&[0x89, b'P', b'N', b'G', 13, 10]), Some("png"));
        assert_eq!(extension_of(b"GIF89a"), Some("gif"));
        assert_eq!(extension_of(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(extension_of(b"hello"), None);
        let dir = std::env::temp_dir().join(format!("gnobbi-ext-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bare = dir.join("Image");
        std::fs::write(&bare, b"GIF89a....").unwrap();
        assert_eq!(with_extension(&bare), dir.join("Image.gif"));
        assert!(!bare.exists());
        assert_eq!(with_extension(&dir.join("a.png")), dir.join("a.png"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_sender_name_never_escapes_the_folder() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name(".hidden"), "hidden");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(safe_name(""), "file");
        assert_eq!(safe_name("foto 1.jpg"), "foto 1.jpg");
    }

    #[test]
    fn sender_names_with_trailing_slashes_dots_or_unicode_stay_one_safe_component() {
        assert_eq!(safe_name("dir/"), "dir");
        assert_eq!(safe_name("..."), "file");
        assert_eq!(safe_name("a/b/c.txt"), "c.txt");
        assert_eq!(safe_name("résumé 日本語.pdf"), "résumé 日本語.pdf");
    }

    #[test]
    fn share_names_are_clean_and_bounded() {
        assert_eq!(safe_name("../x.pdf"), "x.pdf");
        assert_eq!(safe_name(r"..\..\evil\x.pdf"), "x.pdf");
        assert_eq!(safe_name("a/../b.txt"), "b.txt");
        assert_eq!(safe_name("a\u{0}b\u{7}\n.txt"), "ab.txt");
        assert_eq!(safe_name(""), "file");
        assert_eq!(safe_name("   "), "file");
        assert_eq!(safe_name("../"), "file");
        assert_eq!(safe_name("Makefile"), "Makefile");
        assert_eq!(safe_name("日本語のファイル.pdf"), "日本語のファイル.pdf");
        let long = format!("{}.pdf", "é".repeat(300));
        let cut = safe_name(&long);
        assert!(cut.len() <= MAX_NAME && cut.ends_with(".pdf") && cut.starts_with('é'));
        let long = "日".repeat(200);
        let cut = safe_name(&long);
        assert!(cut.len() <= MAX_NAME && cut.chars().all(|c| c == '日'));
        let long = format!("{}.{}", "a".repeat(200), "b".repeat(50)); // not an extension: cut as a whole
        assert_eq!(safe_name(&long).len(), MAX_NAME);
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gnobbi-pick-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_staged_file_has_its_own_folder_and_original_name_and_leaves_nothing_after_the_sheet() {
        let tmp = scratch("stage");
        let src = tmp.join("tmpAbC123");
        std::fs::write(&src, b"secret").unwrap();
        let root = tmp.join(SHARE_DIR);
        let a = stage_share(&root, &src, "../relazione 1.pdf").unwrap();
        let b = stage_share(&root, &src, "relazione 1.pdf").unwrap();
        assert_eq!(a.file_name().unwrap(), "relazione 1.pdf");
        assert_eq!(std::fs::read(&a).unwrap(), b"secret");
        assert_ne!(a.parent(), b.parent(), "one folder per share");
        assert!(a.starts_with(&root));
        clear_share(&root, &a); // what the sheet's completion does, also when cancelled
        assert!(!a.exists() && !a.parent().unwrap().exists());
        assert!(b.exists(), "another share (or a save in progress) is not touched");
        assert!(src.exists(), "the source belongs to its owner");
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn the_staged_name_keeps_the_sources_extension_and_a_failed_stage_leaves_nothing() {
        let tmp = scratch("ext");
        let root = tmp.join(SHARE_DIR);
        let src = tmp.join("123-0.pdf");
        std::fs::write(&src, b"%PDF").unwrap();
        assert_eq!(stage_share(&root, &src, "relazione").unwrap().file_name().unwrap(), "relazione.pdf");
        assert_eq!(stage_share(&root, &src, "").unwrap().file_name().unwrap(), "file.pdf");
        assert_eq!(stage_share(&root, &src, "a.txt").unwrap().file_name().unwrap(), "a.txt");
        let before = std::fs::read_dir(&root).unwrap().count();
        assert!(stage_share(&root, &tmp.join("missing.pdf"), "x").is_err());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), before, "no folder left behind");
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn staged_names_with_spaces_quotes_and_unicode_stay_one_file_in_its_folder_and_clean_up() {
        let tmp = scratch("odd");
        let root = tmp.join(SHARE_DIR);
        let src = tmp.join("9-0.jpg");
        std::fs::write(&src, b"x").unwrap();
        for name in ["foto d'estate (1) #2 è.jpg", "a b  c.jpg", "100%.jpg", "?.jpg", "日本語.jpg", "..\\..\\x.jpg", "x\u{202E}gpj.jpg"] {
            let staged = stage_share(&root, &src, name).unwrap();
            assert_eq!(staged.parent().unwrap().parent().unwrap(), root, "{name}: one folder deep");
            assert_eq!(std::fs::read(&staged).unwrap(), b"x");
            let shown = staged.file_name().unwrap().to_string_lossy().into_owned();
            assert!(shown.ends_with(".jpg") && !shown.contains('/') && !shown.contains('\u{202E}'), "{name} -> {shown}");
            clear_share(&root, &staged);
            assert!(!staged.exists() && !staged.parent().unwrap().exists(), "{name} left something");
        }
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn a_save_in_the_root_survives_the_clearing_of_a_share() {
        let tmp = scratch("save");
        let root = tmp.join(SHARE_DIR);
        std::fs::create_dir_all(&root).unwrap();
        let saved = root.join("video.mp4");
        std::fs::write(&saved, b"x").unwrap();
        let src = tmp.join("s.pdf");
        std::fs::write(&src, b"x").unwrap();
        let staged = stage_share(&root, &src, "r.pdf").unwrap();
        clear_share(&root, &staged);
        assert!(saved.exists() && root.exists());
        clear_share(&root, &saved); // a save is a file straight in the root
        assert!(!saved.exists() && root.exists());
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn the_copy_branch_works_when_a_hard_link_cannot() {
        let tmp = scratch("copy");
        let src = tmp.join("s.pdf");
        std::fs::write(&src, b"secret").unwrap();
        let root = tmp.join(SHARE_DIR);
        let staged = stage_share_with(&root, &src, "r", |_, _| Err(std::io::ErrorKind::CrossesDevices.into())).unwrap();
        assert_eq!(std::fs::read(&staged).unwrap(), b"secret");
        assert_eq!(staged.file_name().unwrap(), "r.pdf");
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn format_characters_cannot_disguise_a_name() {
        assert_eq!(safe_name("a\u{202e}fdp.exe"), "afdp.exe");
        assert_eq!(safe_name("a\u{2066}b\u{2069}\u{2028}\u{2029}\u{FEFF}c"), "abc");
        assert_eq!(safe_name("👩\u{200d}💻.txt"), "👩\u{200d}💻.txt");
        assert_eq!(safe_name(". x.txt"), "x.txt");
        assert_eq!(safe_name(". . x"), "x");
    }

    #[test]
    fn launch_purge_removes_shares_and_picker_copies_only() {
        let tmp = scratch("purge");
        for d in [SHARE_DIR, "robius-file-picker-1", "other"] {
            std::fs::create_dir_all(tmp.join(d).join("sub")).unwrap();
            std::fs::write(tmp.join(d).join("sub/f"), b"x").unwrap();
        }
        purge_in(&tmp);
        assert!(!tmp.join(SHARE_DIR).exists() && !tmp.join("robius-file-picker-1").exists());
        assert!(tmp.join("other").exists());
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn each_sheet_takes_only_its_own_answer() {
        let t0 = std::time::Instant::now();
        let mut s = Sheets::default();
        s.open("video", t0);
        s.open("save", t0);
        s.presented("video");
        s.presented("save");
        s.finish("save", Some(true));
        assert_eq!(s.take("video", t0), None, "the save's answer is not the video sheet's");
        assert_eq!(s.take("save", t0), Some(Some(true)));
        assert_eq!(s.take("save", t0), None, "taken once");
        s.finish("video", None);
        assert_eq!(s.take("video", t0), Some(None));
    }

    #[test]
    fn a_sheet_never_presented_fails_and_frees_its_slot() {
        let t0 = std::time::Instant::now();
        let mut s = Sheets::default();
        s.open("video", t0);
        assert_eq!(s.take("video", t0 + PRESENT_WAIT), None, "still within the wait");
        assert_eq!(s.take("video", t0 + PRESENT_WAIT + std::time::Duration::from_secs(1)), Some(Some(false)));
        assert_eq!(s.take("video", t0 + PRESENT_WAIT * 9), None);
        s.open("save", t0); // presented and still open: waits as long as the user keeps it
        s.presented("save");
        assert_eq!(s.take("save", t0 + PRESENT_WAIT * 99), None);
    }

    #[test]
    fn share_names_keep_a_real_extension_only() {
        assert!(!has_extension("relazione v1.2") && !has_extension("file.") && !has_extension("Makefile"));
        assert!(has_extension("a.pdf") && has_extension("a.7z"));
        let root = std::env::temp_dir().join(format!("gnobbi-ext2-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let src = root.join("src.pdf");
        std::fs::write(&src, b"x").unwrap();
        for (given, want) in [("relazione v1.2", "relazione v1.2.pdf"), ("file.", "file.pdf"), ("a.pdf", "a.pdf")] {
            let p = stage_share(&root, &src, given).unwrap();
            assert_eq!(p.file_name().unwrap().to_str().unwrap(), want);
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn invisible_marks_and_a_cut_leave_no_trailing_space() {
        for bad in ["a\u{200b}b", "a\u{200e}b", "a\u{200f}b", "a\u{061c}b"] { assert_eq!(safe_name(bad), "ab"); }
        assert_eq!(safe_name("a\u{200e}fdp.exe"), "afdp.exe");
        let long = format!("{} {}.pdf", "a".repeat(MAX_NAME - 5), "b".repeat(40));
        let cut = safe_name(&long);
        assert!(cut.ends_with(".pdf") && !cut.trim_end_matches(".pdf").ends_with(' '), "{cut:?}");
        assert_eq!(safe_name(&cut), cut, "idempotent");
    }
}
