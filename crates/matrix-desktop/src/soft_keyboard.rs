//! Android soft keyboard input. NativeActivity gives the IME no InputConnection, so Gboard falls back to raw key events,
//! which carry only what the key map has: `€ • é` and emoji were dropped. `ImeView` (Java) now owns a real InputConnection
//! and hands text and editing keys here; the egui frontend drains them each frame (`take`).
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Text(String),
    Key(Key),
    /// The system clipboard's text, from the keyboard's «Paste».
    Paste(String),
    /// The system Autofill service filled the sign-in form: (user, password), None when that field was not part of the answer.
    Autofill(Option<String>, Option<String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Backspace,
    Delete,
    Enter,
    Tab,
    Left,
    Right,
    Up,
    Down,
}

static QUEUE: Mutex<Vec<Input>> = Mutex::new(Vec::new());
type Waker = Box<dyn Fn() + Send>;
static WAKER: Mutex<Option<Waker>> = Mutex::new(None);

/// Called by the UI once: wakes the render loop when input arrives from the Java thread.
pub fn set_waker(f: impl Fn() + Send + 'static) {
    *WAKER.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(f));
}

fn push(i: Input) {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push(i);
    if let Some(w) = WAKER.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        w();
    }
}

pub fn take() -> Vec<Input> {
    std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The newest file the keyboard committed (GIF/WebP/PNG): one slot, so a stale one is never attached later after a newer one.
static CONTENT: Mutex<Option<(std::time::Instant, Vec<u8>)>> = Mutex::new(None);

/// How long a committed file waits for a focused composer; later it is dropped, so it never lands in another room.
const CONTENT_TTL: std::time::Duration = std::time::Duration::from_secs(10);

/// A file the keyboard committed (`InputConnection.commitContent`). False (nothing queued) for an unsupported mime,
/// no bytes or more than 25 MiB; the composer then treats the bytes like a pasted image (a GIF stays as it is).
pub fn content(mime: &str, bytes: Vec<u8>) -> bool {
    if !matches!(mime, "image/gif" | "image/webp" | "image/png") || bytes.is_empty() || bytes.len() > crate::composer_image::MAX_IMAGE_BYTES {
        return false;
    }
    *CONTENT.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), bytes));
    if let Some(w) = WAKER.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        w();
    }
    true
}

pub fn take_content() -> Option<Vec<u8>> {
    take_content_at(std::time::Instant::now())
}

fn take_content_at(now: std::time::Instant) -> Option<Vec<u8>> {
    let (at, bytes) = CONTENT.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    (now.saturating_duration_since(at) <= CONTENT_TTL).then_some(bytes)
}

pub fn text(s: &str) {
    if !s.is_empty() {
        push(Input::Text(s.to_owned()));
    }
}

pub fn paste(s: &str) {
    if !s.is_empty() {
        push(Input::Paste(s.to_owned()));
    }
}

pub fn autofill(user: Option<String>, password: Option<String>) {
    if user.is_some() || password.is_some() {
        push(Input::Autofill(user, password));
    }
}

/// `android.view.KeyEvent` code of a key press that the soft keyboard sends outside the text (others are ignored).
pub fn key_from_android(code: i32) -> Option<Key> {
    Some(match code {
        67 => Key::Backspace,
        112 => Key::Delete,
        66 | 160 => Key::Enter,
        61 => Key::Tab,
        21 => Key::Left,
        22 => Key::Right,
        19 => Key::Up,
        20 => Key::Down,
        _ => return None,
    })
}

pub fn key(code: i32) {
    if let Some(k) = key_from_android(code) {
        push(Input::Key(k));
    }
}

#[cfg(target_os = "android")]
mod android {
    use jni::{errors::LogErrorAndDefault, objects::{JClass, JString}, EnvUnowned};

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnText<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, s: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            super::text(&s.try_to_string(env)?);
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnPaste<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, s: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            super::paste(&s.try_to_string(env)?);
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnAutofill<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, user: JString<'l>, password: JString<'l>) {
        env.with_env(|env| -> jni::errors::Result<()> {
            let mut get = |s: &JString<'l>| if s.is_null() { Ok(None) } else { s.try_to_string(env).map(Some) };
            let user = get(&user)?;
            super::autofill(user, get(&password)?);
            Ok(())
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnContent<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, mime: JString<'l>, bytes: jni::objects::JByteArray<'l>) -> jni::sys::jboolean {
        env.with_env(|env| -> jni::errors::Result<bool> {
            if mime.is_null() || bytes.is_null() {
                return Ok(false);
            }
            // Cheap length check first: the Java side already caps at 25 MiB, but a bigger array is never copied.
            if env.get_array_length(&bytes)? as usize > crate::composer_image::MAX_IMAGE_BYTES {
                return Ok(false);
            }
            Ok(super::content(&mime.try_to_string(env)?, env.convert_byte_array(&bytes)?))
        })
        .resolve::<LogErrorAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_net_meskatech_gnobbi_Native_nativeOnKey<'l>(_: EnvUnowned<'l>, _: JClass<'l>, code: i32) {
        super::key(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test: the queue is a process global.
    #[test]
    fn non_ascii_commits_reach_the_ui_unchanged_and_editing_keys_are_mapped() {
        take();
        for s in ["€", "•", "é", "perché", "👍", "👨‍👩‍👧"] {
            text(s);
        }
        text("");
        key(67);
        key(66);
        key(999);
        paste("");
        paste("da\nfuori");
        let got = take();
        assert_eq!(got.len(), 9);
        assert_eq!(got[8], Input::Paste("da\nfuori".into()));
        assert_eq!(got[0], Input::Text("€".into()));
        assert_eq!(got[4], Input::Text("👍".into()));
        assert_eq!(got[5], Input::Text("👨‍👩‍👧".into()));
        assert_eq!(got[6], Input::Key(Key::Backspace));
        assert_eq!(got[7], Input::Key(Key::Enter));
        assert!(take().is_empty());
        autofill(None, None);
        autofill(Some("@a:b.c".into()), None);
        autofill(None, Some("pässwörd".into()));
        assert_eq!(take(), vec![Input::Autofill(Some("@a:b.c".into()), None), Input::Autofill(None, Some("pässwörd".into()))]);
    }

    #[test]
    fn keyboard_content_is_checked_kept_as_bytes_and_expires() {
        take_content();
        let max = crate::composer_image::MAX_IMAGE_BYTES;
        assert!(!content("image/gif", vec![]));
        assert!(!content("image/jpeg", vec![1]));
        assert!(!content("", vec![1]));
        assert!(!content("image/png", vec![0; max + 1]));
        assert_eq!(take_content(), None);
        assert!(content("image/png", vec![0; max]));
        assert_eq!(take_content().map(|b| b.len()), Some(max));
        assert!(content("image/webp", vec![1]));
        assert!(content("image/gif", b"GIF89a".to_vec()));
        assert_eq!(take_content(), Some(b"GIF89a".to_vec()));
        assert_eq!(take_content(), None);

        // Expiry lives in the same test: both share the process-wide CONTENT slot.
        assert!(content("image/gif", b"GIF89a".to_vec()));
        assert_eq!(take_content_at(std::time::Instant::now() + CONTENT_TTL + std::time::Duration::from_secs(1)), None);
        assert_eq!(take_content(), None); // the stale one is gone, not kept
    }
}
