//! Opt-in speech model downloads; no request is started until `download` is called.
use std::{io::{Read, Seek, SeekFrom}, path::{Path, PathBuf}, sync::atomic::{AtomicBool, Ordering}, time::Duration};

pub struct Model { pub id: &'static str, pub url: &'static str, pub size: u64, pub sha256: &'static str }
pub const MODELS: &[Model] = &[Model {
    id: "ggml-base-q5_1",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin",
    size: 59_707_625,
    sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
}];

pub(crate) fn allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https" && matches!(url.host_str(), Some("huggingface.co" | "us.aws.cdn.hf.co" | "cdn-lfs.huggingface.co" | "cas-bridge.xethub.hf.co"))
}
pub(crate) fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|a| {
        if a.previous().len() < 4 && allowed(a.url()) { a.follow() } else { a.stop() }
    })
}

pub fn path(dirs: &crate::AppDirs, model: &Model) -> std::io::Result<PathBuf> {
    if model.id.is_empty() || !model.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid model id"));
    }
    Ok(dirs.models()?.join(format!("{}.bin", model.id)))
}

/// The returned file is checked before use, not trusted merely because it exists.
pub fn open(dirs: &crate::AppDirs, model: &'static Model) -> Result<std::fs::File, String> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path(dirs, model).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let count = std::io::copy(&mut (&mut file).take(model.size.saturating_add(1)), &mut hash).map_err(|e| e.to_string())?;
    let actual: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if count != model.size || actual != model.sha256 { return Err("invalid model".into()); }
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    Ok(file)
}

/// Exclusive claim on a model's partial, held for the whole download and released by the OS if the process dies:
/// whoever holds it owns `.part`; without it, any `.part` is an orphan. `None` = another download is alive.
fn claim(dest: &Path) -> std::io::Result<Option<std::fs::File>> {
    let mut lock = dest.as_os_str().to_owned(); lock.push(".lock");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(lock)?;
    match file.try_lock() { Ok(()) => Ok(Some(file)), Err(std::fs::TryLockError::WouldBlock) => Ok(None), Err(std::fs::TryLockError::Error(e)) => Err(e) }
}
fn remove_part(dest: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(part_path(dest)) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e), _ => Ok(()) }
}

/// Remove orphan partials of catalogued models (those no live download holds), at startup.
pub fn cleanup(dirs: &crate::AppDirs) -> std::io::Result<()> {
    for model in MODELS {
        let dest = path(dirs, model)?;
        if let Some(_claim) = claim(&dest)? { remove_part(&dest)?; }
    }
    Ok(())
}
fn part_path(dest: &Path) -> PathBuf { let mut s = dest.as_os_str().to_owned(); s.push(".part"); s.into() }

/// Called only by the explicit download action, on a worker thread.
pub fn download(dirs: &crate::AppDirs, model: &'static Model, cancel: &AtomicBool, progress: &mut impl FnMut(u64)) -> Result<(), String> {
    let url = reqwest::Url::parse(model.url).map_err(|e| e.to_string())?;
    if !allowed(&url) || url.host_str() != Some("huggingface.co") { return Err("invalid model URL".into()); }
    let client = crate::http::client_builder().redirect(redirect_policy()).connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())?;
    download_with_client(&client, model.url, model.size, model.sha256, &path(dirs, model).map_err(|e| e.to_string())?, cancel, progress)
}

async fn cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) { tokio::time::sleep(Duration::from_millis(100)).await; }
}
struct Body<'a> { rt: &'a tokio::runtime::Runtime, response: reqwest::Response, cancel: &'a AtomicBool, buf: Vec<u8>, pos: usize }
impl Read for Body<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.pos == self.buf.len() {
            let next = self.rt.block_on(async { tokio::select! {
                _ = cancelled(self.cancel) => Err(std::io::Error::from(std::io::ErrorKind::Interrupted)),
                chunk = self.response.chunk() => chunk.map_err(std::io::Error::other),
            } })?;
            match next { Some(bytes) => { self.buf = bytes.to_vec(); self.pos = 0; }, None => return Ok(0) }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos+n]); self.pos += n; Ok(n)
    }
}
struct Partial(PathBuf);
impl Drop for Partial { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }

pub(crate) fn download_with_client(client: &reqwest::Client, url: &str, size: u64, sha256: &str, dest: &Path, cancel: &AtomicBool, progress: &mut impl FnMut(u64)) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) { return Err("cancelled".into()); }
    let Some(_claim) = claim(dest).map_err(|e| e.to_string())? else { return Err("download in progress".into()) };
    remove_part(dest).map_err(|e| e.to_string())?; // held claim: a leftover is an orphan of a killed download
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let response = rt.block_on(async { tokio::select! {
        _ = cancelled(cancel) => Err("cancelled".to_owned()),
        res = client.get(url).send() => res.map_err(|e| e.to_string()),
    } })?;
    if response.status() != reqwest::StatusCode::OK { return Err("download status".into()); }
    if response.content_length().is_some_and(|n| n != size) { return Err("wrong content length".into()); }
    let part = part_path(dest);
    // The verified writer owns the path only after create_new succeeds.
    crate::verified_download::fetch_verified(&part, Body { rt: &rt, response, cancel, buf: Vec::new(), pos: 0 }, size, sha256, cancel, progress).map_err(|e| format!("{e:?}"))?;
    let _guard = Partial(part.clone());
    if cancel.load(Ordering::Relaxed) { return Err("cancelled".into()); }
    std::fs::rename(part, dest).map_err(|e| e.to_string())?;
    Ok(())
}
