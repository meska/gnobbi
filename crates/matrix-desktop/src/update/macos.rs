//! macOS Developer ID update: the nightly `.dmg` replaces the running `.app` (channel `MacDmg`).
//!
//! The dmg is downloaded and hashed like every other artifact (`stage`), then [`install`]:
//! lock → marker check → re-hash → mount read-only → copy the app next to the running one
//! (`.gnobbi.<build>.new.app`, same volume) → the copy must pass `codesign --verify --deep --strict`,
//! carry the SAME Team ID as the running app (an ad-hoc or foreign build is refused), pass Gatekeeper
//! (`spctl`, i.e. notarization) and answer `--self-test` with the offered build → full backup copy
//! (`<app>.prev`) → marker → ONE `renamex_np(RENAME_SWAP)` (the app name is never free) → `open -n`.
//! Rollback is the same marker as Linux/Windows: unconfirmed for three starts → `startup` swaps
//! `<app>.prev` back. Mac App Store / TestFlight builds have a receipt and never get here.
//!
//! Limits: needs a writable folder for the app (a standard user's `/Applications` is not: no update, no
//! error), APFS/HFS+ (swap), and the `latest.json` dmg that the signing agent has already replaced.

use super::{
    install::{self, Lock},
    stage::{self, Ready},
    startup::{self, Pending},
};
use crate::AppDirs;
use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

/// Staging copy of the new app, hidden, in the folder of the running one.
fn new_of(app: &Path, build: u64) -> PathBuf {
    app.with_file_name(format!(".gnobbi.{build}.new.app"))
}

/// `TeamIdentifier=` of `codesign -dv` output; `not set` (ad-hoc) is no identity.
pub(super) fn parse_team_id(codesign_output: &str) -> Option<String> {
    let id = codesign_output.lines().find_map(|l| l.trim().strip_prefix("TeamIdentifier="))?.trim();
    (!id.is_empty() && id != "not set" && id.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| id.to_owned())
}

/// Runs a system tool; `Err` carries the exit status, never its output (it may name paths).
fn run(program: &str, args: &[&std::ffi::OsStr]) -> io::Result<std::process::Output> {
    let out = Command::new(program).args(args).stdin(Stdio::null()).output()?;
    if out.status.success() { Ok(out) } else { Err(io::Error::other(format!("{program}: {}", out.status))) }
}

fn os(s: &str) -> &std::ffi::OsStr {
    s.as_ref()
}

fn team_id(app: &Path) -> Option<String> {
    // `codesign -dv` writes to stderr.
    let out = run("/usr/bin/codesign", &[os("-dv"), os("--verbose=2"), app.as_os_str()]).ok()?;
    parse_team_id(&String::from_utf8_lossy(&out.stderr))
}

/// Everything that must hold for `new` before it may replace `running`: intact seal, same Team ID,
/// Gatekeeper/notarization accepted. The self-test is separate (it runs the code).
fn verify_signature(new: &Path, running: &Path) -> Result<(), String> {
    let bad = |c: &str| install::failed(c);
    run("/usr/bin/codesign", &[os("--verify"), os("--deep"), os("--strict"), new.as_os_str()]).map_err(|_| bad(crate::i18n::t("staging cannot be verified")))?;
    match (team_id(new), team_id(running)) {
        (Some(a), Some(b)) if a == b => {}
        _ => return Err(bad(crate::i18n::t("signature differs from the installed app"))),
    }
    run("/usr/sbin/spctl", &[os("--assess"), os("--type"), os("execute"), new.as_os_str()]).map_err(|_| bad(crate::i18n::t("staging cannot be verified")))?;
    Ok(())
}

/// Mounts the dmg read-only without Finder, copies `<name>.app` to `new`, always detaches.
fn copy_from_dmg(dmg: &Path, mnt: &Path, app_name: &std::ffi::OsStr, new: &Path) -> io::Result<()> {
    std::fs::create_dir_all(mnt)?;
    run("/usr/bin/hdiutil", &[os("attach"), os("-nobrowse"), os("-readonly"), os("-noautoopen"), os("-noverify"), os("-mountpoint"), mnt.as_os_str(), dmg.as_os_str()])?;
    let copied = (|| {
        let src = mnt.join(app_name);
        if !std::fs::symlink_metadata(&src)?.file_type().is_dir() {
            return Err(io::Error::other("app not found in the image"));
        }
        ditto(&src, new)
    })();
    // The image is mounted from our own cache folder: a failed detach is retried by force, then reported.
    let detached = run("/usr/bin/hdiutil", &[os("detach"), mnt.as_os_str()]).or_else(|_| run("/usr/bin/hdiutil", &[os("detach"), os("-force"), mnt.as_os_str()]));
    let _ = std::fs::remove_dir(mnt);
    copied?;
    detached.map(drop)
}

