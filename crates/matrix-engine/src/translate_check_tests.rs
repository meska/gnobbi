//! A pack small enough to build here, which the real engine loads and runs.
use std::path::Path;

const WORDS: u32 = 30;
const D: u32 = 8;

#[derive(Clone)]
struct Var { name: String, dims: Vec<u32>, kind: u8, data: Vec<u8> }

fn var(name: &str, dims: &[u32], kind: u8, data: Vec<u8>) -> Var { Var { name: name.into(), dims: dims.into(), kind, data } }
fn floats(name: &str, dims: &[u32], value: f32) -> Var {
    var(name, dims, 0, value.to_le_bytes().repeat(dims.iter().product::<u32>() as usize))
}
fn byte(name: &str, value: i8) -> Var { var(name, &[], 1, vec![value as u8]) }
fn short(name: &str, value: i16) -> Var { var(name, &[], 2, value.to_le_bytes().into()) }

fn weight(out: &mut Vec<Var>, scope: &str, rows: u32) {
    let data = (0..rows * D).map(|i| (i % 7) as u8).collect();
    out.push(var(&format!("{scope}/weight"), &[rows, D], 1, data));
    out.push(floats(&format!("{scope}/weight_scale"), &[rows], 100.));
}

fn model() -> Vec<Var> {
    let mut v = Vec::new();
    weight(&mut v, "decoder/embeddings", WORDS);
    v.push(floats("decoder/projection/bias", &[WORDS], 0.));
    v.push(floats("decoder/position_encodings/encodings", &[512, D], 0.1));
    for side in ["encoder", "decoder"] {
        v.extend([short(&format!("{side}/num_heads"), 2), byte(&format!("{side}/pre_norm"), 0), byte(&format!("{side}/activation"), 2)]);
        let mut blocks = vec![("self_attention", vec![(3 * D, D), (D, D)]), ("ffn", vec![(16, D), (D, 16)])];
        if side == "decoder" { blocks.push(("attention", vec![(D, D), (2 * D, D), (D, D)])); }
        for (block, linears) in blocks {
            let scope = format!("{side}/layer_0/{block}");
            v.push(floats(&format!("{scope}/layer_norm/gamma"), &[D], 1.));
            v.push(floats(&format!("{scope}/layer_norm/beta"), &[D], 0.));
            for (i, (rows, cols)) in linears.into_iter().enumerate() {
                let linear = format!("{scope}/linear_{i}");
                v.push(var(&format!("{linear}/weight"), &[rows, cols], 1, (0..rows * cols).map(|i| (i % 5) as u8).collect()));
                v.push(floats(&format!("{linear}/weight_scale"), &[rows], 100.));
                v.push(floats(&format!("{linear}/bias"), &[rows], 0.));
            }
        }
    }
    v.push(short("decoder/alignment_layer", -1));
    v
}

fn write(dir: &Path, vars: &[Var]) {
    write_with(dir, vars, &[("decoder/projection/weight", "decoder/embeddings/weight"), ("encoder/embeddings_0/weight", "decoder/embeddings/weight"),
        ("encoder/position_encodings/encodings", "decoder/position_encodings/encodings")]);
}

fn write_with(dir: &Path, vars: &[Var], aliases: &[(&str, &str)]) {
    fn string(out: &mut Vec<u8>, s: &str) {
        out.extend((s.len() as u16 + 1).to_le_bytes());
        out.extend(s.as_bytes());
        out.push(0);
    }
    let mut out = 6_u32.to_le_bytes().to_vec();
    string(&mut out, "TransformerSpec");
    out.extend(7_u32.to_le_bytes());
    out.extend((vars.len() as u32).to_le_bytes());
    for v in vars {
        string(&mut out, &v.name);
        out.push(v.dims.len() as u8);
        v.dims.iter().for_each(|d| out.extend(d.to_le_bytes()));
        out.push(v.kind);
        out.extend((v.data.len() as u32).to_le_bytes());
        out.extend(&v.data);
    }
    out.extend((aliases.len() as u32).to_le_bytes());
    for (alias, target) in aliases {
        string(&mut out, alias);
        string(&mut out, target);
    }
    std::fs::write(dir.join("model.bin"), out).unwrap();
}

