//! What another app shares with Gnobbi (Android SEND / SEND_MULTIPLE, also from a Direct Share tile) on its way from the
//! Java shell to the egui window: the shell copies every file into the app cache and reports it here piece by piece
//! (`begin`, `add_file`, `finish`); the window takes the finished share with `take`. The mapping from the pieces to
//! what is sent is `matrix_engine::share::ShareDraft`. One slot: a newer share replaces one that was not taken yet.
use matrix_engine::share::ShareDraft;
use std::{collections::HashMap, sync::Mutex, thread::{self, ThreadId}};

/// A share ready to be shown.
#[derive(Debug, PartialEq, Eq)]
pub struct Incoming {
    pub draft: ShareDraft,
    /// Display name of each attachment of `draft`, same order.
    pub names: Vec<String>,
    /// Direct Share: the tile that was tapped (`<user id>\t<room id>`), None for the system chooser.
    pub shortcut: Option<String>,
}

#[derive(Default)]
struct Building {
    text: Option<String>,
    shortcut: Option<String>,
    files: Vec<(String, Option<String>, String)>,
}

// Per calling thread: the Java shell runs each share on its own worker, so two close shares must not share a slot.
static BUILDING: Mutex<Option<HashMap<ThreadId, Building>>> = Mutex::new(None);
static READY: Mutex<Option<Incoming>> = Mutex::new(None);
static WAKER: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Called by the window once: a share arriving while the app sits idle asks for a frame through this.
pub fn set_waker(wake: impl Fn() + Send + 'static) {
    *lock(&WAKER) = Some(Box::new(wake));
}

/// A share starts: its text (EXTRA_TEXT, a link is text too) and the Direct Share tile, both optional.
pub fn begin(text: Option<String>, shortcut: Option<String>) {
    lock(&BUILDING).get_or_insert_default().insert(thread::current().id(), Building { text, shortcut: shortcut.filter(|s| !s.is_empty()), files: Vec::new() });
}

/// One shared file, already copied to `path`.
pub fn add_file(path: String, mime: Option<String>, name: String) {
    if let Some(b) = lock(&BUILDING).get_or_insert_default().get_mut(&thread::current().id()) {
        b.files.push((path, mime.filter(|m| !m.is_empty()), name));
    }
}

/// The share is complete: true when it carries something (a blank one is dropped).
pub fn finish() -> bool {
    let Some(b) = lock(&BUILDING).get_or_insert_default().remove(&thread::current().id()) else { return false };
    let draft = ShareDraft::from_intent(b.text.as_deref(), b.files.iter().map(|(path, mime, _)| (path.clone(), mime.clone())));
    let Some(draft) = draft else { return false };
    // from_intent drops a blank path: keep the names of the files that stayed.
    let names = b.files.into_iter().filter(|(path, ..)| !path.trim().is_empty()).map(|(_, _, name)| name).collect();
    *lock(&READY) = Some(Incoming { draft, names, shortcut: b.shortcut });
    if let Some(wake) = lock(&WAKER).as_ref() {
        wake();
    }
    true
}

pub fn take() -> Option<Incoming> {
    lock(&READY).take()
}

/// True when a share waits to be taken.
pub fn waiting() -> bool {
    lock(&READY).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    static SERIAL: Mutex<()> = Mutex::new(());

    // One test: the slots are process-wide.
    #[test]
    fn pieces_become_one_share_and_a_blank_one_is_dropped() {
        let _g = lock(&SERIAL);
        begin(Some("  look ".into()), Some("@a:x.org\t!r:x.org".into()));
        add_file("/cache/1/a.png".into(), Some("image/png".into()), "a.png".into());
        add_file("/cache/1/b.pdf".into(), Some(String::new()), "b.pdf".into());
        assert!(finish() && waiting());
        let got = take().unwrap();
        assert_eq!(got.draft.text.as_deref(), Some("look"));
        assert_eq!(got.draft.attachments.len(), 2);
        assert_eq!(got.names, ["a.png", "b.pdf"]);
        assert_eq!(got.shortcut.as_deref(), Some("@a:x.org\t!r:x.org"));
        assert!(take().is_none());
        begin(Some("   ".into()), Some(String::new()));
        assert!(!finish() && !waiting(), "nothing to share");
        assert!(!finish(), "no share under way");
    }

    #[test]
    fn two_shares_building_at_once_stay_apart() {
        // Same process-wide slots as above: run after it has drained READY.
        let _g = lock(&SERIAL);
        let _ = take();
        let (a, b) = (std::sync::mpsc::channel::<()>(), std::sync::mpsc::channel::<()>());
        let one = thread::spawn(move || {
            begin(Some("one".into()), None);
            add_file("/c/1/a.png".into(), None, "a.png".into());
            a.0.send(()).unwrap();
            b.1.recv().unwrap(); // the second share begins and adds its file meanwhile
            finish();
        });
        a.1.recv().unwrap();
        begin(Some("two".into()), None);
        add_file("/c/2/b.png".into(), None, "b.png".into());
        b.0.send(()).unwrap();
        one.join().unwrap();
        assert!(finish());
        let got = take().unwrap();
        assert_eq!((got.draft.text.as_deref(), got.names.as_slice()), (Some("two"), ["b.png".to_string()].as_slice()));
    }
}

/// JNI entry points of `net.meskatech.gnobbi.Native` for a share (see packaging/android).
#[cfg(target_os = "android")]
mod android {
    use jni::{errors::LogErrorAndDefault, objects::{JClass, JString}, Env, EnvUnowned};

    fn text(env: &mut Env, s: &JString) -> jni::errors::Result<Option<String>> {
        Ok(if s.is_null() { None } else { Some(s.try_to_string(env)?) })
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeShareBegin<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, body: JString<'l>, shortcut: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            super::begin(text(env, &body)?, text(env, &shortcut)?);
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeShareFile<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, path: JString<'l>, mime: JString<'l>, name: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            super::add_file(text(env, &path)?.unwrap_or_default(), text(env, &mime)?, text(env, &name)?.unwrap_or_default());
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeShareEnd<'l>(_: EnvUnowned<'l>, _: JClass<'l>) {
        eprintln!("Gnobbi: share received accepted={}", super::finish());
    }
}
