//! In-app update (Linux AppImage, Windows portable, macOS Developer ID app, Android `direct` APK). One file per card; no GUI here.
mod android;
pub mod channel;
pub mod label;
pub mod check;
pub mod github;
pub mod scheduler;
pub mod verify;
pub mod startup;
pub mod stage;
pub mod install;
pub mod helper;
pub mod macos;
#[cfg(all(test, unix))]
mod stage_tests;
#[cfg(test)]
mod startup_tests;
#[cfg(test)]
mod install_tests;
#[cfg(test)]
mod helper_tests;


use crate::{AppDirs, Preferences};
use std::sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, Ordering}};

pub const DEFAULT_UPDATE_BASE: &str = "https://gnobbi.meskatech.net/download/";

/// Download base with exactly one trailing slash: `update_base` from settings, else the default.
pub fn effective_base(prefs: &Preferences) -> String {
    let base = prefs.update_base.as_deref().unwrap_or(DEFAULT_UPDATE_BASE);
    format!("{}/", base.trim().trim_end_matches('/'))
}

/// True when this build updates itself (`Channel::self_updates`); decided once. The Android Play build is the case that says no.
pub fn self_updates() -> bool {
    static YES: OnceLock<bool> = OnceLock::new();
    *YES.get_or_init(|| channel::detect_channel(&channel::Env::from_process()).self_updates())
}

/// True when the Microsoft Store updates this build (Windows package identity); the in-app updater UI is hidden.
pub fn store_managed() -> bool {
    matches!(channel::detect_channel(&channel::Env::from_process()), channel::Channel::WindowsStore)
}

/// The one state shared by the scheduler (writes `ready`) and the UI (reads it).
pub fn shared_state() -> Arc<Mutex<stage::UpdateState>> {
    static STATE: OnceLock<Arc<Mutex<stage::UpdateState>>> = OnceLock::new();
    STATE.get_or_init(Default::default).clone()
}

static LATER: AtomicBool = AtomicBool::new(false);

/// «Più tardi»: hides dot and row until the next start (never persisted).
pub fn dismiss_indicator() {
    LATER.store(true, Ordering::Relaxed);
}

/// Version to announce: only a staged build, and not after «Più tardi».
pub fn indicator(state: &Mutex<stage::UpdateState>) -> Option<String> {
    let s = state.lock().unwrap_or_else(|e| e.into_inner());
    let version = s.ready.as_ref().map(|r| &r.version).or(s.available.as_ref().map(|o| &o.version));
    version.filter(|_| !LATER.load(Ordering::Relaxed)).cloned()
}

/// What the UI shows: one of four simple states.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Idle,
    Available { version: String },
    Working,
    /// One line, already localized.
    Error(String),
}

pub fn status() -> Status {
    status_of(&shared_state())
}

fn status_of(state: &Mutex<stage::UpdateState>) -> Status {
    let s = state.lock().unwrap_or_else(|e| e.into_inner());
    match (&s.error, s.working, &s.available, &s.check_error) {
        (_, true, ..) => Status::Working,
        (Some(line), ..) => Status::Error(line.clone()),
        (_, _, Some(o), _) => Status::Available { version: o.version.clone() },
        (.., Some(line)) => Status::Error(line.clone()),
        _ => Status::Idle,
    }
}

/// After an error the offer is still there: the row keeps «Update» next to the line (e.g. «allow installs», installer closed).
pub fn retryable() -> bool {
    retryable_of(&shared_state())
}

fn retryable_of(state: &Mutex<stage::UpdateState>) -> bool {
    let s = state.lock().unwrap_or_else(|e| e.into_inner());
    s.available.is_some() && !s.working
}

/// The APK staged by a previous click, if it is the offered build and still verifies (size, hash): no new download.
fn staged_apk(state: &Mutex<stage::UpdateState>, channel: &channel::Channel, offer: &check::Offer) -> Option<stage::Ready> {
    let ready = state.lock().unwrap_or_else(|e| e.into_inner()).ready.clone()?;
    (matches!(channel, channel::Channel::AndroidDirect) && ready.build == offer.build && install::reverify(&ready.path, &ready).is_ok()).then_some(ready)
}