/// A SentencePiece model in its protobuf: the three special pieces, «▁» and the letters.
fn spm() -> (Vec<u8>, Vec<String>) {
    let mut words: Vec<String> = ["<unk>", "<s>", "</s>", "▁"].map(String::from).into();
    words.extend(('a'..='z').map(String::from));
    let mut out = Vec::new();
    for (i, word) in words.iter().enumerate() {
        let mut piece = vec![0x0a, word.len() as u8];
        piece.extend(word.as_bytes());
        piece.push(0x15);
        piece.extend((-1_f32).to_le_bytes());
        piece.extend([0x18, match i { 0 => 2, 1 | 2 => 3, _ => 1 }]);
        out.extend([0x0a, piece.len() as u8]);
        out.extend(piece);
    }
    (out, words)
}

const CONFIG: &str = r#"{"add_source_bos":false,"add_source_eos":false,"bos_token":"<s>","decoder_start_token":"</s>","eos_token":"</s>","layer_norm_epsilon":null,"multi_query_attention":false,"unk_token":"<unk>"}"#;

fn pack(vars: &[Var]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let (tokenizer, words) = spm();
    assert_eq!(words.len(), WORDS as usize);
    for name in ["source.spm", "target.spm"] { std::fs::write(tmp.path().join(name), &tokenizer).unwrap(); }
    // As a Marian vocabulary: no «<s>», though the configuration names it.
    let words: Vec<&str> = words.iter().map(|w| if w == "<s>" { "<pad>" } else { w }).collect();
    std::fs::write(tmp.path().join("shared_vocabulary.json"), serde_json::to_vec(&words).unwrap()).unwrap();
    std::fs::write(tmp.path().join("config.json"), CONFIG).unwrap();
    write(tmp.path(), vars);
    tmp
}

fn probe(vars: &[Var]) -> bool {
    super::super::probe(pack(vars).path().to_owned()).is_ok()
}

fn with(name: &str, change: impl Fn(&mut Var)) -> Vec<Var> {
    let mut vars = model();
    change(vars.iter_mut().find(|v| v.name == name).unwrap());
    vars
}

#[test]
fn a_small_pack_loads_and_translates() {
    assert!(probe(&model()));
}

#[test]
fn a_pack_with_64_layers_a_side_is_accepted() {
    let mut vars = model();
    let layer: Vec<Var> = vars.iter().filter(|v| v.name.contains("/layer_0/")).cloned().collect();
    for i in 1..64 {
        vars.extend(layer.iter().map(|v| Var { name: v.name.replace("/layer_0/", &format!("/layer_{i}/")), ..v.clone() }));
    }
    assert!(super::pack(pack(&vars).path()).is_some());
}

/// Both ended the process inside CTranslate2.
#[test]
fn a_layer_that_does_not_exist_is_refused() {
    assert!(!probe(&with("decoder/alignment_layer", |v| v.data = 257_i16.to_le_bytes().into())));
}

#[test]
fn embeddings_shorter_than_the_vocabulary_are_refused() {
    let mut vars = with("decoder/embeddings/weight", |v| (v.dims[0], v.data) = (1, v.data[..D as usize].into()));
    assert!(!probe(&vars));
    vars.iter_mut().find(|v| v.name == "decoder/embeddings/weight_scale").unwrap().dims[0] = 1;
    assert!(!probe(&vars));
}

/// The engine took these without a word and read them as it pleased.
#[test]
fn every_shape_matches_the_others() {
    for v in model().into_iter().filter(|v| !v.dims.is_empty()) {
        for axis in 0..v.dims.len() {
            // Fewer or more position encodings only change how long a sentence can be.
            if v.name.ends_with("encodings") && axis == 0 { continue; }
            let changed = with(&v.name, |v| {
                let size = v.data.len() / v.dims.iter().product::<u32>() as usize;
                v.dims[axis] += 1;
                v.data.resize(v.dims.iter().product::<u32>() as usize * size, 0);
            });
            assert!(super::pack(pack(&changed).path()).is_none(), "{} axis {axis}", v.name);
        }
    }
}

