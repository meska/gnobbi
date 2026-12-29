//! Remote push (iOS APNs, Android FCM): the device token feeds the Matrix pushers of every account (`matrix_engine::push`),
//! as long as the app's Notifications switch is on. iOS phase 2 (Notification Service Extension: decrypted content, room opening on tap) is not here.
use crate::AppDirs;
use matrix_engine::push::{CallFilter, Fail, Outcome, PushPlatform, PushSettings, set};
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

/// What the OS push service gave: the pushkey, which service it comes from and, for UnifiedPush, the gateway the discovery found.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Registration {
    platform: PushPlatform,
    token: String,
    gateway: Option<String>,
}

fn native_platform() -> PushPlatform {
    if cfg!(target_os = "ios") { PushPlatform::Apns } else { PushPlatform::Fcm }
}

static TOKEN: Mutex<Option<Registration>> = Mutex::new(None);
/// The Notifications switch; off until `init` has read it, so a launch never registers and then removes.
static ENABLED: AtomicBool = AtomicBool::new(false);
static DIRS: Mutex<Option<AppDirs>> = Mutex::new(None);

/// Token (from the OS push service or from settings.json) + current language -> every account worker.
/// The engine keeps the last value in a watch, so a token that arrives before any worker exists is not lost.
fn publish() {
    let reg = TOKEN.lock().ok().and_then(|t| t.clone());
    set(reg.map(|Registration { platform, token, gateway }| PushSettings { platform, token, gateway, lang: crate::i18n::current().to_owned(), body: crate::i18n::t("New message").to_owned(), enabled: ENABLED.load(Ordering::Relaxed) }));
}

fn save(dirs: &AppDirs, reg: &Registration) {
    let _ = crate::preferences::update_settings(dirs, |m| {
        m.insert("push_token".into(), reg.token.as_str().into());
        match &reg.gateway {
            Some(gateway) => { m.insert("push_gateway".into(), gateway.as_str().into()); }
            None => { m.remove("push_gateway"); }
        }
    });
}

/// Callable before `init`: the registration is kept and persisted then.
fn adopt(reg: Registration) {
    if TOKEN.lock().map(|mut t| t.replace(reg.clone()).as_ref() != Some(&reg)).unwrap_or(false) {
        if let Some(dirs) = DIRS.lock().ok().and_then(|d| d.clone()) {
            save(&dirs, &reg);
        }
        publish();
    }
}

/// A new token (iOS: APNs; Android: first FCM token and every `onNewToken`).
pub fn received(token: String) {
    // Back to Google: the UnifiedPush retry stops and its error line goes.
    UP_DISCOVERY.lock().unwrap_or_else(|e| e.into_inner()).endpoint = None;
    DISCOVERY_FAILED.store(false, Ordering::Relaxed);
    adopt(Registration { platform: native_platform(), token, gateway: None });
}

/// UnifiedPush discovery: the gateway of the distributor's push server is the same host with the Matrix path, https only; the answer must be
/// exactly `{"unifiedpush":{"gateway":"matrix"}}`. Nothing else is trusted: no fallback gateway.
pub fn gateway_url(endpoint: &str) -> Option<String> {
    let mut url = url::Url::parse(endpoint).ok()?;
    if url.scheme() != "https" || url.host().is_none() {
        return None;
    }
    url.set_path("/_matrix/push/v1/notify");
    url.set_query(None);
    url.set_fragment(None);
    let _ = (url.set_username(""), url.set_password(None));
    Some(url.into())
}

fn is_matrix_gateway(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body).is_ok_and(|v| v == serde_json::json!({"unifiedpush": {"gateway": "matrix"}}))
}

struct UnifiedDiscovery {
    initialized: bool,
    /// A retry stops when the current endpoint changes.
    endpoint: Option<String>,
}
static UP_DISCOVERY: Mutex<UnifiedDiscovery> = Mutex::new(UnifiedDiscovery { initialized: false, endpoint: None });
const DISCOVERY_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

/// Set while the last discovery failed: the Push row shows one line.
static DISCOVERY_FAILED: AtomicBool = AtomicBool::new(false);

