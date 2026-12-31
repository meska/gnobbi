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

/// What the UI shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Idle,
    Available { version: String },
    /// `total` is `None` when the size is not known.
    Downloading { received: u64, total: Option<u64> },
    /// Every byte is here: hash, signature and self-test are running.
    Verifying,
    /// Downloaded and verified: the next press installs.
    Ready,
    /// Installing.
    Working,
    /// One line, already localized.
    Error(String),
}

pub fn status() -> Status {
    status_of(&shared_state())
}

fn status_of(state: &Mutex<stage::UpdateState>) -> Status {
    let s = state.lock().unwrap_or_else(|e| e.into_inner());
    if s.working {
        return match s.progress {
            Some((received, Some(total))) if received >= total => Status::Verifying,
            Some((received, total)) => Status::Downloading { received, total },
            None => Status::Working,
        };
    }
    match (&s.error, ready_of(&s), &s.available, &s.check_error) {
        (Some(line), ..) => Status::Error(line.clone()),
        (_, Some(_), ..) => Status::Ready,
        (_, _, Some(o), _) => Status::Available { version: o.version.clone() },
        (.., Some(line)) => Status::Error(line.clone()),
        _ => Status::Idle,
    }
}

/// The downloaded build, unless a newer one is on offer.
fn ready_of(s: &stage::UpdateState) -> Option<&stage::Ready> {
    s.ready.as_ref().filter(|r| s.available.as_ref().is_none_or(|o| o.build == r.build))
}

/// After an error the offer is still there: the row keeps «Update» next to the line (e.g. «allow installs», installer closed).
pub fn retryable() -> bool {
    retryable_of(&shared_state())
}

fn retryable_of(state: &Mutex<stage::UpdateState>) -> bool {
    let s = state.lock().unwrap_or_else(|e| e.into_inner());
    (s.available.is_some() || ready_of(&s).is_some()) && !s.working
}

#[derive(Debug, PartialEq, Eq)]
enum Job {
    Download(check::Offer),
    Apply(stage::Ready),
}

/// What a press means now: install what is downloaded, else download the offer. `None` while a job runs.
fn take_job(state: &Mutex<stage::UpdateState>) -> Option<Job> {
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    if s.working {
        return None;
    }
    let job = match ready_of(&s) {
        Some(r) => Job::Apply(r.clone()),
        None => Job::Download(s.available.clone()?),
    };
    (s.working, s.error) = (true, None);
    s.progress = match &job {
        Job::Download(o) => Some((0, (o.size > 0).then_some(o.size))),
        Job::Apply(_) => None,
    };
    Some(job)
}

/// A download installs nothing and needs no lock; an install runs only with it.
fn run_job<L>(
    state: &Mutex<stage::UpdateState>,
    job: Job,
    lock: impl Fn() -> Option<L>,
    stage: impl FnOnce(&check::Offer) -> Result<stage::Ready, String>,
    install: impl FnOnce(stage::Ready) -> Result<std::convert::Infallible, String>,
) {
    // `unusable`: the build whose file is thrown away, so the next press downloads it again.
    let (error, unusable) = match job {
        Job::Download(offer) => {
            let error = stage(&offer).err();
            let refused = error.is_some().then_some(offer.build);
            (error, refused)
        }
        Job::Apply(ready) => {
            let line = install_locked(lock, || install(ready.clone()));
            let gone = install::reverify(&ready.path, &ready).is_err().then_some(ready.build);
            // Android: the system installer is open, which is no failure.
            (Some(line).filter(|l| l.as_str() != crate::i18n::t("Update ready to install")), gone)
        }
    };
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = s.ready.take_if(|r| Some(r.build) == unusable) {
        let _ = std::fs::remove_file(r.path);
    }
    (s.working, s.progress, s.error) = (false, None, error);
}