#[test]
fn unknown_and_missing_variables_and_hostile_configurations_are_refused() {
    let refused = |vars: &[Var]| super::pack(pack(vars).path()).is_none();
    let mut extra = model();
    // The engine would take a variable it computes itself from the file, whatever its size.
    extra.push(floats("decoder/layer_0/ffn/linear_0/weight_compensation", &[1], 0.));
    assert!(refused(&extra));
    for i in 0..model().len() {
        let mut vars = model();
        let gone = vars.remove(i).name;
        // Optional for the engine too: biases of the output, position encodings, the alignment layer.
        if !["decoder/projection/bias", "decoder/position_encodings/encodings", "decoder/alignment_layer"].contains(&gone.as_str()) {
            assert!(refused(&vars), "{gone}");
        }
    }
    let good = pack(&model());
    for (from, to) in [("\"<unk>\"", "\"<nope>\""), ("\"</s>\"", "null"), ("null", "-1"), ("false", "7"), ("{", "{\"quantization_type\":\"AWQ_GEMM\",")] {
        std::fs::write(good.path().join("config.json"), CONFIG.replacen(from, to, 1)).unwrap();
        assert!(super::pack(good.path()).is_none(), "{from} → {to}");
    }
    std::fs::write(good.path().join("config.json"), CONFIG).unwrap();
    assert!(super::pack(good.path()).is_some());
    std::fs::write(good.path().join("shared_vocabulary.json"), "[\"<unk>\",\"<s>\",\"</s>\"]").unwrap();
    assert!(super::pack(good.path()).is_none(), "a vocabulary of another size");
}

/// SentencePiece follows the character map of its normalizers wherever it points: this ended the process.
#[test]
fn a_character_map_that_jumps_out_of_itself_is_refused() {
    // Field `normalizer` (3) or `denormalizer` (5) of the model, its field `precompiled_charsmap` (2): 256 equal nodes.
    let with_map = |file: &str, field: u8, node: u32, last: u8| {
        let mut map = 1024_u32.to_le_bytes().to_vec();
        map.extend(node.to_le_bytes().repeat(256));
        map.extend([b'x', last]);
        let inner = [&[0x12, (map.len() & 0x7f) as u8 | 0x80, (map.len() >> 7) as u8][..], &map].concat();
        let outer = [&[field, (inner.len() & 0x7f) as u8 | 0x80, (inner.len() >> 7) as u8][..], &inner].concat();
        let dir = pack(&model());
        let tokenizer = [std::fs::read(dir.path().join(file)).unwrap(), outer].concat();
        std::fs::write(dir.path().join(file), tokenizer).unwrap();
        dir
    };
    const FAR: u32 = 0x7fff_fe00;
    assert!(super::super::probe(with_map("source.spm", 0x1a, FAR, 0).path().to_owned()).is_err());
    for file in ["source.spm", "target.spm"] {
        for field in [0x1a, 0x2a] {
            assert!(super::pack(with_map(file, field, FAR, 0).path()).is_none(), "{file} {field}");
            assert!(super::pack(with_map(file, field, 0, b'x').path()).is_none(), "a string that never ends");
            assert!(super::pack(with_map(file, field, 0, 0).path()).is_some(), "control");
        }
    }
}

/// Whether a `model.bin` of so many tiny variables and aliases is read at all.
fn read(vars: usize, aliases: usize) -> bool {
    let tmp = tempfile::tempdir().unwrap();
    let vars: Vec<Var> = (0..vars).map(|i| byte(&format!("v{i}"), 0)).collect();
    write_with(tmp.path(), &vars, &vec![("a", "b"); aliases]);
    super::read(&tmp.path().join("model.bin")).is_some()
}

/// 64 layers a side and every optional variable make 2,785 names.
#[test]
fn more_variables_than_a_model_can_have_are_refused() {
    assert!(read(2785, 0));
    assert!(!read(2786, 0));
}

#[test]
fn more_aliases_than_a_model_can_have_are_refused() {
    assert!(read(0, 2785));
    assert!(!read(0, 2786));
}

/// `QA_PACKS=<unpacked pack folders, ':' between them>`: real conversions must keep passing.
#[test]
#[ignore = "needs real models"]
fn real_packs_pass() {
    for dir in std::env::var("QA_PACKS").unwrap().split(':') {
        super::super::probe(dir.into()).unwrap_or_else(|_| panic!("{dir}"));
    }
}
