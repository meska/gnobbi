//! The user's own translation models: a zip laid out like a catalogued one, for one language pair.
//! Kept as `translation/custom-<from>-<to>-<tree sha256>`: the folder name is its identity and its integrity check.
use std::{collections::BTreeMap, path::{Path, PathBuf}};
use crate::{AppDirs, models, speech_models::Refused};
use matrix_engine::transcribe::MODEL_LANGUAGES;

const PREFIX: &str = "custom-";

/// Next to the speech models, as the catalogued packs. Only an import creates it: who never translated gets no files.
fn folder(dirs: &AppDirs) -> std::io::Result<PathBuf> {
    Ok(dirs.models()?.with_file_name("translation"))
}

fn language(code: &str) -> bool { MODEL_LANGUAGES.iter().any(|(c, _)| *c == code) }

/// «custom-en-nl-<sha>» → («en-nl», sha). Anything else (a partial `.tmp` too) is not a model.
fn parse(name: &str) -> Option<(&str, &str)> {
    let (pair, hash) = name.strip_prefix(PREFIX)?.rsplit_once('-')?;
    let (from, to) = pair.split_once('-')?;
    (language(from) && language(to) && from != to && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some((pair, hash))
}

/// The own models on this device: pair → folder name.
pub fn list(dirs: &AppDirs) -> BTreeMap<String, String> {
    let Ok(entries) = folder(dirs).and_then(std::fs::read_dir) else { return Default::default() };
    entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).filter_map(|e| {
        let name = e.file_name().into_string().ok()?;
        Some((parse(&name)?.0.to_owned(), name))
    }).collect()
}

/// Bytes of the model of `pair`.
pub fn size(dirs: &AppDirs, pair: &str) -> u64 {
    let Some(dir) = list(dirs).remove(pair).and_then(|name| Some(folder(dirs).ok()?.join(name))) else { return 0 };
    models::PACK_FILES.iter().filter_map(|f| dir.join(f).metadata().ok()).map(|m| m.len()).sum()
}

/// Tells the translation which pairs have an own model. After every change, and at startup.
pub fn refresh(dirs: &AppDirs) {
    matrix_engine::transcribe::set_own_models(list(dirs));
}

/// Whether the engine loads the unpacked model in `dir` and translates with it. Never on the UI thread.
#[cfg(feature = "mt-local")]
pub fn probe(dir: &Path) -> Result<(), Refused> {
    let size = dir.join("model.bin").metadata()?.len();
    if !crate::speech_models::room(size, crate::speech_models::available_memory()) { return Err(Refused::Memory); }
    matrix_engine::translate::probe(dir.to_owned()).map_err(|_| Refused::Invalid)
}

/// The model of `pair`, checked before use. Reads it all: never on the UI thread.
pub fn open(dirs: &AppDirs, pair: &str) -> Result<PathBuf, String> {
    open_named(dirs, &list(dirs).remove(pair).ok_or("invalid model")?)
}

/// A damaged folder is removed, it alone: an import of the pair may have just finished.
fn open_named(dirs: &AppDirs, name: &str) -> Result<PathBuf, String> {
    let dir = folder(dirs).map_err(|e| e.to_string())?.join(name);
    if parse(name).map(|(_, hash)| hash) != models::tree_sha256(&dir).ok().as_deref() {
        let _ = std::fs::remove_dir_all(&dir);
        return Err("invalid model".into());
    }
    Ok(dir)
}

fn remove(dir: &Path, wanted: impl Fn(&str) -> bool) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)?.flatten() {
        if entry.file_name().to_str().is_some_and(&wanted) { std::fs::remove_dir_all(entry.path())?; }
    }
    Ok(())
}

/// Back to the catalogued model of `pair`, or to none.
pub fn delete(dirs: &AppDirs, pair: &str) -> std::io::Result<()> {
    remove(&folder(dirs)?, |name| parse(name).is_some_and(|(p, _)| p == pair))
}

/// Partial copies left by a killed import.
pub(crate) fn cleanup(dirs: &AppDirs) {
    if let Ok(dir) = folder(dirs) { let _ = remove(&dir, |name| name.starts_with(PREFIX) && name.ends_with(".tmp")); }
}

/// Unpacks `source`, has `probe` load it and puts it in place of the previous own model of the pair.
/// A failure leaves the previous one as it was. Slow: never on the UI thread.
pub fn import(dirs: &AppDirs, from: &str, to: &str, source: &Path, limit: u64, probe: impl FnOnce(&Path) -> Result<(), Refused>) -> Result<(), Refused> {
    if !language(from) || !language(to) || from == to { return Err(Refused::Invalid); }
    let dir = folder(dirs)?;
    crate::create_private_dir(&dir)?;
    let pair = format!("{from}-{to}");
    let tmp = dir.join(format!("{PREFIX}{pair}.tmp"));
    let _ = std::fs::remove_dir_all(&tmp);
    let done = (|| {
        let meta = std::fs::metadata(source)?;
        if !meta.is_file() { return Err(Refused::Invalid); }
        if meta.len() > limit { return Err(Refused::TooLarge); }
        // Exactly the seven files: nothing else comes along.
        let entries = models::open_zip(source)?.len();
        if entries != models::PACK_FILES.len() { return Err(Refused::Invalid); }
        models::unpack(source, &tmp, limit)?;
        probe(&tmp)?;
        let name = format!("{PREFIX}{pair}-{}", models::tree_sha256(&tmp)?);
        let dest = dir.join(&name);
        if dest.is_dir() { std::fs::remove_dir_all(&dest)?; }
        std::fs::rename(&tmp, &dest)?;
        remove(&dir, |other| other != name && parse(other).is_some_and(|(p, _)| p == pair))?;
        Ok(())
    })();
    if done.is_err() { let _ = std::fs::remove_dir_all(&tmp); }
    done
}

#[cfg(test)]
#[path = "translation_models_tests.rs"]
mod tests;
