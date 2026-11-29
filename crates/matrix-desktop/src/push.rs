//! Remote push (iOS APNs, Android FCM): the device token feeds the Matrix pushers of every account (`matrix_engine::push`),
//! as long as the app's Notifications switch is on. iOS phase 2 (Notification Service Extension: decrypted content, room opening on tap) is not here.
use crate::AppDirs;
use matrix_engine::push::{Fail, Outcome, PushPlatform, PushSettings, set};
use std::sync::{Mutex, atomic::{AtomicBool, Ordering}};

/// APNs gives raw bytes; the pushkey is lowercase hex. Sygnal must run with `convert_device_token_to_hex: false`
/// (its default base64-decodes the pushkey, turns 64 hex chars into a 96-char token and APNs answers BadDeviceToken).
pub fn token_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Log-safe description of a token (never the token): byte count and pushkey format.
pub fn token_class(bytes: &[u8]) -> String {
    let hex = token_hex(bytes);
    let ok = hex.len() == 2 * bytes.len() && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    format!("{} bytes, {} chars, {}", bytes.len(), hex.len(), if ok { "lowercase hex" } else { "NOT lowercase hex" })
}

static TOKEN: Mutex<Option<String>> = Mutex::new(None);
/// The Notifications switch; off until `init` has read it, so a launch never registers and then removes.
static ENABLED: AtomicBool = AtomicBool::new(false);
static DIRS: Mutex<Option<AppDirs>> = Mutex::new(None);

/// Token (from the OS push service or from settings.json) + current language -> every account worker.
/// The engine keeps the last value in a watch, so a token that arrives before any worker exists is not lost.
fn publish() {
    let token = TOKEN.lock().ok().and_then(|t| t.clone());
    let platform = if cfg!(target_os = "ios") { PushPlatform::Apns } else { PushPlatform::Fcm };
    set(token.map(|token| PushSettings { platform, token, lang: crate::i18n::current().to_owned(), body: crate::i18n::t("New message").to_owned(), enabled: ENABLED.load(Ordering::Relaxed) }));
}

fn save(dirs: &AppDirs, token: &str) {
    let _ = crate::preferences::update_settings(dirs, |m| { m.insert("push_token".into(), token.into()); });
}

/// A new token (iOS: APNs; Android: first FCM token and every `onNewToken`). Callable before `init`: the token is kept and persisted then.
pub fn received(token: String) {
    if TOKEN.lock().map(|mut t| t.replace(token.clone()).as_ref() != Some(&token)).unwrap_or(false) {
        if let Some(dirs) = DIRS.lock().ok().and_then(|d| d.clone()) {
            save(&dirs, &token);
        }
        publish();
    }
}

/// The Notifications switch changed (off: pushers removed, on: registered again). Cheap: call it every frame.
pub fn set_enabled(on: bool) {
    if ENABLED.swap(on, Ordering::Relaxed) != on {
        publish();
    }
}

static GRANTED: AtomicBool = AtomicBool::new(false);

/// iOS/Android: notification permission is granted. The UI thread picks it up with `take_granted`.
pub fn permission_granted() {
    GRANTED.store(true, Ordering::Relaxed);
}

pub fn take_granted() -> bool {
    GRANTED.swap(false, Ordering::Relaxed)
}

/// Permission granted and the user never touched the Notifications switch (no saved value): switch it on and save it.
/// True when it was switched on; a saved choice, off included, always stays.
pub fn grant_default(dirs: &AppDirs) -> bool {
    if crate::preferences::read_settings(dirs).contains_key("notifications") {
        return false;
    }
    crate::preferences::update_settings(dirs, |m| { m.insert("notifications".into(), true.into()); }).is_ok()
}

/// At launch, once the language is applied: the last known token registers the pushers at once, the OS confirms it later.
/// A token that arrived first (Android: push service started the process) wins over the saved one.
pub fn init(dirs: &AppDirs) {
    *DIRS.lock().unwrap_or_else(|e| e.into_inner()) = Some(dirs.clone());
    let fresh = TOKEN.lock().ok().and_then(|t| t.clone());
    match fresh {
        Some(token) => save(dirs, &token),
        None => *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = crate::preferences::read_settings(dirs).get("push_token").and_then(|v| v.as_str()).map(str::to_owned),
    }
    ENABLED.store(crate::preferences::read_settings(dirs).get("notifications").and_then(|v| v.as_bool()).unwrap_or(false), Ordering::Relaxed);
    crate::i18n::on_change(|_| publish());
    publish();
}