/// «Aggiorna»: downloads, verifies and installs in a background thread (the UI never blocks), then
/// restarts the app. Any failure leaves the running build untouched and becomes `Status::Error`.
/// `lock` is `matrix_engine::lock_for_update` (see `stage_then_install`): nothing installs without it.
pub fn start_update<L>(dirs: AppDirs, lock: impl Fn() -> Option<L> + Send + 'static) {
    let state = shared_state();
    let Some(offer) = ({
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        let offer = s.available.clone().filter(|_| !s.working);
        if offer.is_some() {
            (s.working, s.error) = (true, None);
        }
        offer
    }) else { return };
    let channel = channel::detect_channel(&channel::Env::from_process());
    let finish = state.clone();
    let spawned = std::thread::Builder::new().name("update-apply".into()).spawn(move || {
        let line = stage_then_install(
            lock,
            || staged_apk(&state, &channel, &offer).map_or_else(|| scheduler::stage(&dirs, &state, &channel, &offer), Ok),
            |ready| install::install_and_restart(&dirs, &channel, &ready),
        );
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        (s.working, s.error) = (false, Some(line));
    });
    if spawned.is_err() {
        let mut s = finish.lock().unwrap_or_else(|e| e.into_inner());
        (s.working, s.error) = (false, Some(install::failed("")));
    }
}

/// The announced version of the shared state, for the UI.
pub fn announced() -> Option<String> {
    indicator(&shared_state())
}

/// Row text and screen-reader label; the project's one-line rule keeps both short.
pub fn indicator_row(version: &str) -> String {
    crate::i18n::t("Update available · {version}").replace("{version}", version)
}
pub fn indicator_label(version: &str) -> String {
    crate::i18n::t("Update available, version {version}").replace("{version}", version)
}

/// Line for a stored outcome; `version` is the running one (the new build, or the restored one).
pub fn outcome_line(result: &str, version: &str) -> String {
    match result {
        startup::OUTCOME_UPDATED => crate::i18n::t("Updated to {version}").replace("{version}", version),
        startup::OUTCOME_RESTORED => crate::i18n::t("Update failed: restored {version}").replace("{version}", version),
        _ => crate::i18n::t("Update failed: error").into(),
    }
}

/// «Aggiorna ora»: `install` runs only with nothing unsent; the returned line is what the drawer shows.
pub fn install_unless_unsent(unsent: bool, install: impl FnOnce() -> Result<std::convert::Infallible, String>) -> String {
    if unsent {
        return crate::i18n::t("Update postponed: message not sent").into();
    }
    match install() {
        Err(line) => line,
        Ok(never) => match never {},
    }
}

/// `lock` closes every send path if nothing is being sent (`None` = busy or unknown: no update). It is tried
/// at the click (nothing is downloaded otherwise) and again after the download; that second lock is held
/// through `install`, so nothing can start between the check and the exit, and it is released if `install` fails.
pub fn stage_then_install<R, L>(
    lock: impl Fn() -> Option<L>,
    stage: impl FnOnce() -> Result<R, String>,
    install: impl FnOnce(R) -> Result<std::convert::Infallible, String>,
) -> String {
    let busy = lock().is_none(); // the probe's lock is dropped here: the gate is not held during the download
    install_unless_unsent(busy, || {
        let staged = stage()?;
        let held = lock();
        let line = install_unless_unsent(held.is_none(), || install(staged));
        drop(held);
        Err(line)
    })
}

/// `BUILD_INFO.build` as a number; `None` for «sconosciuto» or anything non-numeric.
pub fn build_number(build: &str) -> Option<u64> {
    build.trim().parse().ok()
}

#[cfg(test)]
mod prefs_tests {
    use super::*;

    #[test]
    fn effective_base_default_override_and_slash() {
        let mut p = Preferences::default();
        assert_eq!(effective_base(&p), DEFAULT_UPDATE_BASE);
        p.update_base = Some("http://192.0.2.17:8080/dl".into());
        assert_eq!(effective_base(&p), "http://192.0.2.17:8080/dl/");
        p.update_base = Some("http://lan/dl///".into());
        assert_eq!(effective_base(&p), "http://lan/dl/");
    }

