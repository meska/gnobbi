use super::*;
use std::io::Write;
use zip::write::SimpleFileOptions;

const LIMIT: u64 = 64 << 10;

struct Rig { tmp: tempfile::TempDir, dirs: AppDirs }

fn rig() -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = AppDirs { config: tmp.path().join("c"), data: tmp.path().join("d"), cache: tmp.path().join("k") };
    Rig { tmp, dirs }
}

/// A zip of the seven files, `change` replacing or adding entries (`None` leaves one out).
fn pack(rig: &Rig, mark: &str, change: &[(&str, Option<Vec<u8>>)]) -> PathBuf {
    let mut files: Vec<(String, Vec<u8>)> = models::PACK_FILES.iter().map(|n| (n.to_string(), format!("{mark} {n}").into_bytes())).collect();
    for (name, body) in change {
        files.retain(|(n, _)| n != name);
        if let Some(body) = body { files.push((name.to_string(), body.clone())); }
    }
    let path = rig.tmp.path().join("pack.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    for (name, body) in files {
        zip.start_file(name, SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).unwrap();
        zip.write_all(&body).unwrap();
    }
    zip.finish().unwrap();
    path
}

fn load(rig: &Rig, source: &Path) -> Result<(), Refused> { import(&rig.dirs, "en", "nl", source, LIMIT, |_| Ok(())) }

fn left(rig: &Rig) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder(&rig.dirs).unwrap()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// The import is refused as `want` and the model already there is untouched, alone.
fn refused(rig: &Rig, source: &Path, want: Refused) {
    let before = left(rig);
    assert_eq!(load(rig, source), Err(want));
    assert_eq!(left(rig), before, "nothing partial, the model in use stays");
    open(&rig.dirs, "en-nl").unwrap();
}

fn with_model() -> Rig {
    let rig = rig();
    let first = pack(&rig, "first", &[]);
    load(&rig, &first).unwrap();
    rig
}

/// The real material against the real engine: `QA_MATERIAL=<folder with valido/ rotti/ ostili/>`.
#[cfg(feature = "mt-local")]
#[test]
#[ignore = "needs the material"]
fn real_archives() {
    let material = PathBuf::from(std::env::var("QA_MATERIAL").unwrap());
    let rig = rig();
    let zips = |sub: &str| { let mut v: Vec<_> = std::fs::read_dir(material.join(sub)).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "zip")).collect(); v.sort(); v };
    let load = |zip: &Path| import(&rig.dirs, "en", "nl", zip, crate::speech_models::LIMIT, probe);
    let valid = zips("valido").remove(0);
    load(&valid).unwrap();
    let installed = list(&rig.dirs);
    let mut wrong = Vec::new();
    for zip in zips("rotti").into_iter().chain(zips("ostili")) {
        let got = load(&zip);
        println!("{} -> {got:?}", zip.file_name().unwrap().to_string_lossy());
        // A second entry of the same name is indistinguishable after parsing: the first or last one wins.
        let duplicate = zip.to_string_lossy().contains("duplicato") && got.is_ok();
        if duplicate { load(&valid).unwrap(); } else if got.is_ok() || list(&rig.dirs) != installed { wrong.push(zip); load(&valid).unwrap(); }
        assert_eq!(left(&rig).len(), 1, "nothing partial");
    }
    open(&rig.dirs, "en-nl").unwrap();
    assert!(wrong.is_empty(), "accepted: {wrong:?}");
}

#[test]
fn a_valid_archive_becomes_the_model_of_its_pair_and_a_second_one_replaces_it() {
    let rig = with_model();
    let first = list(&rig.dirs)["en-nl"].clone();
    assert_eq!(std::fs::read(open(&rig.dirs, "en-nl").unwrap().join("model.bin")).unwrap(), b"first model.bin");
    load(&rig, &pack(&rig, "second", &[])).unwrap();
    assert_ne!(list(&rig.dirs)["en-nl"], first, "another model, another identity");
    assert_eq!(left(&rig).len(), 1);
    assert!(list(&rig.dirs).contains_key("en-nl") && size(&rig.dirs, "en-nl") > 0);
}

#[test]
fn a_broken_archive_is_refused() {
    let rig = with_model();
    let junk = rig.tmp.path().join("junk");
    std::fs::write(&junk, b"not a zip").unwrap();
    refused(&rig, &junk, Refused::Invalid);
    let whole = std::fs::read(pack(&rig, "x", &[])).unwrap();
    std::fs::write(&junk, &whole[..whole.len() / 2]).unwrap();
    refused(&rig, &junk, Refused::Invalid);
    refused(&rig, &pack(&rig, "x", &[("source.spm", None)]), Refused::Invalid);
    let before = left(&rig);
    let new = pack(&rig, "x", &[]);
    assert_eq!(import(&rig.dirs, "en", "nl", &new, LIMIT, |_| Err(Refused::Invalid)), Err(Refused::Invalid), "the engine cannot load it");
    assert_eq!(left(&rig), before);
}