/// What the Android FCM service posts for one push.
#[derive(Debug, PartialEq, Eq)]
pub enum Alert {
    /// Fixed text, no content (preview off, nothing readable, any failure).
    Generic,
    /// Nothing: Notifications switch off, or an edit/redaction.
    Suppress,
    /// Readable, but not text (image, file...): sender with the generic text.
    Sender(String),
    Text { title: String, body: String },
}

impl Alert {
    /// One string for JNI: "" generic, "S" suppress, "O<sender>", "T<title>\n<text>" (a title has no newline).
    pub fn wire(&self) -> String {
        match self {
            Alert::Generic => String::new(),
            Alert::Suppress => "S".into(),
            Alert::Sender(s) => format!("O{}", s.replace('\n', " ")),
            Alert::Text { title, body } => format!("T{}\n{body}", title.replace('\n', " ")),
        }
    }
}

/// Pure: the alert for a push. `read` (fetch + decrypt) only runs when the content may be shown; a failure never invents content.
pub fn alert(notifications: bool, preview: bool, read: impl FnOnce() -> Result<Outcome, Fail>) -> Alert {
    if !notifications {
        return Alert::Suppress;
    }
    if !preview {
        return Alert::Generic;
    }
    match read() {
        Ok(Outcome::Message { sender, body, .. }) => Alert::Text { title: sender, body: matrix_engine::push::trim_body(&body) },
        Ok(Outcome::Other { sender, .. }) => Alert::Sender(sender),
        Ok(Outcome::Suppress) => Alert::Suppress,
        Ok(Outcome::Encrypted) | Err(_) => Alert::Generic,
    }
}

/// JNI entry points of `net.meskatech.gnobbi.Native` (static natives, see packaging/android).
#[cfg(target_os = "android")]
mod android {
    use jni::{errors::LogErrorAndDefault, objects::{JClass, JObject, JString}, Env, EnvUnowned};
    use std::time::Duration;

    /// onMessageReceived has about 10 s: the read gives up earlier and the generic text is posted.
    const BUDGET: Duration = Duration::from_secs(8);

    // shortcut: a live process whose worker is not running yet (signing in, parked) also goes cold: the lite client then shares the crypto store with the
    // app in one process (R2); the lock holders differ ("main"/"gnobbi-nse") but this is not proven on a device. Upgrade when PA-4 shows lock contention.
    /// Warm: the running worker's client. Cold (the process was started for the push only): the lite reader with the Keystore secret.
    fn alert_for(files_dir: &str, account: &str, room: &str, event: &str) -> super::Alert {
        // HOME as android_main sets it: the XDG fallbacks of app_dirs land in the app's private dir.
        let Some(dirs) = crate::app_dirs(crate::Platform::CURRENT, |k| (k == "HOME").then(|| files_dir.to_owned())) else { return super::Alert::Generic };
        let prefs = crate::Preferences::load(&dirs);
        super::alert(prefs.notifications, prefs.message_preview, || {
            matrix_engine::push::read_live(account, room, event, BUDGET)
                .unwrap_or_else(|| matrix_engine::push::read_cold(&dirs.data, account, room, event, BUDGET))
        })
    }

