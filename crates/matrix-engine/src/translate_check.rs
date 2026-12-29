//! CTranslate2 4.9 trusts the numbers of a pack (layer indexes, tensor shapes, token ids) and a bad one ends the
//! process, so nothing reaches it unchecked. Accepted: what its OPUS-MT converter writes, a closed list of variables.
//! SentencePiece has the same habit with one table of its models (`character_map`).
use std::{collections::HashMap, fs::File, io::{BufReader, Read}, path::Path};

const FLOAT32: u8 = 0;
const INT8: u8 = 1;
const INT16: u8 = 2;
const INT32: u8 = 3;
const FLOAT16: u8 = 4;
const BFLOAT16: u8 = 5;
const FLOATS: [u8; 3] = [FLOAT32, FLOAT16, BFLOAT16];
/// The names `Vars::side` can take with 64 layers: 1,037 of the encoder, 1,748 of the decoder. Every variable,
/// and every alias that adds one, is one of them.
const MOST: u32 = 2_785;

#[derive(Clone)]
struct Var { dims: Vec<u64>, kind: u8, scalar: [u8; 4] }

struct Reader { file: BufReader<File>, left: u64 }

impl Reader {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut b = [0; N];
        self.left = self.left.checked_sub(N as u64)?;
        self.file.read_exact(&mut b).ok()?;
        Some(b)
    }
    fn u8(&mut self) -> Option<u8> { Some(self.bytes::<1>()?[0]) }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.bytes()?)) }
    /// How many variables or aliases follow: refused before any is held in memory.
    fn count(&mut self) -> Option<u32> { self.u32().filter(|n| *n <= MOST) }
    /// A length that counts the closing NUL.
    fn string(&mut self) -> Option<String> {
        let len = u64::from(u16::from_le_bytes(self.bytes()?));
        self.left = self.left.checked_sub(len)?;
        let mut b = vec![0; len as usize];
        self.file.read_exact(&mut b).ok()?;
        (b.pop() == Some(0) && !b.contains(&0)).then(|| String::from_utf8(b).ok())?
    }
    fn skip(&mut self, n: u64) -> Option<()> {
        self.left = self.left.checked_sub(n)?;
        self.file.seek_relative(i64::try_from(n).ok()?).ok()
    }
}

/// The variables by name, aliases resolved as CTranslate2 does. Tensor data is skipped, not read.
fn read(path: &Path) -> Option<HashMap<String, Var>> {
    let file = File::open(path).ok()?;
    let left = file.metadata().ok()?.len();
    let mut r = Reader { file: BufReader::new(file), left };
    // Binary version, specification and its revision.
    if r.u32()? != 6 || r.string()? != "TransformerSpec" || r.u32()? != 7 { return None; }
    let mut vars = HashMap::new();
    for _ in 0..r.count()? {
        let name = r.string()?;
        let rank = r.u8()?;
        if rank > 2 { return None; }
        let dims: Vec<u64> = (0..rank).map(|_| r.u32().map(u64::from)).collect::<Option<_>>()?;
        let kind = r.u8()?;
        let size = match kind { INT8 => 1, INT16 | FLOAT16 | BFLOAT16 => 2, FLOAT32 | INT32 => 4, _ => return None };
        let bytes = u64::from(r.u32()?);
        let values = dims.iter().try_fold(1_u64, |n, d| n.checked_mul(*d))?;
        if values == 0 || values.checked_mul(size) != Some(bytes) { return None; }
        let mut scalar = [0; 4];
        if rank == 0 {
            for byte in &mut scalar[..size as usize] { *byte = r.u8()?; }
        } else {
            r.skip(bytes)?;
        }
        if vars.insert(name, Var { dims, kind, scalar }).is_some() { return None; }
    }
    for _ in 0..r.count()? {
        let (alias, target) = (r.string()?, r.string()?);
        for suffix in ["", "_scale"] {
            if let Some(var) = vars.get(&format!("{target}{suffix}")).cloned() { vars.entry(format!("{alias}{suffix}")).or_insert(var); }
        }
    }
    (r.left == 0).then_some(vars)
}

/// Every check takes its variable out: what is left at the end is something the engine must not see.
struct Vars(HashMap<String, Var>);

impl Vars {
    fn has(&self, name: &str) -> bool { self.0.contains_key(name) }

    fn tensor(&mut self, name: &str, dims: &[u64], kinds: &[u8]) -> Option<u8> {
        let var = self.0.remove(name)?;
        (var.dims == dims && kinds.contains(&var.kind)).then_some(var.kind)
    }

    fn int(&mut self, name: &str, lo: i64, hi: i64) -> Option<i64> {
        let var = self.0.remove(name)?;
        if !var.dims.is_empty() { return None; }
        let value = match var.kind {
            INT8 => i64::from(var.scalar[0] as i8),
            INT16 => i64::from(i16::from_le_bytes([var.scalar[0], var.scalar[1]])),
            _ => return None,
        };
        (lo..=hi).contains(&value).then_some(value)
    }

