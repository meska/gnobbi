use super::*;

fn ints(out: &mut Vec<u8>, values: &[i32]) { for v in values { out.extend_from_slice(&v.to_le_bytes()); } }

/// The smallest file with the layout of a real one: base hyperparameters, two words, one Q5_1 tensor.
fn ggml(tag: u8) -> Vec<u8> {
    let mut f = Vec::new();
    ints(&mut f, &[0x6767_6d6c, 51865, 1500, 512, 8, 6, 448, 512, 8, 6, 80, 1009]);
    ints(&mut f, &[80, 201]);
    f.extend(vec![0; 80 * 201 * 4]);
    ints(&mut f, &[2, 1]);
    f.push(tag);
    ints(&mut f, &[0]);
    ints(&mut f, &[2, 1, 7, 32, 2]);
    f.push(b'w');
    f.extend([0; 48]);
    f
}

fn dirs(tmp: &Path) -> AppDirs { AppDirs { config: tmp.join("c"), data: tmp.join("d"), cache: tmp.join("k") } }

fn file(tmp: &Path, bytes: &[u8]) -> PathBuf {
    let path = tmp.join("source.bin");
    std::fs::write(&path, bytes).unwrap();
    path
}

/// The value at `at` (in i32 words from the start) replaced.
fn patched(at: usize, value: i32) -> Vec<u8> {
    let mut f = ggml(b'a');
    f[at * 4..at * 4 + 4].copy_from_slice(&value.to_le_bytes());
    f
}

#[test]
fn a_broken_or_foreign_file_is_refused_and_leaves_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let good = ggml(b'a');
    assert_eq!(validate(&file(tmp.path(), &good), LIMIT), Ok(()));
    let tensors = good.len() - (5 * 4 + 1 + 48);
    let mut bad: Vec<(String, Vec<u8>)> = [
        ("empty", Vec::new()), ("text", b"not a model at all".to_vec()), ("gguf", [b"GGUF".as_slice(), &good[4..]].concat()),
        ("cut in the header", good[..40].to_vec()), ("cut in the filters", good[..1000].to_vec()), ("cut in a tensor", good[..good.len() - 1].to_vec()),
        ("no tensors", good[..tensors].to_vec()), ("trailing bytes", [good.as_slice(), &[0; 4]].concat()),
    ].map(|(n, b)| (n.to_owned(), b)).into();
    // vocabulary, audio layers, mel bands, ftype, filter count, FFT size.
    for (at, value) in [(1, i32::MAX), (5, 7), (10, -1), (11, 99), (12, 1 << 20), (13, 1 << 30)] { bad.push((format!("word {at} = {value}"), patched(at, value))); }
    for (name, field, value) in [("dimensions", 0, 9), ("name length", 1, -1), ("tensor type", 2, 40), ("tensor shape", 3, i32::MAX)] {
        let mut f = good.clone();
        f[tensors + field * 4..tensors + field * 4 + 4].copy_from_slice(&i32::to_le_bytes(value));
        bad.push((name.into(), f));
    }
    for (name, bytes) in bad {
        assert_eq!(import(&dirs, &file(tmp.path(), &bytes), LIMIT), Err(Refused::Invalid), "{name}");
        assert_eq!(std::fs::read_dir(dirs.models().unwrap()).map_or(0, |d| d.count()), 0, "{name}");
    }
    assert_eq!(import(&dirs, &file(tmp.path(), &good), good.len() as u64 - 1), Err(Refused::TooLarge));
    assert_eq!(import(&dirs, &tmp.path().join("missing"), LIMIT), Err(Refused::Invalid));
    assert_eq!(import(&dirs, tmp.path(), LIMIT), Err(Refused::Invalid), "a folder");
}

#[test]
fn each_own_file_has_its_identity_replaces_the_previous_one_and_is_checked_again() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    assert_eq!((custom(&dirs), selected(&dirs)), (None, DEFAULT.to_owned()));
    let first = import(&dirs, &file(tmp.path(), &ggml(b'a')), LIMIT).unwrap();
    assert!(is_custom(&first) && verify(&dirs, &first));
    assert_eq!(custom(&dirs), Some((first.clone(), ggml(b'a').len() as u64)));
    let second = import(&dirs, &file(tmp.path(), &ggml(b'b')), LIMIT).unwrap();
    assert_ne!(first, second);
    assert!(!path(&dirs, &first).unwrap().exists() && verify(&dirs, &second));
    select(&dirs, &second).unwrap();
    assert_eq!(selected(&dirs), second);
    std::fs::write(path(&dirs, &second).unwrap(), ggml(b'c')).unwrap();
    assert!(!verify(&dirs, &second), "an altered file does not reach whisper");
    for id in ["../x", "custom-../../etc", "opus-mt-it-en", ""] {
        assert!(path(&dirs, id).is_none(), "{id:?}");
        select(&dirs, id).unwrap();
        assert_eq!(selected(&dirs), DEFAULT, "{id:?}");
    }
}

