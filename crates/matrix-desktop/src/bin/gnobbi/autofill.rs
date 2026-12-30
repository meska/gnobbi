//! Android Autofill of the sign-in form. The egui fields are not Views, so `ImeView` (Java) hosts two virtual ones and this
//! module tells it which field has the focus and where, when «Sign in» was pressed (values, for the save offer) and when the
//! form is gone (commit after a sign-in, cancel otherwise). What the service fills comes back as `soft_keyboard::Input::Autofill`.
//! Values never go to a log. The state machine is plain data; only `send` talks to Java.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]
use std::sync::Mutex;

pub const USER: i32 = 1;
pub const PASSWORD: i32 = 2;

/// Rectangles in window pixels: left, top, right, bottom of the user field then of the password field.
pub type Rects = [i32; 8];

#[derive(Debug, PartialEq)]
pub enum Call {
    Field(i32, Rects),
    Values(String, String),
    End(bool),
    /// The focused field holds a secret, or not: the keyboard gets a password input type.
    Secret(bool),
}

#[derive(Default)]
struct State {
    field: i32,
    rects: Rects,
    /// The form was drawn since the last frame start.
    shown: bool,
    /// A session was started: the service must hear the end.
    active: bool,
    submitted: bool,
}

static STATE: Mutex<State> = Mutex::new(State { field: 0, rects: [0; 8], shown: false, active: false, submitted: false });

impl State {
    /// The form is drawn: the field with the focus (0 none) and the rectangles. Tells Java only what changed.
    fn frame(&mut self, field: i32, rects: Rects) -> Option<Call> {
        self.shown = true;
        if (field, rects) == (self.field, self.rects) || (field == 0 && !self.active) {
            return None;
        }
        (self.field, self.rects) = (field, rects);
        self.active |= field != 0;
        Some(Call::Field(field, rects))
    }

    fn submit(&mut self, user: &str, password: &str) -> Option<Call> {
        self.submitted = self.active;
        self.active.then(|| Call::Values(user.to_owned(), password.to_owned()))
    }

    /// Start of a frame: a form that was not drawn in the one before is gone.
    fn tick(&mut self) -> Option<Call> {
        let gone = !std::mem::take(&mut self.shown) && self.active;
        if !gone {
            return None;
        }
        let commit = std::mem::take(&mut self.submitted);
        *self = State::default();
        Some(Call::End(commit))
    }
}

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// What changed for the keyboard: `None` (no field) sends nothing and forgets, so the next focus is always told.
fn secret_change(last: &mut Option<bool>, now: Option<bool>) -> Option<Call> {
    (std::mem::replace(last, now) != now).then_some(now).flatten().map(Call::Secret)
}

/// Each frame: whether the focused text field is a secret.
pub fn secret_field(now: Option<bool>) {
    static LAST: Mutex<Option<bool>> = Mutex::new(None);
    let call = secret_change(&mut LAST.lock().unwrap_or_else(|e| e.into_inner()), now);
    call.map(send);
}

pub fn frame(field: i32, rects: Rects) {
    let call = state().frame(field, rects);
    call.map(send);
}

pub fn keep() {
    state().shown = true;
}

pub fn submit(user: &str, password: &str) {
    let call = state().submit(user, password);
    call.map(send);
}

pub fn tick() {
    let call = state().tick();
    call.map(send);
}

#[cfg(not(target_os = "android"))]
fn send(_: Call) {}

#[cfg(target_os = "android")]
fn send(call: Call) {
    use jni::{jni_sig, jni_str, objects::JObject, JValue};
    let (Ok(vm_ctx), Some(app)) = (std::panic::catch_unwind(ndk_context::android_context), crate::ANDROID_APP.get()) else { return };
    // SAFETY: as in location::platform::request.
    let vm = unsafe { jni::JavaVM::from_raw(vm_ctx.vm().cast()) };
    let res = vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        // SAFETY: the activity is a global ref owned by android-activity; JObject has no Drop and is not kept.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        match call {
            Call::Field(id, rects) => {
                let array = env.new_int_array(8)?;
                array.set_region(env, 0, &rects)?;
                env.call_method(&activity, jni_str!("autofillField"), jni_sig!("(I[I)V"), &[JValue::Int(id), JValue::from(&array)])?;
            }
            Call::Values(user, password) => {
                let (user, password) = (env.new_string(user)?, env.new_string(password)?);
                env.call_method(&activity, jni_str!("autofillValues"), jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"), &[JValue::from(&user), JValue::from(&password)])?;
            }
            Call::Secret(secret) => {
                env.call_method(&activity, jni_str!("imeSecret"), jni_sig!("(Z)V"), &[JValue::Bool(secret)])?;
            }
            Call::End(commit) => {
                env.call_method(&activity, jni_str!("autofillEnd"), jni_sig!("(Z)V"), &[JValue::Bool(commit)])?;
            }
        }
        Ok(())
    });
    if let Err(e) = res {
        log::warn!("gnobbi autofill: {e:?}"); // the error, never the values
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rects = [10, 100, 300, 160, 10, 200, 300, 260];

    #[test]
    fn the_keyboard_hears_about_secret_fields_on_focus_and_change() {
        let mut last = None;
        assert_eq!(secret_change(&mut last, None), None);
        assert_eq!(secret_change(&mut last, Some(true)), Some(Call::Secret(true)));
        assert_eq!(secret_change(&mut last, Some(true)), None);
        assert_eq!(secret_change(&mut last, Some(false)), Some(Call::Secret(false)));
        assert_eq!(secret_change(&mut last, None), None);
        assert_eq!(secret_change(&mut last, Some(false)), Some(Call::Secret(false)), "told again after a focus loss");
    }

    #[test]
    fn a_session_starts_with_the_first_focus_and_follows_changes_only() {
        let mut s = State::default();
        assert_eq!(s.frame(0, R), None); // nothing focused, nothing started: the service is not bothered
        assert_eq!(s.frame(USER, R), Some(Call::Field(USER, R)));
        assert_eq!(s.frame(USER, R), None);
        let moved = [10, 90, 300, 150, 10, 190, 300, 250];
        assert_eq!(s.frame(USER, moved), Some(Call::Field(USER, moved)));
        assert_eq!(s.frame(PASSWORD, moved), Some(Call::Field(PASSWORD, moved)));
        assert_eq!(s.frame(0, moved), Some(Call::Field(0, moved))); // the server field: the user left both
    }

    #[test]
    fn the_form_going_away_after_sign_in_commits_otherwise_cancels() {
        let mut s = State::default();
        s.frame(PASSWORD, R);
        assert_eq!(s.tick(), None); // drawn this frame
        assert_eq!(s.submit("u", "p"), Some(Call::Values("u".into(), "p".into())));
        s.frame(PASSWORD, R); // failed sign-in: the form stays
        assert_eq!(s.tick(), None);
        assert_eq!(s.tick(), Some(Call::End(true))); // not drawn any more: signed in
        assert_eq!(s.tick(), None);

        s.frame(USER, R);
        assert_eq!(s.tick(), None);
        assert_eq!(s.tick(), Some(Call::End(false))); // left without signing in
    }

    #[test]
    fn nothing_is_sent_without_a_session() {
        let mut s = State::default();
        assert_eq!(s.submit("u", "p"), None);
        assert_eq!(s.tick(), None);
    }
}