    fn optional_int(&mut self, name: &str, lo: i64, hi: i64) -> Option<()> {
        if self.has(name) { self.int(name, lo, hi)?; }
        Some(())
    }

    /// A weight and, when quantized, its scales: one per row, or one in all for int16.
    fn weight(&mut self, scope: &str, rows: u64, cols: u64) -> Option<()> {
        let kind = self.tensor(&format!("{scope}/weight"), &[rows, cols], &[FLOAT32, INT8, INT16, FLOAT16, BFLOAT16])?;
        if kind == INT8 || kind == INT16 {
            let scale = format!("{scope}/weight_scale");
            let whole = kind == INT16 && self.0.get(&scale)?.dims.is_empty();
            self.tensor(&scale, if whole { &[] } else { std::slice::from_ref(&rows) }, &[FLOAT32])?;
        }
        Some(())
    }

    fn linear(&mut self, scope: &str, out: u64, input: u64) -> Option<()> {
        self.weight(scope, out, input)?;
        self.tensor(&format!("{scope}/bias"), &[out], &FLOATS)?;
        Some(())
    }

    fn norm(&mut self, scope: &str, d: u64) -> Option<()> {
        self.tensor(&format!("{scope}/gamma"), &[d], &FLOATS)?;
        self.tensor(&format!("{scope}/beta"), &[d], &FLOATS)?;
        Some(())
    }

    /// The encoder or the decoder: its embeddings (`vocabulary` rows of `d`) and its layers.
    fn side(&mut self, side: &str, embeddings: &str, vocabulary: u64, d: u64) -> Option<()> {
        let decoder = side == "decoder";
        self.weight(&format!("{side}/{embeddings}"), vocabulary, d)?;
        let heads = self.int(&format!("{side}/num_heads"), 1, 64)?;
        if d % heads as u64 != 0 { return None; }
        self.int(&format!("{side}/pre_norm"), 0, 1)?;
        self.int(&format!("{side}/activation"), 0, 6)?;
        let scale = format!("{side}/scale_embeddings");
        if self.has(&scale) { self.tensor(&scale, &[], &[FLOAT32, INT8])?; }
        let positions = format!("{side}/position_encodings/encodings");
        if let Some(rows) = self.0.get(&positions).and_then(|v| v.dims.first().copied()) {
            if rows > 1 << 16 { return None; }
            self.tensor(&positions, &[rows, d], &FLOATS)?;
        }
        for norm in ["layer_norm", "layernorm_embedding"] {
            let scope = format!("{side}/{norm}");
            if self.has(&format!("{scope}/gamma")) { self.norm(&scope, d)?; }
        }
        let mut layers = 0;
        while layers <= 64 && self.has(&format!("{side}/layer_{layers}/self_attention/linear_0/weight")) {
            let layer = format!("{side}/layer_{layers}");
            let own = format!("{layer}/self_attention");
            self.norm(&format!("{own}/layer_norm"), d)?;
            self.linear(&format!("{own}/linear_0"), 3 * d, d)?;
            self.linear(&format!("{own}/linear_1"), d, d)?;
            if decoder {
                let cross = format!("{layer}/attention");
                self.norm(&format!("{cross}/layer_norm"), d)?;
                self.linear(&format!("{cross}/linear_0"), d, d)?;
                self.linear(&format!("{cross}/linear_1"), 2 * d, d)?;
                self.linear(&format!("{cross}/linear_2"), d, d)?;
            }
            let ffn = format!("{layer}/ffn");
            let inner = *self.0.get(&format!("{ffn}/linear_0/weight"))?.dims.first()?;
            if inner > 1 << 15 { return None; }
            self.norm(&format!("{ffn}/layer_norm"), d)?;
            self.linear(&format!("{ffn}/linear_0"), inner, d)?;
            self.linear(&format!("{ffn}/linear_1"), d, inner)?;
            layers += 1;
        }
        if !(1..=64).contains(&layers) { return None; }
        if decoder {
            self.weight("decoder/projection", vocabulary, d)?;
            if self.has("decoder/projection/bias") { self.tensor("decoder/projection/bias", &[vocabulary], &FLOATS)?; }
            self.optional_int("decoder/alignment_layer", -layers, layers - 1)?;
            self.optional_int("decoder/alignment_heads", 0, heads)?;
            self.optional_int("decoder/start_from_zero_embedding", 0, 1)?;
            self.optional_int("decoder/alibi", 0, 0)?;
            self.optional_int("decoder/alibi_use_positive_positions", 0, 1)?;
            self.optional_int("decoder/scale_alibi", 0, 1)?;
        } else {
            self.optional_int("encoder/embeddings_merge", 0, 1)?;
            self.optional_int("encoder/multi_query_attention", 0, 0)?;
        }
        Some(())
    }
}

