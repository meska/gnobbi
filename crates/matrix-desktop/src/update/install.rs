//! Install a verified staging file over the running binary (INSTALL_STAGED_CONTRACT.md,
//! rettifica 09/11/2026). Read-only until every check has passed.
//!
//! Linux order: lock → re-hash and sync the staging → marker → `hard_link(target, prev)` →
//! one `rename(staging, target)` → relaunch. The target is never moved out of the way first,
//! so its name is never free in between. Windows cannot rename the running `gnobbi.exe`, so
//! [`install_staged`] hands the same transaction to [`super::helper`] (a physical copy of this
//! exe, a single `MoveFileExW`); the Linux step is never run there.
//!
//! [`swap`] and [`install_with`] take their file operations as arguments, so a test can force
//! any failure without starting or terminating the process under test: the spawn and the exit
//! belong to the caller ([`install_and_restart`]).

use super::{
    channel::Channel,
    stage::Ready,
    startup::{self, Pending},
    verify::{self, Candidate, UpdateError},
};
use crate::AppDirs;
use std::{io, path::{Path, PathBuf}, time::Duration};

/// Target, verified staging and backup of one transaction; all three in the target folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// The binary to replace.
    pub target: PathBuf,
    /// The verified staging file (`Ready.path`), still named `.gnobbi.*.new`.
    pub new: PathBuf,
    /// Whole target path plus `.prev`, never an extension swap.
    pub prev: PathBuf,
}

/// `<target>.prev`.
pub fn prev_of(target: &Path) -> PathBuf {
    let mut s = target.as_os_str().to_owned();
    s.push(".prev");
    PathBuf::from(s)
}

/// One install at a time per target. The OS releases it when this process dies.
pub(super) struct Lock {
    _file: std::fs::File,
    #[cfg(test)]
    _no_spawn: std::sync::RwLockReadGuard<'static, ()>,
}

impl Lock {
    pub(super) fn acquire(target: &Path) -> Result<Self, String> {
        #[cfg(test)]
        let no_spawn = crate::preferences::no_spawn();
        let mut s = target.as_os_str().to_owned();
        s.push(".install.lock");
        let file = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(PathBuf::from(s)).map_err(|e| message(&e))?;
        match file.try_lock() {
            Ok(()) => Ok(Lock {
                _file: file,
                #[cfg(test)]
                _no_spawn: no_spawn,
            }),
            Err(std::fs::TryLockError::WouldBlock) => Err(failed(crate::i18n::t("another installation in progress"))),
            Err(std::fs::TryLockError::Error(e)) => Err(message(&e)),
        }
    }
}

/// Unlock before close: a child forked meanwhile would keep the lock held through its copy of the fd.
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self._file.unlock();
    }
}

/// Regular file: not a directory, not a symlink/reparse point.
/// A metadata error other than "not found" (e.g. PermissionDenied) is reported, not hidden.
pub(super) fn regular(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => Ok(m.file_type().is_file()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(message(&e)),
    }
}

/// Channel and paths, validated before anything is written. Fails closed: external staging,
/// a symlinked target and an existing backup are refused untouched.
pub fn paths_for(channel: &Channel, ready: &Ready) -> Result<Paths, String> {
    let target = match channel {
        Channel::AppImage { target } => target.clone(),
        Channel::WindowsPortable { exe } => exe.clone(),
        _ => return Err(failed(crate::i18n::t("channel without in-app update"))),
    };
    check_paths(target, ready.path.clone())
}