/// Bundle copy that keeps signature, symlinks and extended attributes.
fn ditto(from: &Path, to: &Path) -> io::Result<()> {
    run("/usr/bin/ditto", &[from.as_os_str(), to.as_os_str()]).map(drop)
}

/// Atomic exchange of two directories: afterwards `a` holds what `b` held and vice versa.
pub(super) fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
        let (a, b) = (c(a)?, c(b)?);
        if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (a, b);
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}

/// Starts an app bundle as a new instance (the old one is still running and exits right after).
pub(super) fn open_new(app: &Path) -> io::Result<()> {
    run("/usr/bin/open", &[os("-n"), app.as_os_str()]).map(drop)
}

/// The file-level half, all operations injected (no process state, no exit). `new` is the verified
/// copy, `copy` makes the backup, `swap` exchanges two directories atomically, `spawn` starts `app`.
/// The backup is a full copy made BEFORE the marker, so a marker never exists without it, and the
/// target name is never free. Any failure before the swap leaves the running app untouched.
pub(crate) fn place_with<C, X, R, S>(dirs: &AppDirs, app: &Path, new: &Path, to_build: u64, copy: C, swap: X, remove: R, spawn: S) -> Result<(), String>
where
    C: Fn(&Path, &Path) -> io::Result<()>,
    X: Fn(&Path, &Path) -> io::Result<()>,
    R: Fn(&Path) -> io::Result<()>,
    S: Fn(&Path) -> io::Result<()>,
{
    let prev = install::prev_of(app);
    // An existing backup is an earlier, still recoverable transaction: stop without touching anything.
    match std::fs::symlink_metadata(&prev) {
        Ok(_) => return Err(install::failed(&crate::i18n::t(crate::i18n::t("remove {name}")).replace("{name}", &prev.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(install::message(&e)),
    }
    let abort = |e: &io::Error| {
        // Our own half-made backup and (if written) our marker go; the app was never touched.
        if let Err(r) = remove(&prev).or_else(|r| if r.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(r) }).and_then(|()| startup::abort_pending(dirs, to_build, &|p: &Path| std::fs::remove_file(p))) {
            matrix_domain::qeprintln!("update: cleanup incomplete: {r}");
        }
        install::message(e)
    };
    copy(app, &prev).map_err(|e| abort(&e))?;
    startup::write_pending(dirs, &Pending { from_build: install::running_build(), to_build, attempts: 0 }).map_err(|e| abort(&e))?;
    swap(new, app).map_err(|e| abort(&e))?;
    // `new` now holds the old build, `prev` has its copy.
    if let Err(e) = remove(new) {
        matrix_domain::qeprintln!("update: old build not removed: {e}");
    }
    if let Err(e) = spawn(app) {
        // The new build did not start: the backup goes back (the rejected build lands on `prev`, then goes).
        return Err(match swap(&prev, app) {
            Ok(()) => {
                let _ = remove(&prev);
                let _ = startup::abort_pending(dirs, to_build, &|p: &Path| std::fs::remove_file(p));
                install::message(&e)
            }
            Err(r) => install::lost(crate::i18n::t("start failed and restore failed"), &r),
        });
    }
    Ok(())
}

/// Production entry: verified dmg in `ready.path` → new app running. Returns once `open` has started it;
/// the caller exits. The dmg is removed on success; on failure it stays for the next try.
pub fn install(dirs: &AppDirs, app: &Path, ready: &Ready) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| install::message(&e))?;
    let Some(exe_name) = exe.file_name() else { return Err(install::failed(crate::i18n::t("binary to update not found"))) };
    install_with(dirs, app, exe_name, ready, open_new)
}

