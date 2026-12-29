//! Opt-in speech model downloads; no request is started until `download` is called.
use crate::speech_models::Refused;
use std::{io::{Read, Seek, SeekFrom}, path::{Path, PathBuf}, sync::atomic::{AtomicBool, Ordering}, time::Duration};

/// `Translation` is a zip of one language pair; `tree_sha256` is what `open_dir` checks once it is unpacked.
#[derive(PartialEq, Eq, Debug)]
pub enum Kind { Speech, Translation { tree_sha256: &'static str } }
#[derive(PartialEq, Eq, Debug)]
pub struct Model {
    /// SPDX, as in THIRD_PARTY_NOTICES.md; shown to the user before the download.
    pub license: &'static str,
    pub id: &'static str, pub url: &'static str, pub size: u64, pub sha256: &'static str, pub kind: Kind }
/// The only files a translation archive is unpacked into, in the order `tree_sha256` reads them.
pub(crate) const PACK_FILES: [&str; 7] = ["model.bin", "config.json", "shared_vocabulary.json", "source.spm", "target.spm", "LICENSE", "NOTICE"];
pub const MODELS: &[Model] = &[Model {
    kind: Kind::Speech,
    id: "ggml-base-q5_1",
    license: "MIT",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin",
    size: 59_707_625,
    sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
}, Model {
    kind: Kind::Speech,
    id: "ggml-small-q5_1",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin",
    size: 190_085_487,
    sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    license: "MIT",
}, Model {
    kind: Kind::Speech,
    id: "ggml-large-v3-turbo-q5_0",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
    size: 574_041_195,
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    license: "MIT",
}, Model {
    id: "opus-mt-it-en",
    license: "Apache-2.0",
    url: "https://github.com/meska/gnobbi-models/releases/download/v1/opus-mt-it-en-ct2-int8.zip",
    size: 69_539_168,
    sha256: "3b21cbda78024d79ab5eded07a3023355a1b5aad14dd18a8985dd8e5e16e8dae",
    kind: Kind::Translation { tree_sha256: "fefd5eb9dc581c51b16eb517aba8e96955efc579f571da62ca9662590495c76a" },
}, Model {
    id: "opus-mt-en-it",
    license: "Apache-2.0",
    url: "https://github.com/meska/gnobbi-models/releases/download/v1/opus-mt-en-it-ct2-int8.zip",
    size: 69_751_025,
    sha256: "c3a15cb75e59491823896f4b994e395326de66ea3d818d174634e7683fc1b4ff",
    kind: Kind::Translation { tree_sha256: "b988a602545cdcb76a70ddf9936f3c7f71f69734b0040c74feb2502438cfd083" },
}, Model {
    id: "opus-mt-fr-en",
    license: "Apache-2.0",
    url: "https://github.com/meska/gnobbi-models/releases/download/v1/opus-mt-fr-en-ct2-int8.zip",
    size: 63_482_906,
    sha256: "67b6c82dccc5da3a629e4d119fd703d81580ccad1e8ace897740ed18a970b5eb",
    kind: Kind::Translation { tree_sha256: "469bfbb4f003893c5254978f05ff5eca0365b809c0b95b80f455f769dfb046a3" },
}, Model {
    id: "opus-mt-en-fr",
    license: "Apache-2.0",
    url: "https://github.com/meska/gnobbi-models/releases/download/v1/opus-mt-en-fr-ct2-int8.zip",
    size: 62_402_457,
    sha256: "ee924c86e949934492ca14bb001965c726c30abde6ccd81adcbb1f5712d6ce8f",
    kind: Kind::Translation { tree_sha256: "b5d71533ddbe948a47c46fde8454432b1f53ecc9207357e45242cee4b560ed8e" },
}, Model {
    id: "opus-mt-de-en",
    license: "Apache-2.0",
    url: "https://github.com/meska/gnobbi-models/releases/download/v1/opus-mt-de-en-ct2-int8.zip",
    size: 66_519_507,
    sha256: "46d8033d30dbf5c665183869c825ed52fe69e6b05462f72a04ec08124ba93063",
    kind: Kind::Translation { tree_sha256: "022e0b33bc4619aaafc089227a4c4a60f09cca5ed06d544d80c840afe36b6ad2" },
}, Model {
    id: "opus-mt-en-de",
    license: "CC-BY-4.0",
    url: "https://github.com/meska/gnobbi-models/releases/download/v1/opus-mt-en-de-ct2-int8.zip",
    size: 62_914_511,
    sha256: "6961c60f4acf57ad2f1da72a670a3be709f1f6872af8b2c02bc63528d5840cee",
    kind: Kind::Translation { tree_sha256: "1b4bc76f8165c70080306bfbe1fd2dd3c801c22e4b161c81321cd0f446bc3352" },
}, Model {
    id: "opus-mt-es-en",
    license: "Apache-2.0",
    url: "https://github.com/meska/gnobbi-models/releases/download/v1/opus-mt-es-en-ct2-int8.zip",
    size: 67_784_440,
    sha256: "48ed5e7cf496668f46d6713c74322a1633a886e0b0f72b38e8bb90a88a7ae408",
    kind: Kind::Translation { tree_sha256: "6f580e1e2c32b860bb8ed8267a8135fd397f08ed1aa43440e926d146962720ef" },
}, Model {
    id: "opus-mt-en-es",
    license: "Apache-2.0",
    url: "https://github.com/meska/gnobbi-models/releases/download/v1/opus-mt-en-es-ct2-int8.zip",
    size: 68_615_686,
    sha256: "00353003c1267690b8a5d339be0538813c49f64cb6da38b10f694e3152783f11",
    kind: Kind::Translation { tree_sha256: "16ea7ad25b17437e6f0768f0e4eb870abc579b33273581618a3aeabe045fb4d5" },
}];

pub(crate) fn allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https" && matches!(url.host_str(), Some("huggingface.co" | "us.aws.cdn.hf.co" | "cdn-lfs.huggingface.co" | "cas-bridge.xethub.hf.co" | "github.com" | "release-assets.githubusercontent.com"))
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
    match model.kind {
        Kind::Speech => Ok(dirs.models()?.join(format!("{}.bin", model.id))),
        Kind::Translation { .. } => {
            let dir = dirs.models()?.with_file_name("translation");
            crate::create_private_dir(&dir)?;
            Ok(dir.join(model.id))
        }
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf { let mut s = path.as_os_str().to_owned(); s.push(suffix); s.into() }

pub(crate) fn tree_sha256(dir: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for name in PACK_FILES {
        let mut file = std::fs::File::open(dir.join(name))?;
        hash.update(name.as_bytes());
        hash.update(file.metadata()?.len().to_le_bytes());
        std::io::copy(&mut file, &mut hash)?;
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The unpacked translation model, hashed before use: about 90 MB, never on the UI thread.
pub fn open_dir(dirs: &crate::AppDirs, model: &Model) -> Result<PathBuf, String> {
    let Kind::Translation { tree_sha256: expected } = model.kind else { return Err("invalid model".into()) };
    let dir = path(dirs, model).map_err(|e| e.to_string())?;
    if tree_sha256(&dir).map_err(|e| e.to_string())? != expected { return Err("invalid model".into()); }
    Ok(dir)
}

pub fn delete(dirs: &crate::AppDirs, model: &Model) -> std::io::Result<()> {
    let dest = path(dirs, model)?;
    let removed = match model.kind { Kind::Speech => std::fs::remove_file(dest), Kind::Translation { .. } => std::fs::remove_dir_all(dest) };
    match removed { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e), _ => Ok(()) }
}

/// The files that are not the model itself are small: a larger one is not a model.
const SIDE_LIMIT: u64 = 32 << 20;

/// `ZipArchive::new` holds the whole index in memory before anyone can count its entries, so it gets
/// this many bytes of reading: far more than seven entries take.
const INDEX_BUDGET: u64 = 256 << 10;

pub(crate) struct Budget { file: std::fs::File, left: std::rc::Rc<std::cell::Cell<u64>> }

impl Read for Budget {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.file.read(buf)?;
        self.left.set(self.left.get().checked_sub(n as u64).ok_or(std::io::ErrorKind::InvalidData)?);
        Ok(n)
    }
}

impl Seek for Budget {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> { self.file.seek(to) }
}

pub(crate) fn open_zip(path: &Path) -> Result<zip::ZipArchive<Budget>, Refused> {
    let left = std::rc::Rc::new(std::cell::Cell::new(INDEX_BUDGET));
    let zip = zip::ZipArchive::new(Budget { file: std::fs::File::open(path)?, left: left.clone() }).map_err(|_| Refused::Invalid)?;
    // The index is in: the entries are bounded by `unpack`.
    left.set(u64::MAX);
    Ok(zip)
}

/// Only the catalogued names are read from the archive, so no entry can write outside `into`, and only plain files.
/// `limit` counts the bytes actually written, whatever the archive declares.
pub(crate) fn unpack(archive: &Path, into: &Path, limit: u64) -> Result<(), Refused> {
    let mut zip = open_zip(archive)?;
    crate::create_private_dir(into)?;
    let mut left = limit;
    for name in PACK_FILES {
        let entry = zip.by_name(name).map_err(|_| Refused::Invalid)?;
        if !entry.is_file() { return Err(Refused::Invalid); }
        let cap = if name == "model.bin" { left } else { left.min(SIDE_LIMIT) };
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut out = options.open(into.join(name))?;
        let written = std::io::copy(&mut entry.take(cap.saturating_add(1)), &mut out)?;
        if written > cap { return Err(Refused::TooLarge); }
        left -= written;
    }
    Ok(())
}

/// Download, verify and unpack one translation archive; the folder appears only complete and verified.
pub(crate) fn install(client: &reqwest::Client, url: &str, model: &Model, dest: &Path, cancel: &AtomicBool, progress: &mut impl FnMut(u64)) -> Result<(), String> {
    let Kind::Translation { tree_sha256: tree } = model.kind else { return Err("invalid model".into()) };
    let Some(_claim) = claim(dest).map_err(|e| e.to_string())? else { return Err("download in progress".into()) };
    if tree_sha256(dest).is_ok_and(|h| h == tree) { return Ok(()); }
    let (archive, tmp) = (with_suffix(dest, ".zip"), with_suffix(dest, ".tmp"));
    download_with_client(client, url, model.size, model.sha256, &archive, cancel, progress)?;
    let _ = std::fs::remove_dir_all(&tmp);
    // The archive's hash is already verified; «StorageFull» is what the caller reads as a full disk.
    let unpacked = unpack(&archive, &tmp, u64::MAX).map_err(|e| if e == Refused::Storage { "StorageFull".into() } else { format!("{e:?}") }).and_then(|()| {
        if tree_sha256(&tmp).map_err(|e| e.to_string())? != tree { return Err("Hash".into()); }
        if cancel.load(Ordering::Relaxed) { return Err("cancelled".into()); }
        let _ = std::fs::remove_dir_all(dest);
        std::fs::rename(&tmp, dest).map_err(|e| e.to_string())
    });
    let _ = std::fs::remove_file(&archive);
    if unpacked.is_err() { let _ = std::fs::remove_dir_all(&tmp); }
    unpacked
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
    crate::speech_models::cleanup(dirs);
    crate::translation_models::cleanup(dirs);
    let translations = dirs.models()?.with_file_name("translation").is_dir();
    for model in MODELS {
        // `path` creates the folder: who never translated gets no files at startup.
        if matches!(model.kind, Kind::Translation { .. }) && !translations { continue; }
        let dest = path(dirs, model)?;
        let Some(_claim) = claim(&dest)? else { continue };
        match model.kind {
            Kind::Speech => remove_part(&dest)?,
            Kind::Translation { .. } => {
                let archive = with_suffix(&dest, ".zip");
                if let Some(_archive_claim) = claim(&archive)? {
                    remove_part(&archive)?;
                    let _ = std::fs::remove_file(&archive);
                    let _ = std::fs::remove_dir_all(with_suffix(&dest, ".tmp"));
                }
            }
        }
    }
    Ok(())
}
fn part_path(dest: &Path) -> PathBuf { let mut s = dest.as_os_str().to_owned(); s.push(".part"); s.into() }

/// Called only by the explicit download action, on a worker thread.
pub fn download(dirs: &crate::AppDirs, model: &'static Model, cancel: &AtomicBool, progress: &mut impl FnMut(u64)) -> Result<(), String> {
    let url = reqwest::Url::parse(model.url).map_err(|e| e.to_string())?;
    let origin = match model.kind {
        Kind::Speech => url.host_str() == Some("huggingface.co"),
        Kind::Translation { .. } => url.host_str() == Some("github.com") && url.path().starts_with("/meska/gnobbi-models/releases/download/"),
    };
    if !allowed(&url) || !origin { return Err("invalid model URL".into()); }
    let client = crate::http::client_builder().redirect(redirect_policy()).connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())?;
    let dest = path(dirs, model).map_err(|e| e.to_string())?;
    match model.kind {
        Kind::Speech => download_with_client(&client, model.url, model.size, model.sha256, &dest, cancel, progress),
        Kind::Translation { .. } => install(&client, model.url, model, &dest, cancel, progress),
    }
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