#[test]
fn without_a_choice_a_computer_takes_small_and_keeps_base_until_small_is_here() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let (base, small) = ("ggml-base-q5_1", "ggml-small-q5_1");
    let want = if cfg!(any(target_os = "linux", windows)) { small } else { base };
    assert_eq!((DEFAULT, selected(&dirs).as_str()), (want, want), "nothing on the device");
    std::fs::write(path(&dirs, base).unwrap(), b"x").unwrap();
    assert_eq!(selected(&dirs), base, "who has Base keeps transcribing with it");
    select(&dirs, small).unwrap();
    assert_eq!(selected(&dirs), small, "a choice stays, downloaded or not");
    forget(&dirs).unwrap();
    forget(&dirs).unwrap();
    assert_eq!(selected(&dirs), base);
    std::fs::write(path(&dirs, small).unwrap(), b"x").unwrap();
    assert_eq!(selected(&dirs), want, "Small is here: it takes over");
    select(&dirs, base).unwrap();
    assert_eq!(selected(&dirs), base);
}

#[test]
fn the_catalogue_is_pinned_on_the_same_host_and_revision() {
    for (id, _) in catalogue() {
        let model = catalogued(id).expect(id);
        assert_eq!(model.url, format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/{id}.bin"));
        assert!(model.sha256.len() == 64 && model.size < LIMIT.max(600 << 20), "{id}");
    }
    assert_eq!(catalogue().map(|(id, _)| (model(id).size + 500_000) / 1_000_000), [60, 190, 574]);
}

/// The catalogue's real files pass the check that own files must pass: `STT_TEST_MODELS=<folder of .bin>`.
#[test]
#[ignore = "requires STT_TEST_MODELS with the catalogued files"]
fn the_real_catalogue_files_are_valid_and_match_their_pins() {
    let folder = PathBuf::from(std::env::var_os("STT_TEST_MODELS").expect("STT_TEST_MODELS"));
    for (id, _) in catalogue() {
        let path = folder.join(format!("{id}.bin"));
        assert_eq!(validate(&path, LIMIT), Ok(()), "{id}");
        let (hash, size) = sha256(&mut std::fs::File::open(path).unwrap(), &mut std::io::sink()).unwrap();
        let model = catalogued(id).unwrap();
        assert_eq!((hash.as_str(), size), (model.sha256, model.size), "{id}");
    }
}

const HEAD: [i32; 11] = [51865, 1500, 512, 8, 6, 448, 512, 8, 6, 80, 1009];

struct Parts { head: [i32; 11], words: Vec<usize>, name: usize, kind: i32, dims: Vec<i32>, data: usize }

impl Default for Parts {
    fn default() -> Self { Self { head: HEAD, words: vec![1, 0], name: 1, kind: 0, dims: vec![4], data: 16 } }
}

/// A file whose lengths all agree with what it declares: only the value under test is out of bounds.
fn build(p: Parts) -> Vec<u8> {
    let mut f = Vec::new();
    ints(&mut f, &[0x6767_6d6c]);
    ints(&mut f, &p.head);
    ints(&mut f, &[p.head[9], 201]);
    f.extend(vec![0; p.head[9] as usize * 201 * 4]);
    ints(&mut f, &[p.words.len() as i32]);
    for len in p.words { ints(&mut f, &[len as i32]); f.extend(vec![b'x'; len]); }
    ints(&mut f, &[p.dims.len() as i32, p.name as i32, p.kind]);
    ints(&mut f, &p.dims);
    f.extend(vec![b'n'; p.name]);
    f.extend(vec![0; p.data]);
    f
}

#[test]
fn every_bound_refuses_an_otherwise_coherent_file() {
    let tmp = tempfile::tempdir().unwrap();
    let head = |at: usize, value: i32| { let mut head = HEAD; head[at] = value; Parts { head, ..Default::default() } };
    let check = |p: Parts| validate(&file(tmp.path(), &build(p)), LIMIT);
    for (name, good) in [
        ("plain", Parts::default()), ("4 dimensions", Parts { dims: vec![4, 1, 1, 1], ..Default::default() }),
        ("longest word and name", Parts { words: vec![1024], name: 128, ..Default::default() }),
    ] { assert_eq!(check(good), Ok(()), "{name}"); }
    for (name, bad) in [
        ("5 dimensions", Parts { dims: vec![4, 1, 1, 1, 1], ..Default::default() }),
        ("no dimensions", Parts { dims: vec![], data: 4, ..Default::default() }),
        ("unknown tensor type", Parts { kind: 4, ..Default::default() }),
        ("audio context", head(1, 1501)),
        ("audio heads", { let mut p = head(3, 9); p.head[7] = 9; p }),
        ("text state", head(6, 384)),
        ("text context", head(5, 449)),
        ("text heads", head(7, 9)),
        ("no text layer", head(8, 0)),
        ("33 text layers", head(8, 33)),
        ("no words", Parts { words: vec![], ..Default::default() }),
        ("more words than the vocabulary", Parts { words: vec![0; 51866], ..Default::default() }),
        ("word length", Parts { words: vec![1025], ..Default::default() }),
        ("no name", Parts { name: 0, ..Default::default() }),
        ("name length", Parts { name: 129, ..Default::default() }),
        ("zero dimension", Parts { dims: vec![0], data: 0, ..Default::default() }),
        ("values not a whole block", Parts { kind: 2, dims: vec![33], data: 18, ..Default::default() }),
        ("quantisation version", head(10, 3001)),
        ("mel bands", head(9, 81)),
    ] { assert_eq!(check(bad), Err(Refused::Invalid), "{name}"); }
}

#[test]
fn an_own_id_is_hex_only_so_it_is_never_a_path() {
    let dirs = dirs(Path::new("/nowhere"));
    for h in [format!("../../{}", "a".repeat(58)), "A".repeat(64), "g".repeat(64)] {
        assert_eq!(h.len(), 64);
        let id = format!("custom-{h}");
        assert!(!is_custom(&id) && path(&dirs, &id).is_none(), "{id}");
    }
}

#[test]
fn a_model_needs_about_250_mb_plus_one_and_a_half_times_its_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let own = import(&dirs, &file(tmp.path(), &ggml(b'a')), LIMIT).unwrap();
    let size = ggml(b'a').len() as u64;
    let need = (250 << 20) + size + size / 2;
    assert!(fits(&dirs, &own, Some(need)) && !fits(&dirs, &own, Some(need - 1)));
    // A catalogued file is measured the same way.
    let small = path(&dirs, "ggml-small-q5_1").unwrap();
    std::fs::File::create(&small).unwrap().set_len(200 << 20).unwrap();
    assert!(fits(&dirs, "ggml-small-q5_1", Some(550 << 20)) && !fits(&dirs, "ggml-small-q5_1", Some((550 << 20) - 1)));
    assert!(fits(&dirs, &own, None), "memory that cannot be read does not block");
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "windows", target_os = "macos"))]
#[test]
fn the_free_memory_of_this_device_is_read() {
    // Far above what the figure would be if the kB of /proc/meminfo were taken as bytes.
    assert!(available_memory().is_some_and(|free| free > 256 << 20));
}