    #[test]
    fn indicator_needs_ready_and_not_later() {
        let st = Mutex::new(stage::UpdateState::default());
        assert_eq!(indicator(&st), None);
        st.lock().unwrap().ready = Some(stage::Ready { version: "1.2.3".into(), build: 9, path: "x".into(), size: 1, sha256: String::new() });
        assert_eq!(indicator(&st).as_deref(), Some("1.2.3"));
        dismiss_indicator();
        assert_eq!(indicator(&st), None);
        assert_eq!(indicator_row("1.2.3"), "Update available · 1.2.3");
        assert_eq!(indicator_label("1.2.3"), "Update available, version 1.2.3");
    }

    #[test]
    fn outcome_lines_and_take_once() {
        assert_eq!(outcome_line("updated", "1.2.3"), "Updated to 1.2.3");
        assert_eq!(outcome_line("restored", "1.2.2"), "Update failed: restored 1.2.2");
    }

    #[test]
    fn build_number_parses_digits_only() {
        assert_eq!(build_number("1234"), Some(1234));
        assert_eq!(build_number("sconosciuto"), None);
        assert_eq!(build_number(""), None);
        assert!(build_number(crate::build_info::BUILD_INFO.build).is_some() || crate::build_info::BUILD_INFO.build == "sconosciuto");
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;

    fn offer() -> check::Offer {
        check::Offer { version: "0.1.0-nightly.1.9".into(), build: 9, url: "u".into(), sha256: String::new(), size: 1 }
    }

    #[test]
    fn four_simple_states() {
        let st = Mutex::new(stage::UpdateState::default());
        assert_eq!(status_of(&st), Status::Idle);
        st.lock().unwrap().available = Some(offer());
        assert_eq!(status_of(&st), Status::Available { version: "0.1.0-nightly.1.9".into() });
        st.lock().unwrap().error = Some("Update failed: error".into());
        assert_eq!(status_of(&st), Status::Error("Update failed: error".into()));
        st.lock().unwrap().working = true;
        assert_eq!(status_of(&st), Status::Working);
    }

    /// A failed background check shows a line, a good one clears it; an offer still wins over it.
    #[test]
    fn failed_check_shows_a_line_not_silence() {
        let st = Mutex::new(stage::UpdateState::default());
        st.lock().unwrap().check_error = Some("Update failed: error".into());
        assert_eq!(status_of(&st), Status::Error("Update failed: error".into()));
        st.lock().unwrap().available = Some(offer());
        assert!(matches!(status_of(&st), Status::Available { .. }));
    }

    /// «allow installs» and «installer closed» end as error lines: the offer stays and so does «Update».
    #[test]
    fn update_can_start_again_after_permission_and_opened() {
        use super::android::{OPENED, PERMISSION};
        let root = std::env::temp_dir().join(format!("gnobbi-retry-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("gnobbi-9.apk");
        std::fs::write(&path, b"apk").unwrap();
        let ready = stage::Ready { version: "1".into(), build: 9, path: path.clone(), size: 3, sha256: verify::sha256_file(&path).unwrap() };
        let st = Mutex::new(stage::UpdateState { available: Some(check::Offer { build: 9, ..offer() }), ready: Some(ready.clone()), ..Default::default() });
        for (code, line) in [(PERMISSION, "Allow installs from Gnobbi, then update again"), (OPENED, "Update ready to install")] {
            let got = install::install_apk(&ready, |_| code);
            assert_eq!(got, line);
            { let mut s = st.lock().unwrap(); (s.working, s.error) = (false, Some(got)); }
            assert!(matches!(status_of(&st), Status::Error(_)));
            assert!(retryable_of(&st), "«Update» stays pressable");
            let again = staged_apk(&st, &channel::Channel::AndroidDirect, &offer());
            assert_eq!(again.as_ref(), Some(&ready), "same build: the staged APK is reused, no new download");
        }
        assert!(staged_apk(&st, &channel::Channel::AndroidDirect, &check::Offer { build: 10, ..offer() }).is_none());
        std::fs::write(&path, b"evil").unwrap();
        assert!(staged_apk(&st, &channel::Channel::AndroidDirect, &offer()).is_none(), "altered APK is not reused");
        let _ = std::fs::remove_dir_all(root);
    }
}
