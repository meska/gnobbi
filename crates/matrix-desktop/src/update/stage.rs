//! Download into staging, SHA-256, `--self-test`, state `Ready` (AUTO_UPDATE §1.4 steps 7-10).
//! The HTTP client is not here (no new dependency): the caller passes the response body as a
//! `Read`; this module enforces the size cap, verifies, runs the self-test and cleans up.
//! `bad_builds`: hash/size/network/timeout/spawn failures stay in memory for the session;
//! self-test with another build or exit != 0 is persisted (`startup::add_bad_build`).
use super::{startup, verify::{self, Candidate, UpdateError}};
use crate::AppDirs;
use std::{collections::BTreeSet, io::{Read, Write}, path::{Path, PathBuf}, sync::Mutex, time::{Duration, Instant}};

pub use super::github::MAX_ARTIFACT_BYTES;
/// The one file taken from the Windows zip.
#[cfg(not(target_os = "android"))]
const ZIP_EXE: &str = "gnobbi.exe";
pub const SELF_TEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Downloaded, verified and self-tested: what the app may offer with «Aggiorna ora».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub version: String,
    pub build: u64,
    /// The staging file, still named `.gnobbi.*.new`.
    pub path: PathBuf,
    pub size: u64,
    pub sha256: String,
}

/// Shared with the app as `Arc<Mutex<UpdateState>>`.
#[derive(Debug, Default)]
pub struct UpdateState {
    pub ready: Option<Ready>,
    /// Found by the background check; nothing downloaded yet.
    pub available: Option<super::check::Offer>,
    /// «Aggiorna» is running.
    pub working: bool,
    /// Bytes of the download in flight and, when known, its size; `None` once the job is over (and while installing).
    pub progress: Option<(u64, Option<u64>)>,
    /// One line of the last failed «Aggiorna».
    pub error: Option<String>,
    /// One line of the last failed background check (cleared by the next good one).
    pub check_error: Option<String>,
    /// Transient failures: skipped for this session only.
    pub bad_session: BTreeSet<u64>,
}

#[derive(Debug)]
pub enum StageError {
    Io(std::io::Error),
    /// Body longer or shorter than `size`, or wrong hash.
    Verify(UpdateError),
    SelfTestSpawn(std::io::Error),
    SelfTestTimeout,
    /// Declared size above [`MAX_ARTIFACT_BYTES`]: refused before any byte is read.
    TooLarge,
    /// The Windows zip has no usable `gnobbi.exe`.
    BadZip,
    /// Exit != 0 or a line other than `gnobbi build=<N>`.
    SelfTestFailed,
}

/// Deletes the staging file on drop unless disarmed: covers every early return and panic.
struct Guard<'a>(&'a Path, bool);
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        if !self.1 {
            let _ = std::fs::remove_file(self.0);
        }
    }
}

pub fn stage_candidate(dirs: &AppDirs, state: &Mutex<UpdateState>, c: &Candidate, body: impl Read, staging: &Path) -> Result<Ready, StageError> {
    stage_with_timeout(dirs, state, c, body, staging, SELF_TEST_TIMEOUT)
}

pub(super) fn stage_with_timeout(dirs: &AppDirs, state: &Mutex<UpdateState>, c: &Candidate, body: impl Read, staging: &Path, timeout: Duration) -> Result<Ready, StageError> {
    let set = |received| state.lock().unwrap_or_else(|p| p.into_inner()).progress = Some((received, (c.size > 0).then_some(c.size)));
    set(0);
    let res = run(c, body, staging, timeout, set);
    if let Err(e) = &res {
        matrix_domain::qeprintln!("update: build {} not staged: {e:?}", c.build);
        if matches!(e, StageError::SelfTestFailed)
            && let Err(e) = startup::add_bad_build(dirs, c.build)
        {
            matrix_domain::qeprintln!("update: bad_builds not saved: {e}");
        }
        state.lock().unwrap_or_else(|p| p.into_inner()).bad_session.insert(c.build);
    }
    let ready = res?;
    state.lock().unwrap_or_else(|p| p.into_inner()).ready = Some(ready.clone());
    Ok(ready)
}