/// The path rules shared with the Windows helper, which re-runs them on its own argv.
pub(super) fn check_paths(target: PathBuf, new: PathBuf) -> Result<Paths, String> {
    if !regular(&target)? {
        return Err(failed(crate::i18n::t("binary to update not found")));
    }
    if !regular(&new)? {
        return Err(failed(crate::i18n::t("staging not found")));
    }
    if new.parent() != target.parent() {
        return Err(failed(crate::i18n::t("staging outside the target folder")));
    }
    let prev = prev_of(&target);
    if new == target || new == prev {
        return Err(failed(crate::i18n::t("invalid staging")));
    }
    // An existing backup means an earlier transaction is still recoverable: stop without
    // overwriting or deleting anything. Unix only: a backup that is the target's own inode
    // is no copy at all; the installer drops it under the lock (see `install_with`).
    match std::fs::symlink_metadata(&prev) {
        Ok(_) if cfg!(unix) && same_file(&prev, &target) => {}
        Ok(_) => return Err(failed(&crate::i18n::t(crate::i18n::t("remove {name}")).replace("{name}", &prev.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(message(&e)),
    }
    Ok(Paths { target, new, prev })
}

/// Which copy is still recoverable after a failed swap.
#[derive(Debug)]
pub enum Undo {
    /// `prev` went back over the target (the rename consumed it): the old build runs.
    Restored,
    /// The old build could not be put back: keep `prev` and the transaction data.
    Lost(io::Error),
}

#[derive(Debug)]
pub enum SwapError {
    /// The backup link failed: nothing was created, the target was never touched.
    Backup(io::Error),
    /// The marker could not be written: the backup link exists, the target is untouched.
    Mark(io::Error),
    /// The staging could not be put in place.
    Place { cause: io::Error, undo: Undo },
}

/// The file-level half of the transaction: no spawn, no exit, no process state. Contract
/// order: `link` makes the backup (a hard link: same bytes, no copy), `mark` writes the
/// marker, `rename` is the single atomic step that puts the staging in place. A crash between
/// two steps never leaves a marker without its backup. Precondition: [`paths_for`] passed.
pub fn swap<L, K, R>(paths: &Paths, link: L, mark: K, rename: R) -> Result<(), SwapError>
where
    L: Fn(&Path, &Path) -> io::Result<()>,
    K: FnOnce() -> io::Result<()>,
    R: Fn(&Path, &Path) -> io::Result<()>,
{
    link(&paths.target, &paths.prev).map_err(SwapError::Backup)?;
    mark().map_err(SwapError::Mark)?;
    if let Err(cause) = rename(&paths.new, &paths.target) {
        // A successful rollback rename consumes `prev`, so no backup is left behind; on
        // failure `prev` is the only copy still worth keeping, and nothing is deleted.
        let undo = match rename(&paths.prev, &paths.target) {
            Ok(()) => Undo::Restored,
            Err(e) => Undo::Lost(e),
        };
        return Err(SwapError::Place { cause, undo });
    }
    Ok(())
}

/// The whole transaction with injected operations: `spawn` starts the new binary, and nothing
/// here terminates the current process.
pub(crate) fn install_with<L, R, S, D>(
    dirs: &AppDirs,
    channel: &Channel,
    ready: &Ready,
    link: L,
    rename: R,
    spawn: S,
    remove: D,
) -> Result<(), String>
where
    L: Fn(&Path, &Path) -> io::Result<()>,
    R: Fn(&Path, &Path) -> io::Result<()>,
    S: Fn(&Path) -> io::Result<()>,
    D: Fn(&Path) -> io::Result<()>,
{
    let early = paths_for(channel, ready)?;
    let _lock = Lock::acquire(&early.target)?;
    // Everything checked before the lock is checked again: the state may have changed.
    let paths = paths_for(channel, ready)?;
    refuse_pending(dirs)?;
    // No marker and a backup that is the same inode as the target: an orphan link, not a copy.
    drop_backup(&paths, &remove).map_err(|e| message(&e))?;
    reverify(&paths.new, ready)?;
    // With this transaction's identity: attempts=0 is the first start.
    let mark = || startup::write_pending(dirs, &Pending { from_build: running_build(), to_build: ready.build, attempts: 0 });
    match swap(&paths, &link, mark, &rename) {
        Ok(()) => {}
        Err(SwapError::Backup(e)) => return Err(message(&e)),
        // The target is untouched: our backup link and (if written) our marker go away.
        Err(SwapError::Mark(e)) => return Err(cleanup(dirs, &paths, ready.build, &remove, message(&e))),
        Err(SwapError::Place { cause, undo }) => {
            return Err(match undo {
                Undo::Restored => cleanup(dirs, &paths, ready.build, &remove, message(&cause)),
                // Nothing is deleted: `prev` is the copy to recover from, the marker stays.
                Undo::Lost(e) => lost(crate::i18n::t("placement failed and restore failed"), &e),
            });
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The staging was already 0755 and a rename keeps the mode: re-asserted, not trusted.
        if let Err(e) = std::fs::set_permissions(&paths.target, std::fs::Permissions::from_mode(0o755)) {
            matrix_domain::qeprintln!("update: chmod not applied: {e}");
        }
    }
    sync_dir(&paths.target);
    if let Err(e) = spawn(&paths.target) {
        // The new binary did not start: put the old one back, and only then drop the marker.
        return Err(match rename(&paths.prev, &paths.target) {
            Ok(()) => cleanup(dirs, &paths, ready.build, &remove, message(&e)),
            Err(e) => lost(crate::i18n::t("start failed and restore failed"), &e),
        });
    }
    Ok(())
}

/// A pending marker is an unfinished transaction (and its `prev`): refuse, touch nothing.
/// Call under the lock; an unreadable state also refuses.
pub(super) fn refuse_pending(dirs: &AppDirs) -> Result<(), String> {
    match startup::marker_path(dirs).symlink_metadata() {
        Ok(_) => Err(failed(crate::i18n::t("previous update pending"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(message(&e)),
    }
}

#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)), (Ok(a), Ok(b)) if a.dev() == b.dev() && a.ino() == b.ino())
}

// Windows: no identity proof; relies on MoveFileExW being atomic (a rolled-back `prev` is consumed), not on a check.
#[cfg(not(unix))]
fn same_file(_: &Path, _: &Path) -> bool {
    true
}

/// Removes a backup that a successful rollback left behind: a rename between two names of the
/// same inode is a no-op on Unix, so `prev` can still be there with the old build back on the
/// target. Only that link is dropped; a `prev` that is a different file is the one recoverable
/// copy and is kept, reported as an error.
pub(super) fn drop_backup(paths: &Paths, remove: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    match std::fs::symlink_metadata(&paths.prev) {
        Ok(_) if same_file(&paths.prev, &paths.target) => remove(&paths.prev),
        Ok(_) => Err(io::Error::other(crate::i18n::t("backup differs from the binary, kept"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// End of a failed transaction whose target is intact: backup first, then our marker, and the
/// marker only if the backup is gone. A failed cleanup is logged; `base` stays the one-line message.
pub(super) fn cleanup(dirs: &AppDirs, paths: &Paths, to_build: u64, remove: &impl Fn(&Path) -> io::Result<()>, base: String) -> String {
    match drop_backup(paths, remove).and_then(|()| startup::abort_pending(dirs, to_build, remove)) {
        Ok(()) => base,
        Err(e) => {
            matrix_domain::qeprintln!("update: cleanup incomplete: {e}");
            base
        }
    }
}

/// Production entry. Ends with the new binary started; the marker stays until that build
/// confirms at the documented checkpoint.
pub fn install_staged(dirs: &AppDirs, channel: &Channel, ready: &Ready) -> Result<(), String> {
    if matches!(channel, Channel::WindowsPortable { .. }) {
        // Returns once the helper has confirmed it holds this process's handle: the caller
        // must exit now, the swap happens after that.
        let paths = paths_for(channel, ready)?;
        // The helper runs after this process is gone and cannot report: refuse here what it would.
        refuse_pending(dirs)?;
        reverify(&paths.new, ready)?;
        return super::helper::start(&super::helper::Request::install(paths.target, ready));
    }
    install_with(dirs, channel, ready, |a, b| std::fs::hard_link(a, b), |a, b| std::fs::rename(a, b), relaunch, |p| std::fs::remove_file(p))
}

/// Production entry for the UI: on failure it returns the error and the process stays alive;
/// it exits only once the new build has started.
pub fn install_and_restart(dirs: &AppDirs, channel: &Channel, ready: &Ready) -> Result<std::convert::Infallible, String> {
    if matches!(channel, Channel::AndroidDirect) {
        // The system installer takes over after the user confirms; Android restarts the app, so nothing exits here.
        return Err(install_apk(ready, super::android::open_installer));
    }
    if let Channel::MacDmg { app } = channel {
        super::macos::install(dirs, app, ready)?;
        std::process::exit(0)
    }
    install_staged(dirs, channel, ready)?;
    std::process::exit(0)
}

/// The signature checks of a fresh download, so «Restart to update» is offered only for a build that passes them.
/// The install repeats them.
pub fn verify_staged(channel: &Channel, ready: &Ready) -> Result<(), String> {
    match channel {
        Channel::AndroidDirect if !super::android::signed(&ready.path) => Err(failed(crate::i18n::t("signature differs from the installed app"))),
        Channel::MacDmg { app } => super::macos::verify(app, ready),
        _ => Ok(()),
    }
}

/// Android: size and hash again, then the system installer (`Native.installApk` also checks the signer). No lock file, marker or
/// exit: the caller's send lock (`install_locked`) is the only gate. Always one line for the drawer.
pub(super) fn install_apk(ready: &Ready, open: impl FnOnce(&Path) -> i32) -> String {
    use super::android::{OPENED, PERMISSION, SIGNATURE};
    if let Err(line) = reverify(&ready.path, ready) {
        return line;
    }
    match open(&ready.path) {
        OPENED => crate::i18n::t("Update ready to install").into(),
        SIGNATURE => failed(crate::i18n::t("signature differs from the installed app")),
        PERMISSION => crate::i18n::t("Allow installs from Gnobbi, then update again").into(), // not a failure: the row keeps «Update»
        _ => failed(crate::i18n::t("installer not available")),
    }
}

/// Windows `ERROR_ACCESS_DENIED` / `ERROR_SHARING_VIOLATION`: an antivirus or indexer still holds a
/// file we just wrote. Elsewhere the numbers mean other things (32 is EPIPE): see [`busy_codes`].
pub(super) const BUSY: &[i32] = &[5, 32];

pub(super) fn busy_codes() -> &'static [i32] {
    if cfg!(windows) { BUSY } else { &[] }
}

const BACKOFF_MS: [u64; 9] = [100, 200, 400, 800, 1600, 2000, 2000, 2000, 2000];

/// Runs `op` again, with a bounded backoff (about 11 s in all), while it fails with one of `codes`.
pub(super) fn retry_busy<T>(codes: &[i32], sleep: &dyn Fn(Duration), mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for ms in BACKOFF_MS {
        match op() {
            Err(e) if e.raw_os_error().is_some_and(|c| codes.contains(&c)) => sleep(Duration::from_millis(ms)),
            done => return done,
        }
    }
    op()
}

/// [`message`], but a file still held after the retries is named (never with its full path).
pub(super) fn busy_message(e: &io::Error, path: &Path, codes: &[i32]) -> String {
    if !e.raw_os_error().is_some_and(|c| codes.contains(&c)) {
        return message(e);
    }
    let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    let line = failed(&crate::i18n::t("{name} is in use: close other copies of Gnobbi or the antivirus, then try again").replace("{name}", &name));
    format!("{line} (os error {})", e.raw_os_error().unwrap_or_default())
}

/// Size and hash again, immediately before the swap, then the bytes to the disk.
pub(super) fn reverify(new: &Path, ready: &Ready) -> Result<(), String> {
    reverify_with(new, ready, busy_codes(), &std::thread::sleep, |p| {
        // write(true) without truncate: Windows FlushFileBuffers is denied on a read-only handle.
        std::fs::OpenOptions::new().write(true).open(p).and_then(|f| f.sync_all())
    })
}

pub(super) fn reverify_with(new: &Path, ready: &Ready, codes: &[i32], sleep: &dyn Fn(Duration), mut flush: impl FnMut(&Path) -> io::Result<()>) -> Result<(), String> {
    let candidate = Candidate {
        version: ready.version.clone(),
        build: ready.build,
        file_name: new.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        sha256: ready.sha256.clone(),
        size: ready.size,
    };
    if let Err(e) = verify::verify_file(new, &candidate) {
        // Altered staging is useless and must not be reused; the target is the intact copy.
        if matches!(e, UpdateError::SizeMismatch { .. } | UpdateError::Sha256Mismatch) {
            let _ = std::fs::remove_file(new);
        }
        return Err(describe(e));
    }
    retry_busy(codes, sleep, || flush(new)).map_err(|e| busy_message(&e, new, codes))
}

fn describe(e: UpdateError) -> String {
    failed(match e {
        UpdateError::SizeMismatch { .. } => crate::i18n::t("staging has a different size"),
        UpdateError::Sha256Mismatch => crate::i18n::t("staging has a different hash"),
        UpdateError::Io(std::io::ErrorKind::PermissionDenied) => crate::i18n::t("folder not writable"),
        _ => crate::i18n::t("staging cannot be verified"),
    })
}

pub(super) fn running_build() -> u64 {
    super::build_number(crate::build_info::BUILD_INFO.build).unwrap_or(0)
}

/// Best effort: makes the rename itself durable where the filesystem supports it.
pub(super) fn sync_dir(target: &Path) {
    if let Some(dir) = target.parent()
        && let Ok(f) = std::fs::File::open(dir)
    {
        let _ = f.sync_all();
    }
}

/// Starts the new binary on the same path, without the AppImage environment of the old one.
/// A started process is not a working update: the marker carries that confirmation.
fn relaunch(target: &Path) -> io::Result<()> {
    let _child = std::process::Command::new(target)
        .args(std::env::args_os().skip(1))
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .env_remove("ARGV0")
        .spawn()?;
    Ok(())
}

/// Failed rollback: PermissionDenied keeps the exact contract line, the rest stays generic.
pub(super) fn lost(generic: &str, e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::PermissionDenied { message(e) } else { failed(generic) }
}

pub(super) fn failed(cause: &str) -> String {
    let cause = cause.lines().next().unwrap_or_default().trim();
    crate::i18n::t(crate::i18n::t("Update failed: {cause}")).replace("{cause}", if cause.is_empty() { crate::i18n::t("error") } else { cause })
}

/// One line, per INSTALL_STAGED_CONTRACT.md §8.
pub(super) fn message(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::PermissionDenied {
        failed(crate::i18n::t("folder not writable"))
    } else {
        failed(&e.to_string())
    }
}