/// Sparse, so that a tensor of more than a gigabyte costs no disk: only its length counts.
#[test]
fn a_tensor_holds_at_most_i32_max_values() {
    let tmp = tempfile::tempdir().unwrap();
    for (dims, want) in [(vec![i32::MAX - 31], Ok(())), (vec![1 << 30, 2], Err(Refused::Invalid))] {
        let bytes = dims.iter().map(|&d| d as u64).product::<u64>() / 32 * 18;
        let path = file(tmp.path(), &build(Parts { kind: 2, dims: dims.clone(), data: 0, ..Default::default() }));
        let out = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        out.set_len(out.metadata().unwrap().len() + bytes).unwrap();
        assert_eq!(validate(&path, u64::MAX), want, "{dims:?}");
    }
}

#[test]
fn an_own_file_over_the_limit_fails_verification_even_with_its_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let (hash, _) = sha256(&mut std::io::repeat(0).take(LIMIT + 1), &mut std::io::sink()).unwrap();
    let id = format!("custom-{hash}");
    std::fs::File::create(path(&dirs, &id).unwrap()).unwrap().set_len(LIMIT + 1).unwrap();
    assert!(!verify(&dirs, &id));
}

/// The part is a link to the source, so opening it empties the source: it changes after the first check.
#[cfg(unix)]
#[test]
fn a_source_that_changes_during_the_copy_is_refused_and_leaves_no_part() {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = dirs(tmp.path());
    let source = file(tmp.path(), &ggml(b'a'));
    std::os::unix::fs::symlink(&source, dirs.models().unwrap().join(PART)).unwrap();
    assert_eq!(import(&dirs, &source, LIMIT), Err(Refused::Invalid));
    assert_eq!(std::fs::read_dir(dirs.models().unwrap()).unwrap().count(), 0);
}