    /// Alert for a push (see `Alert::wire`); the generic one on any error. Nothing of the message is logged.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeAlert<'l>(
        mut env: EnvUnowned<'l>, _: JClass<'l>, context: JObject<'l>, files_dir: JString<'l>, account: JString<'l>, room: JString<'l>, event: JString<'l>,
    ) -> JString<'l> {
        env.with_env(|env| -> jni::errors::Result<JString<'l>> {
            // R1: the service's Context for the vault, in the engine's own slot (never ndk_context, which android-activity initializes itself).
            if !matrix_engine::push::context_ready() {
                let vm = env.get_java_vm()?;
                let global = env.new_global_ref(&context)?;
                matrix_engine::push::init_context(vm.get_raw().cast(), global.as_raw().cast());
                std::mem::forget(global);
            }
            let (files_dir, account, room, event) = (text(env, &files_dir)?, text(env, &account)?, text(env, &room)?, text(env, &event)?);
            let alert = alert_for(&files_dir, &account, &room, &event);
            matrix_domain::qeprintln!("Gnobbi: push alert kind={}", alert.wire().chars().next().unwrap_or('G'));
            env.new_string(alert.wire())
        })
        .resolve::<LogErrorAndDefault>()
    }

    fn text(env: &mut Env, s: &JString) -> jni::errors::Result<String> {
        s.try_to_string(env)
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnPermission<'l>(_: EnvUnowned<'l>, _: JClass<'l>) {
        super::permission_granted();
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnToken<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, token: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            let token = text(env, &token)?;
            matrix_domain::qeprintln!("Gnobbi: FCM token received ({} chars)", token.len());
            super::received(token);
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    /// True when the user is reading that room in a focused window: the FCM service then posts nothing.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeIsRoomVisible<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, account: JString<'l>, room: JString<'l>) -> jni::sys::jboolean {
        let visible = env
            .with_env(|env| -> jni::errors::Result<bool> {
                let (account, room) = (text(env, &account)?, text(env, &room)?);
                Ok(crate::notifications::is_visible(&account, &room))
            })
            .resolve::<LogErrorAndDefault>();
        visible as jni::sys::jboolean
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnOpen<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, account: JString<'l>, room: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            let (account, room) = (text(env, &account)?, text(env, &room)?);
            matrix_domain::qeprintln!("Gnobbi: notification tap accepted={}", crate::notifications::open_from_push(&account, &room));
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }
}

#[cfg(target_os = "ios")]
mod ios {
    use objc2::{AnyThread, MainThreadMarker, define_class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::{NSObject, NSOperationQueue};
    use objc2_ui_kit::UIApplication;
    use std::sync::Once;

    define_class!(
        // winit passes no UIApplicationDelegate to UIApplicationMain, so ours is the only one; UIKit only needs the selectors.
        #[unsafe(super(NSObject))]
        #[name = "GnobbiPushDelegate"]
        #[ivars = ()]
        struct PushDelegate;
        impl PushDelegate {
            #[unsafe(method(application:didRegisterForRemoteNotificationsWithDeviceToken:))]
            fn did_register(&self, _: &AnyObject, token: &AnyObject) {
                let (len, bytes): (usize, *const u8) = unsafe { (msg_send![token, length], msg_send![token, bytes]) };
                if !bytes.is_null() {
                    // SAFETY: NSData owns `len` bytes at `bytes` for the duration of this call.
                    let raw = unsafe { std::slice::from_raw_parts(bytes, len) };
                    matrix_domain::qeprintln!("Gnobbi: APNs token received ({})", super::token_class(raw));
                    super::received(super::token_hex(raw));
                }
            }
            #[unsafe(method(application:didFailToRegisterForRemoteNotificationsWithError:))]
            fn did_fail(&self, _: &AnyObject, _: &AnyObject) {
                matrix_domain::qeprintln!("Gnobbi: APNs registration failed");
            }
        }
    );

    /// Main thread, after the notification permission was granted: install the delegate and ask APNs for the token.
    pub fn register() {
        // SAFETY: the block only runs on the main queue and captures nothing.
        unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&block2::RcBlock::new(|| {
            static ONCE: Once = Once::new();
            let Some(mtm) = MainThreadMarker::new() else { return };
            let app = UIApplication::sharedApplication(mtm);
            ONCE.call_once(|| {
                let delegate: Retained<PushDelegate> = msg_send![super(PushDelegate::alloc().set_ivars(())), init];
                let _: () = msg_send![&*app, setDelegate: &*delegate];
                std::mem::forget(delegate); // UIApplication keeps only a weak reference
            });
            let _: () = msg_send![&*app, registerForRemoteNotifications];
        })) };
    }
}
#[cfg(target_os = "ios")]
pub use ios::register;

#[cfg(test)]
mod tests {
    use super::*;

