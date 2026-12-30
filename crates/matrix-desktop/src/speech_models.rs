//! Which whisper model transcribes: a catalogued one (`models::MODELS`) or the user's own ggml file.
//! An own file is kept as `custom-<sha256>.bin`, so its name is both its cache identity and its integrity check.
use std::{io::{BufReader, Read, Seek, Write}, path::{Path, PathBuf}};
use crate::{AppDirs, models};

const BASE: &str = "ggml-base-q5_1";
/// What transcribes until the user chooses: Small on a computer, Base on a phone.
pub const DEFAULT: &str = if cfg!(any(target_os = "linux", windows)) { "ggml-small-q5_1" } else { BASE };
/// An own file larger than this is refused: whisper keeps the whole model in memory.
pub const LIMIT: u64 = if cfg!(any(target_os = "android", target_os = "ios")) { 600 << 20 } else { 1536 << 20 };
const SELECTED: &str = "speech-model";
const PART: &str = "custom.part";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused { Invalid, TooLarge, Storage, Memory }

impl From<std::io::Error> for Refused {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => Self::Storage,
            _ => Self::Invalid,
        }
    }
}

pub fn catalogued(id: &str) -> Option<&'static models::Model> {
    models::MODELS.iter().find(|m| m.id == id && matches!(m.kind, models::Kind::Speech))
}

pub fn is_custom(id: &str) -> bool {
    id.strip_prefix("custom-").is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

/// `None` for anything that is not a known model id (so an id never walks out of the models folder).
pub fn path(dirs: &AppDirs, id: &str) -> Option<PathBuf> {
    if catalogued(id).is_none() && !is_custom(id) { return None; }
    Some(dirs.models().ok()?.join(format!("{id}.bin")))
}

/// The catalogued model; the default for an own file (which is never downloaded).
pub fn model(id: &str) -> &'static models::Model { catalogued(id).or_else(|| catalogued(DEFAULT)).unwrap_or(&models::MODELS[0]) }

pub fn catalogue() -> [(&'static str, &'static str); 3] {
    [(BASE, "Base"), ("ggml-small-q5_1", "Small"), ("ggml-large-v3-turbo-q5_0", "Large v3 Turbo")]
}

/// The saved choice; without one the default, or Base while it is the only one of the two on this device
/// (whoever downloaded it keeps transcribing, and nothing is downloaded on its own).
pub fn selected(dirs: &AppDirs) -> String {
    let here = |id| path(dirs, id).is_some_and(|p| p.is_file());
    dirs.models().ok().and_then(|d| std::fs::read_to_string(d.join(SELECTED)).ok())
        .filter(|id| path(dirs, id).is_some())
        .unwrap_or_else(|| if !here(DEFAULT) && here(BASE) { BASE } else { DEFAULT }.into())
}

pub fn select(dirs: &AppDirs, id: &str) -> std::io::Result<()> {
    std::fs::write(dirs.models()?.join(SELECTED), id)
}

/// Drops the saved choice: back to the default.
pub fn forget(dirs: &AppDirs) -> std::io::Result<()> {
    match std::fs::remove_file(dirs.models()?.join(SELECTED)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The own file on this device, with its size.
pub fn custom(dirs: &AppDirs) -> Option<(String, u64)> {
    std::fs::read_dir(dirs.models().ok()?).ok()?.flatten().find_map(|e| {
        let id = e.file_name().to_str()?.strip_suffix(".bin")?.to_owned();
        is_custom(&id).then(|| Some((id, e.metadata().ok()?.len())))?
    })
}

fn sha256(source: &mut impl Read, sink: &mut impl Write) -> std::io::Result<(String, u64)> {
    use sha2::{Digest, Sha256};
    let (mut hash, mut buf, mut total) = (Sha256::new(), vec![0; 1 << 16], 0_u64);
    loop {
        let n = source.read(&mut buf)?;
        if n == 0 { break; }
        hash.update(&buf[..n]);
        sink.write_all(&buf[..n])?;
        total += n as u64;
    }
    Ok((hash.finalize().iter().map(|b| format!("{b:02x}")).collect(), total))
}

/// Free memory of this device in bytes; `None` if it cannot be read.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn available_memory() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    info.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?.trim().strip_suffix(" kB")?.parse::<u64>().ok()?.checked_mul(1024)
}

/// Free physical memory, or less if Windows cannot commit that much.
#[cfg(windows)]
pub fn available_memory() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a valid struct with its size filled in.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status.ullAvailPhys.min(status.ullAvailPageFile))
}