/// The keys of `config.json` the engine reads; any other is ignored by it too.
#[derive(serde::Deserialize)]
struct Config {
    #[serde(rename = "bos_token")]
    _bos_token: String,
    #[serde(rename = "eos_token")]
    _eos_token: String,
    unk_token: String,
    #[serde(rename = "decoder_start_token")]
    _decoder_start_token: String,
    #[serde(rename = "add_source_bos")]
    _add_source_bos: bool,
    #[serde(rename = "add_source_eos")]
    _add_source_eos: bool,
    layer_norm_epsilon: Option<f32>,
    #[serde(default)]
    multi_query_attention: bool,
    /// Selects other kernels (AWQ): not something a CPU pack has.
    quantization_type: Option<serde::de::IgnoredAny>,
}

fn json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Option<T> {
    let mut bytes = Vec::new();
    File::open(path).ok()?.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then(|| serde_json::from_slice(&bytes).ok())?
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 { return Some(value); }
    }
    None
}

/// The length-delimited fields numbered `wanted` of a protobuf message.
fn fields(mut message: &[u8], wanted: u64) -> Option<Vec<&[u8]>> {
    let mut out = Vec::new();
    while !message.is_empty() {
        let tag = varint(&mut message)?;
        if tag > u64::from(u32::MAX) { return None; }
        let len = match tag & 7 { 0 => { varint(&mut message)?; 0 } 1 => 8, 2 => varint(&mut message)?, 5 => 4, _ => return None };
        let (body, rest) = message.split_at_checked(usize::try_from(len).ok()?)?;
        if tag & 7 == 2 && tag >> 3 == wanted { out.push(body); }
        message = rest;
    }
    Some(out)
}

/// SentencePiece walks the character map of its normalizers without bounds: here every jump of that trie
/// (Darts) stays inside it and the strings it points into end. A map is the trie's size, the trie, the strings.
fn character_map(map: &[u8]) -> Option<()> {
    if map.is_empty() { return Some(()); }
    let (size, rest) = map.split_first_chunk::<4>()?;
    let (trie, strings) = rest.split_at_checked(u32::from_le_bytes(*size) as usize)?;
    // Whole blocks of 256 nodes: a jump into a block stays there, whatever the next byte.
    if trie.is_empty() || trie.len() % 1024 != 0 || strings.last().is_some_and(|b| *b != 0) { return None; }
    let nodes = trie.len() / 4;
    trie.chunks_exact(4).enumerate().all(|(at, node)| {
        let node = u32::from_le_bytes([node[0], node[1], node[2], node[3]]);
        // A leaf holds a value and is never walked from, except as the root.
        let jump = (node >> 10) << ((node & (1 << 9)) >> 6);
        (at > 0 && node >> 31 == 1) || ((at as u32 ^ jump) as usize) < nodes
    }).then_some(())
}

fn tokenizer(path: &Path) -> Option<()> {
    let mut model = Vec::new();
    File::open(path).ok()?.take(32 << 20).read_to_end(&mut model).ok()?;
    // Normalizer and denormalizer of the model, the character map of each.
    for wanted in [3, 5] {
        for spec in fields(&model, wanted)? {
            fields(spec, 2)?.into_iter().try_for_each(character_map)?;
        }
    }
    Some(())
}

/// Whether the pack in `dir` can be given to the engine.
pub(super) fn pack(dir: &Path) -> Option<()> {
    let config: Config = json(&dir.join("config.json"), 1 << 20)?;
    if config.multi_query_attention || config.quantization_type.is_some() || config.layer_norm_epsilon.is_some_and(|e| !(e > 0. && e <= 1.)) { return None; }
    // Token ids index the embeddings: as many words as rows, and no special one for the engine to append.
    let words: Vec<String> = json(&dir.join("shared_vocabulary.json"), 32 << 20)?;
    // Any other missing special token reads as the unknown one.
    if !words.contains(&config.unk_token) { return None; }
    tokenizer(&dir.join("source.spm"))?;
    tokenizer(&dir.join("target.spm"))?;
    let mut vars = Vars(read(&dir.join("model.bin"))?);
    let &[rows, d] = vars.0.get("decoder/embeddings/weight")?.dims.as_slice() else { return None };
    if rows != words.len() as u64 || rows > 1_000_000 || d > 4096 { return None; }
    let source = if vars.has("encoder/embeddings_0/weight") { "embeddings_0" } else { "embeddings" };
    vars.side("encoder", source, rows, d)?;
    vars.side("decoder", "embeddings", rows, d)?;
    vars.0.is_empty().then_some(())
}

#[cfg(test)]
#[path = "translate_check_tests.rs"]
mod tests;