fn run(c: &Candidate, body: impl Read, staging: &Path, timeout: Duration, progress: impl FnMut(u64)) -> Result<Ready, StageError> {
    if c.size > MAX_ARTIFACT_BYTES {
        return Err(StageError::TooLarge);
    }
    // The Windows asset is a zip: the zip is verified as declared, then only `gnobbi.exe` is taken from it.
    let zip = c.file_name.ends_with(".zip");
    let dl = if zip { with_suffix(staging, ".zip") } else { staging.to_owned() };
    download(&dl, c, body, progress)?;
    let (size, sha256) = if zip {
        let r = extract_exe(&dl, staging);
        let _ = std::fs::remove_file(&dl);
        r?
    } else {
        (c.size, c.sha256.clone())
    };
    let mut guard = Guard(staging, false);
    // On Android the staged file is an APK, not executable: the system installer checks it (hash here, signature in `Native.installApk`).
    // A dmg is no executable either: `update::macos` mounts it and self-tests the app inside, after the signature checks.
    if !cfg!(target_os = "android") && !c.file_name.ends_with(".dmg") {
        // Step 9.
        #[cfg(unix)]
        std::fs::set_permissions(staging, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(StageError::Io)?;
        // Step 10.
        self_test(staging, c.build, timeout)?;
    }
    guard.1 = true;
    Ok(Ready { version: c.version.clone(), build: c.build, path: staging.to_owned(), size, sha256 })
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Steps 7-8: receive at most `size + 1` bytes (the cap applies while receiving), then length and hash,
/// before any chmod or exec. A failure leaves nothing behind; an existing `path` is never touched.
fn download(path: &Path, c: &Candidate, body: impl Read, mut progress: impl FnMut(u64)) -> Result<(), StageError> {
    use crate::verified_download::{fetch_verified, FetchError};
    use std::sync::atomic::AtomicBool;
    fetch_verified(path, body, c.size, &c.sha256, &AtomicBool::new(false), &mut progress).map_err(|e| match e {
        FetchError::Io(e) => StageError::Io(e),
        FetchError::VerifyIo(e) => StageError::Verify(UpdateError::Io(e.kind())),
        FetchError::Size { expected, actual } => StageError::Verify(UpdateError::SizeMismatch { expected, actual }),
        FetchError::Hash => StageError::Verify(UpdateError::Sha256Mismatch),
        FetchError::Cancelled => StageError::Io(std::io::ErrorKind::Interrupted.into()),
    })
}

/// `gnobbi.exe` of the (already verified) zip into `dest`, never more than [`MAX_ARTIFACT_BYTES`]
/// whatever the zip header claims. Returns size and SHA-256 of the extracted file.
#[cfg(target_os = "android")] // no zip crate there (and no zip asset: the Android artifact is the APK itself)
fn extract_exe(_: &Path, _: &Path) -> Result<(u64, String), StageError> {
    Err(StageError::BadZip)
}

#[cfg(not(target_os = "android"))]
fn extract_exe(zip: &Path, dest: &Path) -> Result<(u64, String), StageError> {
    let mut ar = zip::ZipArchive::new(std::fs::File::open(zip).map_err(StageError::Io)?).map_err(|_| StageError::BadZip)?;
    let entry = ar.by_name(ZIP_EXE).map_err(|_| StageError::BadZip)?;
    if !entry.is_file() || entry.size() > MAX_ARTIFACT_BYTES {
        return Err(StageError::BadZip);
    }
    let mut out = std::fs::OpenOptions::new();
    out.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut out, 0o600);
    let mut out = out.open(dest).map_err(StageError::Io)?;
    let mut guard = Guard(dest, false);
    let n = std::io::copy(&mut entry.take(MAX_ARTIFACT_BYTES + 1), &mut out).map_err(StageError::Io)?;
    out.flush().map_err(StageError::Io)?;
    drop(out);
    if n > MAX_ARTIFACT_BYTES {
        return Err(StageError::TooLarge);
    }
    let sha256 = verify::sha256_file(dest).map_err(StageError::Io)?;
    guard.1 = true; // kept: the caller's guard takes over
    Ok((n, sha256))
}

/// Downloads never installed (the app quit on «Restart to update») would pile up next to the binary.
pub(super) fn prune_staging(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let name = e.file_name();
        if name.to_str().is_some_and(|n| n.starts_with(".gnobbi.") && (n.ends_with(".new") || n.ends_with(".new.zip"))) {
            let _ = std::fs::remove_file(e.path()); // a directory (the macOS copy) is not removed
        }
    }
}

pub(super) fn self_test(path: &Path, build: u64, timeout: Duration) -> Result<(), StageError> {
    use std::process::{Command, Stdio};
    #[cfg(test)]
    let gate = crate::preferences::spawn_gate();
    let mut child = crate::no_console_window(Command::new(path).arg("--self-test").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()))
        .spawn().map_err(StageError::SelfTestSpawn)?;
    #[cfg(test)]
    drop(gate);
    let start = Instant::now();
    let status = loop {
        match child.try_wait().map_err(StageError::Io)? {
            Some(s) => break s,
            None if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(StageError::SelfTestTimeout);
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let mut line = String::new();
    // The line is tiny, so the pipe never fills while we poll. Capped anyway.
    let _ = child.stdout.take().map(|s| s.take(256).read_to_string(&mut line));
    let expected = startup::self_test_line(&["--self-test".into()], &build.to_string()).unwrap_or_default();
    if status.success() && line.trim() == expected { Ok(()) } else { Err(StageError::SelfTestFailed) }
}