pub fn discovery_failed() -> bool {
    DISCOVERY_FAILED.load(Ordering::Relaxed)
}

async fn discover(endpoint: &str) -> Option<String> {
    let gateway = gateway_url(endpoint)?;
    // No redirects: a gateway that sends us to another host (or to http) is not the one the endpoint named.
    let client = crate::http::client_builder().redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(15)).build().ok()?;
    let answer = client.get(&gateway).send().await.ok()?.error_for_status().ok()?;
    // shortcut: the body is read whole; the server is the distributor the user picked. Upgrade if discovery ever runs against unknown hosts.
    is_matrix_gateway(&answer.bytes().await.ok()?).then_some(gateway)
}

/// The «Push» choice as `MainActivity.pushProviders` answers it: one line per option, `id<TAB>label` (empty id: Google), the chosen one starts with `*`.
/// Nothing (Play build, no distributor installed) is no row at all.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Providers {
    pub current: usize,
    /// `(id, label)`.
    pub items: Vec<(String, String)>,
}

pub fn parse_providers(wire: &str) -> Providers {
    let mut out = Providers::default();
    for line in wire.lines() {
        let (chosen, line) = line.strip_prefix('*').map_or((false, line), |l| (true, l));
        let Some((id, label)) = line.split_once('\t') else { continue };
        if chosen {
            out.current = out.items.len();
        }
        out.items.push((id.to_owned(), label.to_owned()));
    }
    out
}

/// Android `direct`: the distributor gave a new endpoint (`UnifiedPushService.onNewEndpoint`). The pusher waits for the discovery,
/// which is retried every minute while this is still the current endpoint.
pub fn received_unified(endpoint: String) {
    if let Some(endpoint) = queue_unified(endpoint) {
        start_unified(endpoint);
    }
}

fn queue_unified(endpoint: String) -> Option<String> {
    let mut discovery = UP_DISCOVERY.lock().unwrap_or_else(|e| e.into_inner());
    discovery.endpoint = Some(endpoint.clone());
    // Android can replay the endpoint before init has loaded its saved gateway.
    discovery.initialized.then_some(endpoint)
}

fn start_unified(endpoint: String) {
    let _ = std::thread::Builder::new().name("up-discovery".into()).spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok();
        settle(&endpoint, || rt.as_ref().and_then(|rt| rt.block_on(discover(&endpoint))), || std::thread::sleep(DISCOVERY_RETRY));
    });
}

/// The same endpoint with its gateway already saved (init loaded it): no discovery needed, and no error if the network is down.
fn known_gateway(endpoint: &str) -> Option<String> {
    let reg = TOKEN.lock().ok()?.clone()?;
    (reg.platform == PushPlatform::UnifiedPush && reg.token == endpoint).then_some(reg.gateway).flatten()
}