#[test]
fn a_hostile_archive_is_refused() {
    let rig = with_model();
    // Past the limit once unpacked, small as a file: the model, then a side file within the total.
    refused(&rig, &pack(&rig, "x", &[("model.bin", Some(vec![0; LIMIT as usize + 1]))]), Refused::TooLarge);
    refused(&rig, &pack(&rig, "x", &[("config.json", Some(vec![0; LIMIT as usize]))]), Refused::TooLarge);
    // A file that is itself too large.
    let big = rig.tmp.path().join("big");
    std::fs::write(&big, vec![0; LIMIT as usize + 1]).unwrap();
    refused(&rig, &big, Refused::TooLarge);
    // Anything beyond the seven names, traversal included.
    for extra in ["../escaped", "/tmp/escaped", "run.sh"] {
        refused(&rig, &pack(&rig, "x", &[(extra, Some(b"x".to_vec()))]), Refused::Invalid);
    }
    assert!(!folder(&rig.dirs).unwrap().parent().unwrap().join("escaped").exists());
    // A link in place of a file.
    let path = rig.tmp.path().join("link.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    for name in models::PACK_FILES {
        if name == "model.bin" {
            zip.add_symlink(name, "/etc/hosts", SimpleFileOptions::default()).unwrap();
        } else {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
        }
    }
    zip.finish().unwrap();
    refused(&rig, &path, Refused::Invalid);
}

#[test]
fn only_two_different_known_languages_make_a_pair() {
    let rig = rig();
    let zip = pack(&rig, "x", &[]);
    for (from, to) in [("en", "en"), ("../x", "en"), ("en", "xx")] {
        assert_eq!(import(&rig.dirs, from, to, &zip, LIMIT, |_| Ok(())), Err(Refused::Invalid), "{from}>{to}");
    }
}

#[test]
fn delete_removes_only_that_pair_and_the_catalogued_pack_stays() {
    let rig = with_model();
    let catalogued = folder(&rig.dirs).unwrap().join("opus-mt-en-it");
    std::fs::create_dir(&catalogued).unwrap();
    import(&rig.dirs, "en", "it", &pack(&rig, "own", &[]), LIMIT, |_| Ok(())).unwrap();
    delete(&rig.dirs, "en-it").unwrap();
    assert_eq!(list(&rig.dirs).keys().collect::<Vec<_>>(), ["en-nl"]);
    assert!(catalogued.is_dir(), "back to the default");
    delete(&rig.dirs, "en-nl").unwrap();
    assert!(list(&rig.dirs).is_empty() && open(&rig.dirs, "en-nl").is_err());
}

#[test]
fn a_damaged_model_does_not_open_and_a_partial_copy_is_cleaned_up() {
    let rig = with_model();
    std::fs::write(open(&rig.dirs, "en-nl").unwrap().join("config.json"), b"changed").unwrap();
    assert!(open(&rig.dirs, "en-nl").is_err() && list(&rig.dirs).is_empty(), "removed: back to the catalogued one");
    let partial = folder(&rig.dirs).unwrap().join("custom-en-de.tmp");
    std::fs::create_dir(&partial).unwrap();
    assert!(!list(&rig.dirs).contains_key("en-de"));
    cleanup(&rig.dirs);
    assert!(!partial.exists() && left(&rig).is_empty());
}

/// The index of an archive is all read in memory before its entries can be counted.
#[test]
fn an_archive_with_a_huge_index_is_refused_before_it_is_read() {
    let names: Vec<_> = (0..8000).map(|i| format!("{i:08}")).collect();
    let entries: Vec<_> = names.iter().map(|n| (n.as_str(), Some(Vec::new()))).collect();
    let rig = with_model();
    let zip = pack(&rig, "x", &entries);
    assert!(models::open_zip(&zip).is_err());
    assert_eq!(import(&rig.dirs, "en", "nl", &zip, u64::MAX, |_| Ok(())), Err(Refused::Invalid));
    assert!(models::open_zip(&pack(&rig, "x", &[])).is_ok());
}

/// The one that failed may already have been replaced: a model just loaded stays.
#[test]
fn a_damaged_model_is_removed_and_not_the_one_loaded_meanwhile() {
    let rig = with_model();
    let old = list(&rig.dirs)["en-nl"].clone();
    let dir = folder(&rig.dirs).unwrap();
    std::fs::rename(dir.join(&old), rig.tmp.path().join("aside")).unwrap();
    load(&rig, &pack(&rig, "second", &[])).unwrap();
    std::fs::rename(rig.tmp.path().join("aside"), dir.join(&old)).unwrap();
    std::fs::write(dir.join(&old).join("config.json"), b"changed").unwrap();
    let new = left(&rig).into_iter().find(|n| *n != old).unwrap();
    assert!(open_named(&rig.dirs, &old).is_err());
    assert_eq!(left(&rig), [new]);
    open(&rig.dirs, "en-nl").unwrap();
}