/// Mounts, copies next to `app`, checks signature and self-test: the copy to place, or one line.
fn checked_copy(app: &Path, exe_name: &std::ffi::OsStr, ready: &Ready) -> Result<PathBuf, String> {
    let Some(name) = app.file_name() else { return Err(install::failed(crate::i18n::t("binary to update not found"))) };
    let new = new_of(app, ready.build);
    // Only our exact staging name, left by a crashed run.
    let _ = std::fs::remove_dir_all(&new);
    let mnt = ready.path.with_extension("mnt");
    let result = copy_from_dmg(&ready.path, &mnt, name, &new)
        .map_err(|e| install::message(&e))
        .and_then(|()| verify_signature(&new, app))
        .and_then(|()| {
            stage::self_test(&new.join("Contents/MacOS").join(exe_name), ready.build, Duration::from_secs(20))
                .map_err(|_| install::failed(crate::i18n::t("staging cannot be verified")))
        });
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&new);
    }
    result.map(|()| new)
}

/// The checks of [`install`] without installing: right after the download.
pub fn verify(app: &Path, ready: &Ready) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| install::message(&e))?;
    let Some(exe_name) = exe.file_name() else { return Err(install::failed(crate::i18n::t("binary to update not found"))) };
    let _lock = Lock::acquire(app)?;
    let new = checked_copy(app, exe_name, ready)?;
    let _ = std::fs::remove_dir_all(new);
    Ok(())
}

