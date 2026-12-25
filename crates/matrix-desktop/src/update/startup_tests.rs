use super::startup::*;
use crate::{AppDirs, Preferences};
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("gnobbi-startup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Env { dirs: AppDirs, target: PathBuf, prev: PathBuf }

fn env(name: &str) -> Env {
    let root = tmp(name);
    let dirs = AppDirs { config: root.join("config"), data: root.join("data"), cache: root.join("cache") };
    let target = root.join("gnobbi.AppImage");
    let prev = root.join("gnobbi.AppImage.prev");
    std::fs::write(&target, "new").unwrap();
    std::fs::write(&prev, "old").unwrap();
    Env { dirs, target, prev }
}

fn marker(e: &Env) -> PathBuf { e.dirs.data.join(MARKER) }
fn pend(e: &Env, to: u64, attempts: u64) {
    write_pending(&e.dirs, &Pending { from_build: 10, to_build: to, attempts }).unwrap();
}
fn start(e: &Env, build: u64) -> StartupAction { handle_marker_with(&e.dirs, build, &e.target, &e.prev, false) }

#[test]
fn outcome_is_taken_once() {
    let e = env("take");
    save_outcome(&e.dirs, OUTCOME_UPDATED, 11).unwrap();
    assert_eq!(take_outcome(&e.dirs), Some((OUTCOME_UPDATED.into(), 11)));
    assert_eq!(take_outcome(&e.dirs), None);
}

#[test]
fn confirmed_start_clears_marker_and_prev() {
    let e = env("confirm");
    pend(&e, 11, 0);
    assert_eq!(start(&e, 11), StartupAction::Continue);
    confirm_update_for(&e.dirs, 11, &e.target);
    assert!(!marker(&e).exists() && !e.prev.exists());
    assert_eq!(std::fs::read_to_string(&e.target).unwrap(), "new");
    assert_eq!(update_outcome(&e.dirs), Some((OUTCOME_UPDATED.into(), 11)));
}

#[test]
fn three_unconfirmed_starts_restore_prev() {
    let e = env("restore");
    pend(&e, 11, 0);
    assert_eq!(start(&e, 11), StartupAction::Continue);
    assert_eq!(start(&e, 11), StartupAction::Continue);
    assert_eq!(std::fs::read_to_string(&e.target).unwrap(), "new");
    assert_eq!(start(&e, 11), StartupAction::Restored { to_build: 11 });
    assert_eq!(std::fs::read_to_string(&e.target).unwrap(), "old");
    assert!(!marker(&e).exists());
    assert_eq!(bad_builds(&e.dirs), vec![11]);
    assert_eq!(update_outcome(&e.dirs), Some((OUTCOME_RESTORED.into(), 10)));
}

#[test]
fn marker_of_a_newer_transaction_is_kept_by_an_older_build() {
    let e = env("stale");
    pend(&e, 12, 1);
    assert_eq!(start(&e, 11), StartupAction::Ignored);
    assert!(marker(&e).exists(), "an older instance cannot prove the marker obsolete");
    assert!(e.prev.exists() && bad_builds(&e.dirs).is_empty() && update_outcome(&e.dirs).is_none());
}

#[test]
fn marker_older_than_the_running_build_is_obsolete_and_removed() {
    let e = env("obsolete");
    pend(&e, 10, 1);
    assert_eq!(start(&e, 11), StartupAction::Ignored);
    assert!(!marker(&e).exists() && e.prev.exists());
}

#[test]
fn unreadable_marker_is_not_deleted() {
    let e = env("garbage");
    std::fs::create_dir_all(&e.dirs.data).unwrap();
    std::fs::write(marker(&e), b"{").unwrap();
    assert_eq!(start(&e, 11), StartupAction::Ignored);
    assert!(marker(&e).exists());
}

#[test]
fn confirm_for_another_build_changes_nothing() {
    let e = env("confirm-foreign");
    pend(&e, 12, 0);
    confirm_update_for(&e.dirs, 11, &e.target);
    assert!(marker(&e).exists() && e.prev.exists() && update_outcome(&e.dirs).is_none());
}

#[cfg(unix)]
#[test]
fn restore_needs_both_plain_files_under_the_lock() {
    let e = env("restore-symlink");
    pend(&e, 11, 2);
    std::fs::remove_file(&e.prev).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", &e.prev).unwrap();
    assert_eq!(start(&e, 11), StartupAction::Continue);
    assert_eq!(std::fs::read_to_string(&e.target).unwrap(), "new");
    assert!(marker(&e).exists() && bad_builds(&e.dirs).is_empty());
}

#[test]
fn a_failed_relaunch_after_restore_keeps_the_process_alive() {
    let e = env("relaunch");
    assert_eq!(leave_after_restore(&e.target, |_| Ok(())), Some(0));
    assert_eq!(leave_after_restore(&e.target, |_| Err(std::io::Error::other("no start"))), None);
}

#[test]
fn no_marker_and_confirm_without_marker_do_nothing() {
    let e = env("none");
    assert_eq!(start(&e, 11), StartupAction::Continue);
    confirm_update_for(&e.dirs, 11, &e.target);
    assert!(e.prev.exists() && update_outcome(&e.dirs).is_none());
}

#[test]
fn restore_failure_keeps_going() {
    let e = env("nofail");
    pend(&e, 11, 2);
    std::fs::remove_file(&e.prev).unwrap();
    std::fs::remove_file(&e.target).unwrap();
    assert_eq!(start(&e, 11), StartupAction::Continue);
    assert!(bad_builds(&e.dirs).is_empty());
}

#[test]
fn self_test_flag_is_pure() {
    let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(self_test_line(&a(&["--self-test"]), "42").as_deref(), Some("gnobbi build=42"));
    assert_eq!(self_test_line(&a(&["--signin"]), "42"), None);
    assert_eq!(self_test_line(&[], "42"), None);
}

// Reviewer probes, as written there.
#[test]
fn review_old_instance_must_not_erase_active_marker() {
    let e = env("review-old-instance");
    pend(&e, 11, 0);
    let _lock = super::install::Lock::acquire(&e.target).unwrap();
    start(&e, 10);
    assert!(marker(&e).exists(), "old instance deleted active marker despite install lock");
}
#[test]
fn review_restore_must_respect_install_lock() {
    let e = env("review-restore-lock");
    pend(&e, 11, 2);
    let _lock = super::install::Lock::acquire(&e.target).unwrap();
    start(&e, 11);
    assert_eq!(std::fs::read_to_string(&e.target).unwrap(), "new", "restore ran under another installer lock");
}
#[test]
fn review_malformed_marker_must_not_destroy_backup() {
    let e = env("review-confirm");
    pend(&e, 11, 0);
    std::fs::write(marker(&e), b"invalid").unwrap();
    confirm_update_at(&e.dirs, &e.prev);
    assert!(e.prev.exists(), "unidentified transaction deleted recovery backup");
}
#[test]
fn locked_start_does_not_count_an_attempt() {
    let e = env("locked-count");
    pend(&e, 11, 0);
    let _lock = super::install::Lock::acquire(&e.target).unwrap();
    assert_eq!(start(&e, 11), StartupAction::Continue);
    assert_eq!(pending(&e.dirs).map(|p| p.attempts), Some(0));
}

#[test]
fn add_bad_build_unions_and_keeps_the_other_keys() {
    let e = env("bad-builds");
    std::fs::create_dir_all(&e.dirs.config).unwrap();
    let path = e.dirs.config.join("settings.json");
    std::fs::write(&path, br#"{"bad_builds":[7],"update_outcome":{"result":"updated","build":31},"future":{"x":1}}"#).unwrap();
    add_bad_build(&e.dirs, 42).unwrap();
    add_bad_build(&e.dirs, 42).unwrap();
    assert_eq!(bad_builds(&e.dirs), vec![7, 42], "union, once");
    let data: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(data["update_outcome"]["build"], 31);
    assert_eq!(data["future"]["x"], 1);
    assert_eq!(update_outcome(&e.dirs), Some((OUTCOME_UPDATED.into(), 31)));
}

/// The union must read inside the transaction: with the lock busy on another writer,
/// add_bad_build must not even look at settings.json, or it would read a snapshot and write it
/// back over the one already committed. A filesystem that does not mark reads (atime) would make
/// this check mute, so the test proves that first.
// NTFS does not reliably update access times, so the "reads are marked" probe is mute there.
#[cfg(unix)]
#[test]
fn add_bad_build_does_not_read_settings_before_it_has_its_turn() {
    use std::sync::mpsc;
    use std::time::{Duration, SystemTime};
    let e = env("bad-builds-lock");
    std::fs::create_dir_all(&e.dirs.config).unwrap();
    let path = e.dirs.config.join("settings.json");
    std::fs::write(&path, br#"{"bad_builds":[7]}"#).unwrap();
    let stamp = |p: &std::path::Path| std::fs::metadata(p).unwrap().accessed().unwrap();
    // 2001: well before mtime, so even relatime marks the read.
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(978_307_200);
    let backdate = |p: &std::path::Path| {
        std::fs::File::open(p).unwrap().set_times(std::fs::FileTimes::new().set_accessed(old)).unwrap();
    };
    backdate(&path);
    let probe = stamp(&path);
    std::fs::read(&path).unwrap();
    assert!(stamp(&path) > probe, "this filesystem does not mark reads: check would be mute");

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let thread_dirs = e.dirs.clone();
    let writer = std::thread::spawn(move || {
        Preferences::update(&thread_dirs, |p| {
            entered_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            p.max_build_seen = 99;
        })
    });
    entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    // The other writer read the file on entering its own transaction: take the mark after that.
    backdate(&path);
    let mark = stamp(&path);
    // Contract: the second writer of the process waits for its turn and reads only after it.
    let waiting_dirs = e.dirs.clone();
    let waiting = std::thread::spawn(move || add_bad_build(&waiting_dirs, 42));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!waiting.is_finished(), "add_bad_build waits for the turn");
    assert_eq!(stamp(&path), mark, "settings.json read before the turn");
    release_tx.send(()).unwrap();
    writer.join().unwrap().unwrap();
    waiting.join().unwrap().unwrap();
    assert_eq!(Preferences::load(&e.dirs).max_build_seen, 99);
    let after = Preferences::load(&e.dirs);
    assert_eq!(after.bad_builds.iter().copied().collect::<Vec<_>>(), [7, 42]);
    assert_eq!(after.max_build_seen, 99, "the other writer's key survives");
}

#[test]
fn every_outcome_line_is_shown_once() {
    for (result, line) in [
        (OUTCOME_UPDATED, "Updated to 1.2.3"),
        (OUTCOME_RESTORED, "Update failed: restored 1.2.3"),
        (OUTCOME_FAILED, "Update failed: error"),
    ] {
        let e = env(&format!("once-{result}"));
        save_outcome(&e.dirs, result, 11).unwrap();
        let (r, _) = take_outcome(&e.dirs).expect("first open shows it");
        assert_eq!(super::outcome_line(&r, "1.2.3"), line);
        assert_eq!(take_outcome(&e.dirs), None, "{result}: second open shows nothing");
    }
}

#[test]
fn a_saved_failure_reaches_the_update_row_as_one_line() {
    let e = env("failure-row");
    save_failure(&e.dirs, 11, "Update failed: error\nsecond line").unwrap();
    let state = std::sync::Mutex::new(super::stage::UpdateState::default());
    show_failure(&e.dirs, &state);
    assert_eq!(state.lock().unwrap().error.as_deref(), Some("Update failed: error"));
}
