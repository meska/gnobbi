//! The «Push» row of Settings (Android `direct` build): Google or one of the installed UnifiedPush distributors, through `MainActivity`.
//! The Play build answers no providers, so the row never shows there.
use matrix_desktop::push::{Providers, parse_providers};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static CACHE: Mutex<Option<(Instant, Providers)>> = Mutex::new(None);

/// The options now; asked again at most every 2 s (the drawer draws every frame, the user installs a distributor rarely).
pub fn providers() -> Providers {
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, p)) = cache.as_ref() && at.elapsed() < Duration::from_secs(2) {
        return Providers { current: p.current, items: p.items.clone() };
    }
    let p = parse_providers(&platform_wire());
    *cache = Some((Instant::now(), Providers { current: p.current, items: p.items.clone() }));
    p
}

/// `id` empty: Google (FCM).
pub fn select(id: &str) {
    platform_select(id);
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(target_os = "android")]
fn platform_wire() -> String {
    use jni::{jni_sig, jni_str, objects::{JObject, JString}};
    let (Ok(ctx), Some(app)) = (std::panic::catch_unwind(ndk_context::android_context), crate::ANDROID_APP.get()) else { return String::new() };
    // SAFETY: as in network::platform_metered.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) };
    let res = vm.attach_current_thread(|env| -> Result<String, jni::errors::Error> {
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let wire = env.call_method(&activity, jni_str!("pushProviders"), jni_sig!("()Ljava/lang/String;"), &[])?.l()?;
        env.cast_local::<JString>(wire)?.try_to_string(env)
    });
    res.unwrap_or_else(|e| { log::warn!("gnobbi push providers: {e:?}"); String::new() })
}

#[cfg(target_os = "android")]
fn platform_select(id: &str) {
    use jni::{jni_sig, jni_str, objects::JObject};
    let (Ok(ctx), Some(app)) = (std::panic::catch_unwind(ndk_context::android_context), crate::ANDROID_APP.get()) else { return };
    // SAFETY: as in network::platform_metered.
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) };
    let res = vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let id = env.new_string(id)?;
        env.call_method(&activity, jni_str!("pushSelect"), jni_sig!("(Ljava/lang/String;)V"), &[(&id).into()])?;
        Ok(())
    });
    if let Err(e) = res {
        log::warn!("gnobbi push select: {e:?}");
    }
}

#[cfg(not(target_os = "android"))]
fn platform_wire() -> String {
    String::new()
}

#[cfg(not(target_os = "android"))]
fn platform_select(_: &str) {}