/// Free and inactive pages: what macOS hands out without swapping.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // libc points mach_host_self at the mach2 crate: not worth a dependency.
pub fn available_memory() -> Option<u64> {
    let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: `count` is the size of `stats` in the units the call expects.
    let (ok, page) = unsafe {
        (libc::host_statistics64(libc::mach_host_self(), libc::HOST_VM_INFO64, (&raw mut stats).cast(), &mut count) == libc::KERN_SUCCESS, libc::sysconf(libc::_SC_PAGESIZE))
    };
    ok.then(|| (u64::from(stats.free_count) + u64::from(stats.inactive_count)) * u64::try_from(page).unwrap_or(0))
}

/// iOS below 26 has no whisper.
#[cfg(not(any(target_os = "linux", target_os = "android", windows, target_os = "macos")))]
pub fn available_memory() -> Option<u64> { None }

/// Whether whisper has room for this model: without it the process dies, it does not return an error.
/// From the measured peaks: about 250 MB plus one and a half times the file.
/// shortcut: two accounts transcribing at once are each checked alone; count the running jobs if that shows up.
pub fn fits(dirs: &AppDirs, id: &str, free: Option<u64>) -> bool {
    let Some(size) = path(dirs, id).and_then(|p| p.metadata().ok()).map(|m| m.len()) else { return true };
    room(size, free)
}

/// Room to load a model of `size` bytes (both engines keep it all in memory).
pub(crate) fn room(size: u64, free: Option<u64>) -> bool {
    free.is_none_or(|free| free >= (250 << 20) + size + size / 2)
}

/// The model file is exactly what was installed: size and hash for a catalogued one, hash (its name) for an own one.
/// Reads the whole file: never on the UI thread.
pub fn verify(dirs: &AppDirs, id: &str) -> bool {
    if let Some(model) = catalogued(id) { return models::open(dirs, model).is_ok(); }
    let Some(path) = path(dirs, id) else { return false };
    let Ok(file) = std::fs::File::open(path) else { return false };
    sha256(&mut file.take(LIMIT + 1), &mut std::io::sink()).is_ok_and(|(h, n)| n <= LIMIT && id.strip_prefix("custom-") == Some(h.as_str()))
}

struct Reader<R> { inner: R, left: u64 }

impl<R: Read + Seek> Reader<R> {
    fn int(&mut self) -> Result<i32, Refused> {
        let mut b = [0; 4];
        self.left = self.left.checked_sub(4).ok_or(Refused::Invalid)?;
        self.inner.read_exact(&mut b)?;
        Ok(i32::from_le_bytes(b))
    }
    fn skip(&mut self, n: u64) -> Result<(), Refused> {
        self.left = self.left.checked_sub(n).ok_or(Refused::Invalid)?;
        self.inner.seek_relative(i64::try_from(n).map_err(|_| Refused::Invalid)?)?;
        Ok(())
    }
}