fn settle(endpoint: &str, mut attempt: impl FnMut() -> Option<String>, wait: impl Fn()) {
    loop {
        if UP_DISCOVERY.lock().map(|state| state.endpoint.as_deref() != Some(endpoint)).unwrap_or(true) {
            return;
        }
        let gateway = known_gateway(endpoint).or_else(&mut attempt);
        DISCOVERY_FAILED.store(gateway.is_none(), Ordering::Relaxed);
        match gateway {
            Some(gateway) => return adopt(Registration { platform: PushPlatform::UnifiedPush, token: endpoint.to_owned(), gateway: Some(gateway) }),
            None => matrix_domain::qeprintln!("Gnobbi: UnifiedPush gateway discovery failed"),
        }
        wait();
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
    if let Some(endpoint) = init_settings(dirs) {
        start_unified(endpoint);
    }
}

fn init_settings(dirs: &AppDirs) -> Option<String> {
    *DIRS.lock().unwrap_or_else(|e| e.into_inner()) = Some(dirs.clone());
    let fresh = TOKEN.lock().ok().and_then(|t| t.clone());
    match fresh {
        Some(reg) => save(dirs, &reg),
        None => {
            let saved = crate::preferences::read_settings(dirs);
            let text = |k: &str| saved.get(k).and_then(|v| v.as_str()).map(str::to_owned);
            let gateway = text("push_gateway");
            let platform = if gateway.is_some() { PushPlatform::UnifiedPush } else { native_platform() };
            *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = text("push_token").map(|token| Registration { platform, token, gateway });
        }
    }
    ENABLED.store(crate::preferences::read_settings(dirs).get("notifications").and_then(|v| v.as_bool()).unwrap_or(false), Ordering::Relaxed);
    let extension_dirs = dirs.clone();
    crate::i18n::on_change(move |lang| {
        share_call_text(&extension_dirs, lang);
        publish();
    });
    share_call_text(dirs, crate::i18n::current());
    publish();
    // A preview switched off, or calls restricted, by a build that did not tell the extension: saving again mirrors them.
    let prefs = crate::Preferences::load(dirs);
    if (!prefs.message_preview || prefs.call_filter() != Default::default()) && crate::preferences::update_settings(dirs, |_| {}).is_err() {
        matrix_domain::qeprintln!("Gnobbi: settings not shared with the notification extension");
    }

    let mut discovery = UP_DISCOVERY.lock().unwrap_or_else(|e| e.into_inner());
    if std::mem::replace(&mut discovery.initialized, true) {
        return None;
    }
    discovery.endpoint.clone()
}

/// The iOS notification extension reads neither the settings nor the catalogues: the call texts go to the data dir, translated.
fn share_call_text(dirs: &AppDirs, lang: &str) {
    if !cfg!(any(target_os = "ios", test)) || dirs.data.as_os_str().is_empty() {
        return;
    }
    let t = |source| crate::i18n::tr(lang, "", source);
    let texts = serde_json::json!({ "ring": t("Call from {name}"), "missed": t("Missed call") }).to_string();
    #[cfg(unix)]
    let made = crate::create_private_dir(&dirs.data);
    #[cfg(not(unix))]
    let made = std::fs::create_dir_all(&dirs.data);
    if made.and_then(|()| std::fs::write(dirs.data.join(matrix_engine::push::CALL_TEXT_FILE), texts)).is_err() {
        matrix_domain::qeprintln!("Gnobbi: call text not shared with the notification extension");
    }
}

/// What the Android FCM service posts for one push.
#[derive(Debug, PartialEq, Eq)]
pub enum Alert {
    /// Fixed text, no content (preview off, nothing readable, any failure).
    Generic,
    /// Nothing: Notifications switch off, or an edit/redaction.
    Suppress,
    /// A call ringing for us (only in `calls` builds); `caller` is empty with the preview off.
    Ring { caller: String, left_ms: u64 },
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
            Alert::Ring { caller, left_ms } => format!("R{left_ms}\n{}", caller.replace('\n', " ")),
        }
    }
}

