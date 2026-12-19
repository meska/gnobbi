use std::{io::{Read, Write}, path::Path, sync::atomic::{AtomicBool, Ordering}};
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub enum FetchError {
    Io(std::io::Error),
    VerifyIo(std::io::Error),
    Size { expected: u64, actual: u64 },
    Hash,
    Cancelled,
}

pub fn verify(path: &Path, size: u64, sha256: &str) -> Result<(), FetchError> {
    let mut file = std::fs::File::open(path).map_err(FetchError::Io)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    let limit = size.saturating_add(1);
    while total < limit {
        let want = usize::try_from(limit - total).map_or(buf.len(), |n| n.min(buf.len()));
        let n = match file.read(&mut buf[..want]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(FetchError::Io(e)),
        };
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    if total != size { return Err(FetchError::Size { expected: size, actual: total }); }
    let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if actual != sha256 { return Err(FetchError::Hash); }
    Ok(())
}

struct Guard<'a>(&'a Path, bool);
impl Drop for Guard<'_> {
    fn drop(&mut self) { if !self.1 { let _ = std::fs::remove_file(self.0); } }
}

pub fn fetch_verified(path: &Path, body: impl Read, size: u64, sha256: &str, cancel: &AtomicBool, progress: &mut impl FnMut(u64)) -> Result<(), FetchError> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let out = options.open(path).map_err(FetchError::Io)?;
    let mut guard = Guard(path, false);
    {
        let mut out = out;
        let mut body = body.take(size.saturating_add(1));
        let mut buf = [0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) { return Err(FetchError::Cancelled); }
            let n = match body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(FetchError::Io(e)),
            };
            out.write_all(&buf[..n]).map_err(FetchError::Io)?;
            total += n as u64;
            progress(total);
        }
        out.flush().map_err(FetchError::Io)?;
    }
    if cancel.load(Ordering::Relaxed) { return Err(FetchError::Cancelled); }
    verify(path, size, sha256).map_err(|e| match e { FetchError::Io(e) => FetchError::VerifyIo(e), other => other })?;
    if cancel.load(Ordering::Relaxed) { return Err(FetchError::Cancelled); }
    guard.1 = true;
    Ok(())
}