/// Walks the whole file the way whisper.cpp 1.8.3 reads it. Its C++ loader trusts these numbers (array indexes,
/// allocation sizes, type tables) and a bad one aborts the process, so nothing reaches it unchecked.
pub fn validate(path: &Path, limit: u64) -> Result<(), Refused> {
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() { return Err(Refused::Invalid); }
    if meta.len() > limit { return Err(Refused::TooLarge); }
    let mut r = Reader { inner: BufReader::new(file), left: meta.len() };
    let check = |ok: bool| if ok { Ok(()) } else { Err(Refused::Invalid) };
    check(r.int()? == 0x6767_6d6c)?;
    let mut h = [0; 11];
    for v in &mut h { *v = r.int()?; }
    let [vocab, audio_ctx, audio_state, audio_head, audio_layer, text_ctx, text_state, text_head, text_layer, mels, ftype] = h;
    check((51_864..=51_866).contains(&vocab) && audio_ctx == 1500 && text_ctx == 448)?;
    check(matches!((audio_layer, audio_state), (4, 384) | (6, 512) | (12, 768) | (24, 1024) | (32, 1280)))?;
    check(audio_head == audio_state / 64 && text_state == audio_state && text_head == audio_head)?;
    check((1..=32).contains(&text_layer) && matches!(mels, 80 | 128))?;
    check(ftype >= 0 && ftype / 1000 <= 2 && matches!(ftype % 1000, 0..=3 | 7..=9))?;
    // Mel filters, then the vocabulary.
    check(r.int()? == mels && r.int()? == 201)?;
    r.skip(mels as u64 * 201 * 4)?;
    let words = r.int()?;
    check((1..=vocab).contains(&words))?;
    for _ in 0..words {
        let len = r.int()?;
        check((0..=1024).contains(&len))?;
        r.skip(len as u64)?;
    }
    // Tensors up to the very end: a cut or padded file does not end on a boundary.
    let mut tensors = 0;
    while r.left > 0 {
        let (dims, name, kind) = (r.int()?, r.int()?, r.int()?);
        check((1..=4).contains(&dims) && (1..=128).contains(&name))?;
        // (bytes per block, values per block) of the ggml types a whisper model uses.
        let (size, block): (u64, u64) = match kind { 0 => (4, 1), 1 => (2, 1), 2 => (18, 32), 3 => (20, 32), 6 => (22, 32), 7 => (24, 32), 8 => (34, 32), _ => return Err(Refused::Invalid) };
        let mut values = 1_u64;
        for _ in 0..dims {
            let n = r.int()?;
            check(n > 0)?;
            values = values.checked_mul(n as u64).filter(|v| *v <= i32::MAX as u64).ok_or(Refused::Invalid)?;
        }
        check(values % block == 0)?;
        r.skip(name as u64)?;
        r.skip(values / block * size)?;
        tensors += 1;
    }
    check(tensors > 0)
}

/// Checks `source`, copies it into the models folder and returns its id. The previous own file is removed.
/// Hashes and copies up to `limit` bytes: never on the UI thread.
pub fn import(dirs: &AppDirs, source: &Path, limit: u64) -> Result<String, Refused> {
    validate(source, limit)?;
    let dir = dirs.models()?;
    let part = dir.join(PART);
    let copy = || -> Result<String, Refused> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut out = options.open(&part)?;
        let (hash, _) = sha256(&mut std::fs::File::open(source)?.take(limit + 1), &mut out)?;
        out.sync_all()?;
        // The source may have changed since the first check: what counts is the copy.
        validate(&part, limit)?;
        Ok(format!("custom-{hash}"))
    };
    let done = copy().and_then(|id| {
        let old = custom(dirs);
        std::fs::rename(&part, dir.join(format!("{id}.bin")))?;
        if let Some((old, _)) = old.filter(|(old, _)| *old != id) { let _ = std::fs::remove_file(dir.join(format!("{old}.bin"))); }
        Ok(id)
    });
    if done.is_err() { let _ = std::fs::remove_file(&part); }
    done
}

/// A copy left by a killed import.
pub(crate) fn cleanup(dirs: &AppDirs) {
    if let Ok(dir) = dirs.models() { let _ = std::fs::remove_file(dir.join(PART)); }
}

#[cfg(test)]
#[path = "speech_models_tests.rs"]
mod tests;