/// Pure: the alert for a push. `read` (fetch + decrypt) only runs when the content may be shown; a failure never invents content.
pub fn alert(notifications: bool, preview: bool, calls: Option<CallFilter>, lang: &str, read: impl FnOnce() -> Result<Outcome, Fail>) -> Alert {
    if !notifications {
        return Alert::Suppress;
    }
    // With calls the event is read also with the preview off: a ring has to ring, without saying who.
    if !preview && calls.is_none() {
        return Alert::Generic;
    }
    match read() {
        Ok(Outcome::Ring { contact, .. } | Outcome::MissedCall { contact, .. }) if calls.is_some_and(|f| !f.allows(contact)) => Alert::Suppress,
        Ok(Outcome::Ring { sender, left_ms: left_ms @ 1.., .. }) if calls.is_some() => Alert::Ring { caller: if preview { sender } else { String::new() }, left_ms },
        Ok(Outcome::Suppress) => Alert::Suppress,
        _ if !preview => Alert::Generic,
        Ok(Outcome::Message { sender, body, .. }) => Alert::Text { title: sender, body: matrix_engine::push::trim_body(&body) },
        Ok(Outcome::Other { sender, .. }) => Alert::Sender(sender),
        Ok(Outcome::Verification { sender, .. }) => Alert::Text { title: sender.clone(), body: crate::i18n::tr(lang, "", "Verification request from {name}").replace("{name}", &sender) },
        Ok(Outcome::Ring { sender, .. } | Outcome::MissedCall { sender, .. }) => Alert::Sender(sender),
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
        let Some(dirs) = dirs(files_dir) else { return super::Alert::Generic };
        let prefs = crate::Preferences::load(&dirs);
        super::alert(prefs.notifications, prefs.message_preview, cfg!(feature = "calls").then(|| prefs.call_filter()), crate::i18n::resolve(prefs.language), || {
            matrix_engine::push::read_live(account, room, event, BUDGET)
                .unwrap_or_else(|| matrix_engine::push::read_cold(&dirs.data, account, room, event, BUDGET))
        })
    }

    /// HOME as android_main sets it: the XDG fallbacks of app_dirs land in the app's private dir.
    fn dirs(files_dir: &str) -> Option<crate::AppDirs> {
        crate::app_dirs(crate::Platform::CURRENT, |k| (k == "HOME").then(|| files_dir.to_owned()))
    }

    /// A process started by a push or by a notification button has not run android_main: logger, and the service's Context for the
    /// vault, in the engine's own slot (never ndk_context, which android-activity initializes itself).
    fn start_cold(env: &mut Env, context: &JObject) -> jni::errors::Result<()> {
        android_logger::init_once(android_logger::Config::default().with_tag("gnobbi").with_max_level(log::LevelFilter::Info));
        if !matrix_engine::push::context_ready() {
            let vm = env.get_java_vm()?;
            let global = env.new_global_ref(context)?;
            matrix_engine::push::init_context(vm.get_raw().cast(), global.as_raw().cast());
            std::mem::forget(global);
        }
        Ok(())
    }

    /// «Decline» on the ringing notification: the caller stops waiting. Blocks; not on the main thread.
    #[cfg(feature = "calls")]
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Calls_nativeDecline<'l>(
        mut env: EnvUnowned<'l>, _: JClass<'l>, context: JObject<'l>, files_dir: JString<'l>, account: JString<'l>, room: JString<'l>, event: JString<'l>,
    ) {
        env.with_env(|env| -> jni::errors::Result<()> {
            start_cold(env, &context)?;
            let (files_dir, account, room, event) = (text(env, &files_dir)?, text(env, &account)?, text(env, &room)?, text(env, &event)?);
            let sent = dirs(&files_dir).is_some_and(|d| matrix_engine::push::decline(&d.data, &account, &room, &event, BUDGET));
            log::info!("call declined from the notification sent={sent}");
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    /// Alert for a push (see `Alert::wire`); the generic one on any error. Nothing of the message is logged.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeAlert<'l>(
        mut env: EnvUnowned<'l>, _: JClass<'l>, context: JObject<'l>, files_dir: JString<'l>, account: JString<'l>, room: JString<'l>, event: JString<'l>,
    ) -> JString<'l> {
        env.with_env(|env| -> jni::errors::Result<JString<'l>> {
            start_cold(env, &context)?;
            let (files_dir, account, room, event) = (text(env, &files_dir)?, text(env, &account)?, text(env, &room)?, text(env, &event)?);
            let alert = alert_for(&files_dir, &account, &room, &event);
            log::info!("push alert kind={}", alert.wire().chars().next().unwrap_or('G'));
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

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnUnifiedEndpoint<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, endpoint: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            let endpoint = text(env, &endpoint)?;
            matrix_domain::qeprintln!("Gnobbi: UnifiedPush endpoint received ({} chars)", endpoint.len());
            super::received_unified(endpoint);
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
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnOpen<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, account: JString<'l>, room: JString<'l>, event: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            let (account, room, event) = (text(env, &account)?, text(env, &room)?, text(env, &event)?);
            matrix_domain::qeprintln!("Gnobbi: notification tap accepted={}", crate::notifications::open_from_push(&account, &room, &event));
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

    /// The token and the discovery state are process globals.
    static GLOBALS: Mutex<()> = Mutex::new(());

    /// One test: the token and the engine watch are process globals. Android order: the push service delivers the token
    /// before the app (and its dirs) exists; a tap-less cold start must still end up with the fresh token persisted.
    #[test]
    fn token_received_before_init_is_published_then_persisted_and_beats_the_saved_one() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        let dirs = AppDirs { config: std::env::temp_dir().join(format!("gnobbi-push-{}", std::process::id())), data: Default::default(), cache: Default::default() };
        std::fs::create_dir_all(&dirs.config).unwrap();
        save(&dirs, &Registration { platform: PushPlatform::Fcm, token: "old-saved-token".into(), gateway: None });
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
    fn unifiedpush_gateway_is_the_endpoints_host_with_the_matrix_path_and_https_only() {
        assert_eq!(gateway_url("https://ntfy.example/upAbC123?up=1#x").as_deref(), Some("https://ntfy.example/_matrix/push/v1/notify"));
        assert_eq!(gateway_url("https://u:p@push.example:8443/a/b").as_deref(), Some("https://push.example:8443/_matrix/push/v1/notify"));
        for bad in ["http://ntfy.example/upAbC", "ftp://ntfy.example/x", "ntfy.example/x", "https://", ""] {
            assert_eq!(gateway_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn discovery_retries_until_it_works_and_the_error_goes_with_it() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        *TOKEN.lock().unwrap() = None;
        UP_DISCOVERY.lock().unwrap().endpoint = Some("https://up.example/a".into());
        let (mut tries, waits) = (0, std::cell::Cell::new(0));
        settle("https://up.example/a", || { tries += 1; assert_eq!(discovery_failed(), tries > 1); (tries == 3).then(|| "https://up.example/gw".to_owned()) }, || waits.set(waits.get() + 1));
        assert_eq!((tries, waits.get(), discovery_failed()), (3, 2, false));
        assert_eq!(matrix_engine::push::current().unwrap().gateway.as_deref(), Some("https://up.example/gw"));
    }

    #[test]
    fn discovery_stops_when_the_endpoint_changes_or_google_is_back_and_the_error_clears() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        UP_DISCOVERY.lock().unwrap().endpoint = Some("https://up.example/b".into());
        let waits = std::cell::Cell::new(0);
        settle("https://up.example/b", || None, || { waits.set(waits.get() + 1); received("fcm".into()); });
        assert_eq!((waits.get(), discovery_failed()), (1, false));
        assert_eq!(matrix_engine::push::current().unwrap().platform, PushPlatform::Fcm);
    }

    #[test]
    fn a_saved_endpoint_with_its_gateway_needs_no_discovery_and_shows_no_error() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        let reg = Registration { platform: PushPlatform::UnifiedPush, token: "https://up.example/c".into(), gateway: Some("https://up.example/gw".into()) };
        *TOKEN.lock().unwrap() = Some(reg);
        UP_DISCOVERY.lock().unwrap().endpoint = Some("https://up.example/c".into());
        settle("https://up.example/c", || panic!("offline start: no discovery"), || panic!("no wait"));
        assert!(!discovery_failed());
    }

    #[test]
    fn a_saved_endpoint_received_before_init_shows_no_offline_error() {
        let _g = GLOBALS.lock().unwrap_or_else(|e| e.into_inner());
        let dirs = AppDirs { config: std::env::temp_dir().join(format!("gnobbi-push-cold-{}", std::process::id())), data: Default::default(), cache: Default::default() };
        std::fs::create_dir_all(&dirs.config).unwrap();
        let endpoint = "https://up.example/cold";
        let gateway = gateway_url(endpoint).unwrap();
        save(&dirs, &Registration { platform: PushPlatform::UnifiedPush, token: endpoint.into(), gateway: Some(gateway.clone()) });
        *DIRS.lock().unwrap() = None;
        *TOKEN.lock().unwrap() = None;
        *UP_DISCOVERY.lock().unwrap() = UnifiedDiscovery { initialized: false, endpoint: None };
        DISCOVERY_FAILED.store(false, Ordering::Relaxed);

        if let Some(endpoint) = queue_unified(endpoint.into()) {
            settle(&endpoint, || None, || { UP_DISCOVERY.lock().unwrap().endpoint = None; });
        }
        assert!(!discovery_failed(), "must not report an offline failure before loading the saved gateway");
        let queued = init_settings(&dirs).expect("init must resume the early callback");
        assert_eq!(queued, endpoint);
        settle(&queued, || panic!("offline start: no discovery"), || panic!("no wait"));
        assert!(!discovery_failed());
        let registration = matrix_engine::push::current().unwrap();
        assert_eq!(registration.token, endpoint);
        assert_eq!(registration.gateway.as_deref(), Some(gateway.as_str()));

        *DIRS.lock().unwrap() = None;
        *TOKEN.lock().unwrap() = None;
        UP_DISCOVERY.lock().unwrap().endpoint = None;
        std::fs::remove_dir_all(&dirs.config).unwrap();
    }

    #[test]
    fn only_the_exact_matrix_answer_is_a_gateway() {
        assert!(is_matrix_gateway(br#"{"unifiedpush":{"gateway":"matrix"}}"#));
        assert!(is_matrix_gateway(b" { \"unifiedpush\" : { \"gateway\" : \"matrix\" } } "));
        for bad in [&b""[..], b"{}", b"not json", br#"{"unifiedpush":{"gateway":"other"}}"#, br#"{"unifiedpush":{}}"#, br#"{"unifiedpush":{"gateway":"matrix"},"x":1}"#, br#"["matrix"]"#] {
            assert!(!is_matrix_gateway(bad), "{}", String::from_utf8_lossy(bad));
        }
    }

    #[test]
    fn providers_wire_has_the_chosen_row_marked() {
        assert_eq!(parse_providers(""), Providers::default());
        let p = parse_providers("\tGoogle\n*org.unifiedpush.distributor.ntfy\tntfy\nnet.x.y\tNextPush\nbroken line");
        assert_eq!((p.current, p.items.len()), (1, 3));
        assert_eq!(p.items[1], ("org.unifiedpush.distributor.ntfy".into(), "ntfy".into()));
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
        assert_eq!(alert(true, true, None, "en", msg), Alert::Text { title: "Ann".into(), body: "hi\nthere".into() });
        assert_eq!(alert(true, false, None, "en", || panic!("must not fetch with the preview off")), Alert::Generic);
        assert_eq!(alert(false, true, None, "en", || panic!("must not fetch with notifications off")), Alert::Suppress);
    }

    #[test]
    fn alert_falls_back_to_generic_and_never_invents_content() {
        for failed in [Err(Fail::Net), Err(Fail::Store), Err(Fail::BadInput), Ok(Outcome::Encrypted)] {
            assert_eq!(alert(true, true, None, "en", || failed), Alert::Generic);
        }
        assert_eq!(alert(true, true, None, "en", || Ok(Outcome::Other { sender: "Ann".into(), sender_id: "@a:t".into(), room: None, thread_root: None })), Alert::Sender("Ann".into()));
        assert_eq!(alert(true, true, None, "en", || Ok(Outcome::Suppress)), Alert::Suppress);
    }

    #[test]
    fn alert_verification_text_is_safe_with_odd_names() {
        for lang in ["it", "en", "ar", "ja", "xx"] {
            for name in ["{name}", "Ann {name}", "a\nb", "😀", "x".repeat(2000).as_str()] {
                let got = alert(true, true, None, lang, || Ok(Outcome::Verification { sender: name.into(), sender_id: "@a:t".into(), room: None }));
                let Alert::Text { title, body } = got else { panic!("{lang} {name:?}") };
                assert_eq!(title, name);
                assert!(body.contains(name) && !body.contains("{name}") || name.contains("{name}"), "{lang} {body:?}");
            }
        }
    }

    #[test]
    fn alert_names_who_asks_to_verify() {
        let ask = |sender: &str| Ok(Outcome::Verification { sender: sender.into(), sender_id: "@a:t".into(), room: None });
        assert_eq!(alert(true, true, None, "en", || ask("Ann")), Alert::Text { title: "Ann".into(), body: "Verification request from Ann".into() });
        // a cold Android process never applied the language: the text follows the lang passed in
        assert_eq!(alert(true, true, None, "it", || ask("Ann")), Alert::Text { title: "Ann".into(), body: "Richiesta di verifica da Ann".into() });
        assert_eq!(alert(true, true, None, "it", || ask("@a:t")), Alert::Text { title: "@a:t".into(), body: "Richiesta di verifica da @a:t".into() });
        // no display name: the engine already put the MXID in `sender`
        assert_eq!(alert(true, true, None, "en", || ask("@a:t")), Alert::Text { title: "@a:t".into(), body: "Verification request from @a:t".into() });
        assert_eq!(alert(true, false, None, "en", || panic!("preview off")), Alert::Generic);
    }

    #[test]
    fn a_ring_rings_only_in_calls_builds_and_hides_the_caller_without_preview() {
        let ring = || Ok(Outcome::Ring { sender: "Ann".into(), sender_id: "@a:t".into(), room: None, left_ms: 20_000, contact: true });
        let rings = |caller: &str| Alert::Ring { caller: caller.into(), left_ms: 20_000 };
        assert_eq!(alert(true, true, Some(CallFilter::default()), "en", ring), rings("Ann"));
        assert_eq!(alert(true, false, Some(CallFilter::default()), "en", ring), rings(""));
        assert_eq!(alert(false, true, Some(CallFilter::default()), "en", || panic!("notifications off")), Alert::Suppress);
        assert_eq!(alert(true, false, Some(CallFilter::default()), "en", msg), Alert::Generic, "no content with the preview off");
        assert_eq!(alert(true, true, None, "en", ring), Alert::Sender("Ann".into()), "a build without calls");
        assert_eq!(rings("A\nB").wire(), "R20000\nA B");
    }

    #[test]
    fn the_call_text_reaches_the_extension_translated() {
        let data = std::env::temp_dir().join(format!("gnobbi-call-text-{}", std::process::id()));
        let dirs = AppDirs { config: Default::default(), data: data.clone(), cache: Default::default() };
        share_call_text(&dirs, "it");
        let read = std::fs::read(data.join(matrix_engine::push::CALL_TEXT_FILE)).unwrap();
        let texts: serde_json::Value = serde_json::from_slice(&read).unwrap();
        assert_eq!(texts, serde_json::json!({ "ring": "Chiamata da {name}", "missed": "Chiamata persa" }));
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn the_call_filter_holds_for_a_push() {
        let call = |contact, left_ms| move || Ok(Outcome::Ring { sender: "Ann".into(), sender_id: "@a:t".into(), room: None, left_ms, contact });
        let off = CallFilter { receive: false, contacts_only: false };
        let contacts = CallFilter { receive: true, contacts_only: true };
        for preview in [true, false] {
            for left_ms in [20_000, 0] {
                assert_eq!(alert(true, preview, Some(off), "en", call(true, left_ms)), Alert::Suppress, "receive off");
                assert_eq!(alert(true, preview, Some(contacts), "en", call(false, left_ms)), Alert::Suppress, "not a contact");
            }
            assert!(matches!(alert(true, preview, Some(contacts), "en", call(true, 20_000)), Alert::Ring { .. }), "a contact");
        }
        // A missed call of somebody filtered out stays silent too.
        let missed = |contact| move || Ok(Outcome::MissedCall { sender: "Ann".into(), sender_id: "@a:t".into(), room: None, contact });
        for preview in [true, false] {
            assert_eq!(alert(true, preview, Some(off), "en", missed(true)), Alert::Suppress, "missed, receive off");
            assert_eq!(alert(true, preview, Some(contacts), "en", missed(false)), Alert::Suppress, "missed, not a contact");
        }
        assert_eq!(alert(true, true, Some(contacts), "en", missed(true)), Alert::Sender("Ann".into()));
        // Over: no ring, the plain notification as before.
        assert_eq!(alert(true, true, Some(contacts), "en", call(true, 0)), Alert::Sender("Ann".into()));
    }

    #[test]
    fn alert_wire_format() {
        assert_eq!(Alert::Generic.wire(), "");
        assert_eq!(Alert::Suppress.wire(), "S");
        assert_eq!(Alert::Sender("A\nB".into()).wire(), "OA B");
        assert_eq!(Alert::Text { title: "Ann".into(), body: "a\nb".into() }.wire(), "TAnn\na\nb");
    }
}