/// [`install`] with the executable name and the launcher given (tests start nothing).
pub(super) fn install_with(dirs: &AppDirs, app: &Path, exe_name: &std::ffi::OsStr, ready: &Ready, spawn: impl Fn(&Path) -> io::Result<()>) -> Result<(), String> {
    let _lock = Lock::acquire(app)?;
    install::refuse_pending(dirs)?;
    install::reverify(&ready.path, ready)?;
    let new = checked_copy(app, exe_name, ready)?;
    let result = place_with(dirs, app, &new, ready.build, ditto, exchange, |p| std::fs::remove_dir_all(p), spawn);
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&new);
    } else {
        let _ = std::fs::remove_file(&ready.path);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const SIGNED: &str = "Executable=/Applications/Gnobbi.app/Contents/MacOS/Gnobbi\nIdentifier=net.meskatech.gnobbi.egui\nAuthority=Developer ID Application: X (ABCDE12345)\nTeamIdentifier=ABCDE12345\nSealed Resources version=2\n";

    #[test]
    fn team_id_is_read_and_adhoc_is_no_identity() {
        assert_eq!(parse_team_id(SIGNED).as_deref(), Some("ABCDE12345"));
        assert_eq!(parse_team_id("Signature=adhoc\nTeamIdentifier=not set\n"), None);
        assert_eq!(parse_team_id("nothing"), None);
        assert_eq!(parse_team_id("TeamIdentifier=\n"), None);
        assert_eq!(parse_team_id("TeamIdentifier=AB CD\n"), None);
    }

    fn dirs(root: &Path) -> AppDirs {
        AppDirs { data: root.join("data"), cache: root.join("cache"), config: root.join("config") }
    }

    /// A fake bundle is a folder with one file saying which build it is.
    fn bundle(p: &Path, tag: &str) {
        std::fs::create_dir_all(p.join("Contents")).unwrap();
        std::fs::write(p.join("Contents/tag"), tag).unwrap();
    }
    fn tag(p: &Path) -> String {
        std::fs::read_to_string(p.join("Contents/tag")).unwrap_or_default()
    }
    fn cp(a: &Path, b: &Path) -> io::Result<()> {
        std::fs::create_dir_all(b.join("Contents"))?;
        std::fs::copy(a.join("Contents/tag"), b.join("Contents/tag")).map(drop)
    }
    /// Directory exchange through a third name: same outcome as `renamex_np(RENAME_SWAP)`.
    fn swap(a: &Path, b: &Path) -> io::Result<()> {
        let t = a.with_extension("swap");
        std::fs::rename(a, &t)?;
        std::fs::rename(b, a)?;
        std::fs::rename(&t, b)
    }
    fn setup(name: &str) -> (PathBuf, AppDirs, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("gnobbi-macos-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (app, new) = (root.join("Gnobbi.app"), new_of(&root.join("Gnobbi.app"), 9));
        bundle(&app, "old");
        bundle(&new, "new");
        (root.clone(), dirs(&root), app, new)
    }
    fn rm(p: &Path) -> io::Result<()> {
        std::fs::remove_dir_all(p)
    }

    #[test]
    fn swap_puts_the_new_app_in_place_and_keeps_a_backup_and_the_marker() {
        let (root, d, app, new) = setup("ok");
        let started = RefCell::new(vec![]);
        place_with(&d, &app, &new, 9, cp, swap, rm, |p| Ok(started.borrow_mut().push(tag(p)))).unwrap();
        assert_eq!(started.into_inner(), ["new"]);
        assert_eq!(tag(&app), "new");
        assert_eq!(tag(&install::prev_of(&app)), "old", "backup is the old build");
        assert!(!new.exists(), "staging is gone");
        assert_eq!(startup::pending(&d).map(|p| p.to_build), Some(9));
        // a second install is refused while the backup exists: nothing is overwritten
        bundle(&new, "newer");
        assert!(place_with(&d, &app, &new, 10, cp, swap, rm, |_| Ok(())).is_err());
        assert_eq!((tag(&app), tag(&install::prev_of(&app))), ("new".into(), "old".into()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn failures_before_the_swap_leave_the_app_alone_and_no_backup_or_marker() {
        let (root, d, app, new) = setup("pre");
        // backup copy fails halfway
        let r = place_with(&d, &app, &new, 9, |a, b| { cp(a, b)?; Err(io::Error::other("disk full")) }, swap, rm, |_| Ok(()));
        assert!(r.is_err());
        assert!(!install::prev_of(&app).exists() && startup::pending(&d).is_none());
        // the swap itself fails (e.g. a filesystem without RENAME_SWAP)
        let r = place_with(&d, &app, &new, 9, cp, |_, _| Err(io::Error::from(io::ErrorKind::Unsupported)), rm, |_| Ok(()));
        assert!(r.is_err());
        assert_eq!(tag(&app), "old");
        assert!(!install::prev_of(&app).exists() && startup::pending(&d).is_none());
        assert!(new.exists(), "the caller removes its own staging");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_new_app_that_does_not_start_is_swapped_back() {
        let (root, d, app, new) = setup("spawn");
        let r = place_with(&d, &app, &new, 9, cp, swap, rm, |_| Err(io::Error::other("no launch")));
        assert!(r.is_err());
        assert_eq!(tag(&app), "old", "old build restored");
        assert!(!install::prev_of(&app).exists() && startup::pending(&d).is_none());
        // the swap back fails too: the backup and the marker stay, nothing is deleted
        let (root2, d2, app2, new2) = setup("spawn2");
        let r = place_with(&d2, &app2, &new2, 9, cp, |a, b| if a == install::prev_of(&app2) { Err(io::Error::other("busy")) } else { swap(a, b) }, rm, |_| Err(io::Error::other("no launch")));
        assert!(r.is_err());
        assert_eq!(tag(&install::prev_of(&app2)), "old");
        assert!(startup::pending(&d2).is_some());
        let _ = (std::fs::remove_dir_all(root), std::fs::remove_dir_all(root2));
    }

    /// The signature path on the real published nightly dmg (`GNOBBI_REAL_DMG=<file>`), macOS VM only: the "running" app is a
    /// copy of the dmg's own app, so Team ID, seal and Gatekeeper/notarization are the real ones. (No self-test here: nightlies
    /// built before this updater cannot answer `--self-test` on macOS.)
    #[cfg(target_os = "macos")]
    #[test]
    fn real_nightly_dmg_passes_the_signature_checks() {
        let Some(dmg) = std::env::var_os("GNOBBI_REAL_DMG") else { return };
        let root = std::env::temp_dir().join(format!("gnobbi-macos-nightly-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (running, new) = (root.join("Gnobbi.app"), root.join(".gnobbi.1.new.app"));
        copy_from_dmg(Path::new(&dmg), &root.join("m"), "Gnobbi.app".as_ref(), &running).unwrap();
        copy_from_dmg(Path::new(&dmg), &root.join("m"), "Gnobbi.app".as_ref(), &new).unwrap();
        verify_signature(&new, &running).unwrap();
        // a seal broken after the copy is refused
        std::fs::write(new.join("Contents/Resources/tampered"), b"x").unwrap();
        assert!(verify_signature(&new, &running).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Real system tools (macOS only, run in the test VM): dmg → copy, ad-hoc signature refused for lack of a
    /// Team ID, real `RENAME_SWAP` placement, then the startup restore after three unconfirmed starts.
    #[cfg(target_os = "macos")]
    #[test]
    fn real_tools_roundtrip() {
        let root = std::env::temp_dir().join(format!("gnobbi-macos-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sh = |c: &str| assert!(Command::new("/bin/sh").arg("-c").arg(c).status().unwrap().success(), "{c}");
        let mk = |dir: &Path, tag: &str| {
            let exe = dir.join("Gnobbi.app/Contents/MacOS/Gnobbi");
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::create_dir_all(dir.join("Gnobbi.app/Contents/Resources")).unwrap();
            std::fs::write(&exe, "#!/bin/sh\necho gnobbi build=9\n").unwrap();
            std::fs::write(dir.join("Gnobbi.app/Contents/Resources/tag"), tag).unwrap();
            std::fs::write(dir.join("Gnobbi.app/Contents/Info.plist"), format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>Gnobbi</string><key>CFBundleIdentifier</key><string>test.{tag}</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>")).unwrap();
            sh(&format!("chmod 755 '{}' && codesign --force --deep -s - '{}'", exe.display(), dir.join("Gnobbi.app").display()));
        };
        let real_tag = |p: &Path| std::fs::read_to_string(p.join("Contents/Resources/tag")).unwrap_or_default();
        let (src, inst) = (root.join("src"), root.join("Applications"));
        mk(&src, "new");
        mk(&inst, "old");
        let dmg = root.join("g.dmg");
        sh(&format!("hdiutil create -quiet -volname Gnobbi -srcfolder '{}' -format UDZO '{}'", src.display(), dmg.display()));
        let app = inst.join("Gnobbi.app");
        let new = new_of(&app, 9);
        copy_from_dmg(&dmg, &root.join("g.mnt"), "Gnobbi.app".as_ref(), &new).unwrap();
        assert!(!root.join("g.mnt").exists(), "image detached");
        assert_eq!(real_tag(&new), "new");
        run("/usr/bin/codesign", &[os("--verify"), os("--deep"), os("--strict"), new.as_os_str()]).unwrap();
        assert!(verify_signature(&new, &app).is_err(), "ad-hoc: no Team ID, refused");
        stage::self_test(&new.join("Contents/MacOS/Gnobbi"), 9, Duration::from_secs(20)).unwrap();
        let d = dirs(&root);
        // the whole install refuses the ad-hoc dmg and leaves the app, the folder and the marker as they were
        let _ = std::fs::remove_dir_all(&new);
        let ready = Ready { version: "x".into(), build: 9, path: dmg.clone(), size: std::fs::metadata(&dmg).unwrap().len(), sha256: crate::update::verify::sha256_file(&dmg).unwrap() };
        assert!(install_with(&d, &app, "Gnobbi".as_ref(), &ready, |_| panic!("must not start")).is_err());
        assert_eq!(real_tag(&app), "old");
        assert!(!new.exists() && !install::prev_of(&app).exists() && startup::pending(&d).is_none() && dmg.exists());
        copy_from_dmg(&dmg, &root.join("g.mnt"), "Gnobbi.app".as_ref(), &new).unwrap();
        place_with(&d, &app, &new, 9, ditto, exchange, |p| std::fs::remove_dir_all(p), |_| Ok(())).unwrap();
        assert_eq!((real_tag(&app).as_str(), real_tag(&install::prev_of(&app)).as_str()), ("new", "old"));
        assert!(!new.exists());
        // the new build never confirms: starts 1 and 2 go on, the third restores the old app
        let prev = install::prev_of(&app);
        for _ in 0..2 {
            assert_eq!(startup::handle_marker_with(&d, 9, &app, &prev, false), startup::StartupAction::Continue);
        }
        assert_eq!(startup::handle_marker_with(&d, 9, &app, &prev, false), startup::StartupAction::Restored { to_build: 9 });
        assert_eq!(real_tag(&app), "old");
        assert!(!prev.exists() && startup::pending(&d).is_none());
        assert!(startup::bad_builds(&d).contains(&9));
        let _ = std::fs::remove_dir_all(root);
    }
}