    /// One test: the token and the engine watch are process globals. Android order: the push service delivers the token
    /// before the app (and its dirs) exists; a tap-less cold start must still end up with the fresh token persisted.
    #[test]
    fn token_received_before_init_is_published_then_persisted_and_beats_the_saved_one() {
        let dirs = AppDirs { config: std::env::temp_dir().join(format!("gnobbi-push-{}", std::process::id())), data: Default::default(), cache: Default::default() };
        std::fs::create_dir_all(&dirs.config).unwrap();
        save(&dirs, "old-saved-token");
        received("fcm-fake-token".into());
        let now = matrix_engine::push::current().expect("published without any worker or dirs");
        assert_eq!((now.platform, now.token.as_str()), (PushPlatform::Fcm, "fcm-fake-token"));
        init(&dirs);
        assert_eq!(matrix_engine::push::current().unwrap().token, "fcm-fake-token");
        assert_eq!(crate::preferences::read_settings(&dirs).get("push_token").and_then(|v| v.as_str()), Some("fcm-fake-token"));
        received("fcm-rotated".into());
        assert_eq!(matrix_engine::push::current().unwrap().token, "fcm-rotated");
        assert_eq!(crate::preferences::read_settings(&dirs).get("push_token").and_then(|v| v.as_str()), Some("fcm-rotated"));
        set_enabled(true);
        assert!(matrix_engine::push::current().unwrap().enabled);
        set_enabled(false);
        assert!(!matrix_engine::push::current().unwrap().enabled);
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn granted_permission_switches_notifications_on_only_if_the_user_never_chose() {
        let dirs = AppDirs { config: std::env::temp_dir().join(format!("gnobbi-push-grant-{}", std::process::id())), data: Default::default(), cache: Default::default() };
        std::fs::create_dir_all(&dirs.config).unwrap();
        let saved = || crate::preferences::read_settings(&dirs).get("notifications").and_then(|v| v.as_bool());
        assert!(grant_default(&dirs));
        assert_eq!(saved(), Some(true));
        crate::preferences::update_settings(&dirs, |m| { m.insert("notifications".into(), false.into()); }).unwrap();
        assert!(!grant_default(&dirs));
        assert_eq!(saved(), Some(false), "the user's off stays off");
        permission_granted();
        assert!(take_granted() && !take_granted());
        let _ = std::fs::remove_dir_all(&dirs.config);
    }

    #[test]
    fn token_is_lowercase_hex() {
        assert_eq!(super::token_hex(&[0x00, 0xAB, 0x0f, 0xff]), "00ab0fff");
        assert_eq!(super::token_hex(&[]), "");
        assert_eq!(super::token_class(&[0xAB; 32]), "32 bytes, 64 chars, lowercase hex");
        assert_eq!(super::token_class(&[]), "0 bytes, 0 chars, lowercase hex");
    }

    fn msg() -> Result<Outcome, Fail> {
        Ok(Outcome::Message { sender: "Ann".into(), sender_id: "@a:t".into(), body: "\n\nhi\n\n\nthere ".into(), room: Some("Team".into()), thread_root: None })
    }

    #[test]
    fn alert_shows_the_text_only_with_the_switch_and_the_preview_on() {
        assert_eq!(alert(true, true, msg), Alert::Text { title: "Ann".into(), body: "hi\nthere".into() });
        assert_eq!(alert(true, false, || panic!("must not fetch with the preview off")), Alert::Generic);
        assert_eq!(alert(false, true, || panic!("must not fetch with notifications off")), Alert::Suppress);
    }

    #[test]
    fn alert_falls_back_to_generic_and_never_invents_content() {
        for failed in [Err(Fail::Net), Err(Fail::Store), Err(Fail::BadInput), Ok(Outcome::Encrypted)] {
            assert_eq!(alert(true, true, || failed), Alert::Generic);
        }
        assert_eq!(alert(true, true, || Ok(Outcome::Other { sender: "Ann".into(), sender_id: "@a:t".into(), room: None, thread_root: None })), Alert::Sender("Ann".into()));
        assert_eq!(alert(true, true, || Ok(Outcome::Suppress)), Alert::Suppress);
    }

    #[test]
    fn alert_wire_format() {
        assert_eq!(Alert::Generic.wire(), "");
        assert_eq!(Alert::Suppress.wire(), "S");
        assert_eq!(Alert::Sender("A\nB".into()).wire(), "OA B");
        assert_eq!(Alert::Text { title: "Ann".into(), body: "a\nb".into() }.wire(), "TAnn\na\nb");
    }
}