/// The press on the update control: «Update» downloads and verifies, «Restart to update» installs (and restarts),
/// «Retry» repeats whichever failed. Runs in a background thread (the UI never blocks); any failure leaves the
/// running build untouched and becomes `Status::Error`.
/// `lock` is `matrix_engine::lock_for_update` (see `install_locked`): nothing installs without it.
pub fn start_update<L>(dirs: AppDirs, lock: impl Fn() -> Option<L> + Send + 'static) {
    let state = shared_state();
    let Some(job) = take_job(&state) else { return };
    let channel = channel::detect_channel(&channel::Env::from_process());
    let finish = state.clone();
    let spawned = std::thread::Builder::new().name("update-apply".into()).spawn(move || {
        run_job(
            &state,
            job,
            lock,
            |offer| {
                let ready = scheduler::stage(&dirs, &state, &channel, offer)?;
                install::verify_staged(&channel, &ready).map(|()| ready)
            },
            |ready| install::install_and_restart(&dirs, &channel, &ready),
        );
    });
    if spawned.is_err() {
        let mut s = finish.lock().unwrap_or_else(|e| e.into_inner());
        (s.working, s.progress, s.error) = (false, None, Some(install::failed("")));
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

/// `lock` closes every send path if nothing is being sent (`None` = busy or unknown: no update). It is held
/// through `install`, so nothing can start between the check and the exit, and it is released if `install` fails.
pub fn install_locked<L>(lock: impl Fn() -> Option<L>, install: impl FnOnce() -> Result<std::convert::Infallible, String>) -> String {
    let held = lock();
    install_unless_unsent(held.is_none(), install)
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
    fn simple_states() {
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

    fn ready(path: std::path::PathBuf) -> stage::Ready {
        stage::Ready { version: "1".into(), build: 9, size: 3, sha256: verify::sha256_file(&path).unwrap(), path }
    }

    fn apk(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("gnobbi-job-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("gnobbi-9.apk");
        std::fs::write(&path, b"apk").unwrap();
        path
    }

    fn never(_: stage::Ready) -> Result<std::convert::Infallible, String> {
        panic!("installed without a press on «Restart to update»")
    }

    #[test]
    fn download_states_then_ready() {
        let st = Mutex::new(stage::UpdateState { available: Some(offer()), working: true, ..Default::default() });
        st.lock().unwrap().progress = Some((0, Some(10)));
        assert_eq!(status_of(&st), Status::Downloading { received: 0, total: Some(10) });
        st.lock().unwrap().progress = Some((4, None));
        assert_eq!(status_of(&st), Status::Downloading { received: 4, total: None });
        st.lock().unwrap().progress = Some((10, Some(10)));
        assert_eq!(status_of(&st), Status::Verifying);
        st.lock().unwrap().progress = None;
        assert_eq!(status_of(&st), Status::Working, "installing");
        let path = apk("states");
        { let mut s = st.lock().unwrap(); (s.working, s.ready) = (false, Some(ready(path))); }
        assert_eq!(status_of(&st), Status::Ready);
        st.lock().unwrap().available = Some(check::Offer { build: 10, ..offer() });
        assert!(matches!(status_of(&st), Status::Available { .. }), "a newer offer is downloaded again");
    }

    #[test]
    fn the_press_downloads_only_and_the_next_one_installs() {
        let path = apk("press");
        let st = Mutex::new(stage::UpdateState { available: Some(offer()), ..Default::default() });
        let job = take_job(&st).unwrap();
        assert_eq!(status_of(&st), Status::Downloading { received: 0, total: Some(1) });
        assert!(take_job(&st).is_none(), "one job at a time");
        let staged = ready(path.clone());
        // A message still being sent does not stop a download.
        run_job(&st, job, || None::<()>, |_| { st.lock().unwrap().ready = Some(staged.clone()); Ok(staged.clone()) }, never);
        assert_eq!((status_of(&st), st.lock().unwrap().progress), (Status::Ready, None));

        // Restart with something unsent: postponed, the download is kept.
        let job = take_job(&st).unwrap();
        assert_eq!(job, Job::Apply(staged.clone()));
        assert_eq!(status_of(&st), Status::Working);
        run_job(&st, job, || None::<()>, |_| panic!("downloaded again"), never);
        assert_eq!(status_of(&st), Status::Error("Update postponed: message not sent".into()));
        assert!(retryable_of(&st));
        assert_eq!(take_job(&st), Some(Job::Apply(staged)), "retry installs, it does not download");
    }

    #[test]
    fn a_failed_download_or_check_of_the_file_is_one_line_and_retry_downloads_again() {
        let path = apk("fail");
        let st = Mutex::new(stage::UpdateState { available: Some(offer()), ..Default::default() });
        let staged = ready(path.clone());
        let job = take_job(&st).unwrap();
        // Staged, then refused (signature): the file goes and nothing is offered for install.
        run_job(&st, job, || Some(()), |_| { st.lock().unwrap().ready = Some(staged); Err("Update failed: error".into()) }, never);
        assert_eq!(status_of(&st), Status::Error("Update failed: error".into()));
        assert!(retryable_of(&st) && st.lock().unwrap().ready.is_none() && !path.exists());
        assert_eq!(take_job(&st), Some(Job::Download(offer())));
    }

    #[test]
    fn a_failed_install_of_an_altered_file_downloads_again() {
        let path = apk("altered");
        let st = Mutex::new(stage::UpdateState { available: Some(offer()), ready: Some(ready(path.clone())), ..Default::default() });
        let job = take_job(&st).unwrap();
        std::fs::write(&path, b"evil").unwrap();
        run_job(&st, job, || Some(()), |_| panic!("download"), |r| Err(install::install_apk(&r, |_| panic!("installer"))));
        assert!(matches!(status_of(&st), Status::Error(_)));
        assert_eq!(take_job(&st), Some(Job::Download(offer())));
    }

    /// Android: the system installer opened is no error; «allow installs» is a line with «Retry».
    #[test]
    fn android_installer_opened_keeps_the_button_and_permission_asks_to_retry() {
        use super::android::{OPENED, PERMISSION};
        let path = apk("android");
        let staged = ready(path);
        let st = Mutex::new(stage::UpdateState { available: Some(offer()), ready: Some(staged.clone()), ..Default::default() });
        for (code, want) in [(PERMISSION, Status::Error("Allow installs from Gnobbi, then update again".into())), (OPENED, Status::Ready)] {
            let job = take_job(&st).unwrap();
            assert_eq!(job, Job::Apply(staged.clone()), "same build: the staged APK is reused, no new download");
            run_job(&st, job, || Some(()), |_| panic!("download"), |r| Err(install::install_apk(&r, |_| code)));
            assert_eq!(status_of(&st), want);
        }
    }
}
