//! Local translation of transcripts and messages (OPUS-MT on CTranslate2), in memory only: nothing here formats, logs or writes text.
//! shortcut: the token buffers inside ct2rs/CTranslate2 are freed without being zeroized; needs an upstream change.
use crate::transcribe::{Lang, SttError, Transcript};
use std::{collections::HashMap, ops::Range, path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}, time::Duration};
use zeroize::Zeroizing;

/// The models translate one sentence at a time and stop at 256 tokens: a longer stretch is cut.
const MAX_WORDS: usize = 60;
/// Sentences per engine call; cancellation is checked between calls.
const BATCH: usize = 8;
/// Loaded models are dropped after this long without a job: each one holds about 100 MB.
const IDLE: Duration = Duration::from_secs(30);
/// Models kept loaded: a pair through English needs two.
const LOADED: usize = 2;

/// Ruy's bundled cpuinfo has no Windows ARM64 port, yet its header reads this global: all false means
/// «no dot-product kernels», the same answer its failed initialisation gives.
#[cfg(all(windows, target_arch = "aarch64"))]
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static cpuinfo_isa: [u8; 64] = [0; 64];

#[path = "translate_check.rs"]
mod check;

/// Folder of the verified model of a pair («it-en»).
pub type OpenPair = dyn Fn(&str) -> Result<PathBuf, SttError> + Send + Sync;

fn route(from: &Lang, to: &Lang) -> Result<Vec<String>, SttError> {
    let (Lang::Tag(from), Lang::Tag(to)) = (from, to) else { return Err(SttError::Unsupported) };
    crate::transcribe::translation_route(from, to).ok_or(SttError::Unsupported)
}

/// Slices of `text` (no copies): one per sentence, long ones every `MAX_WORDS` words.
fn sentences(text: &str) -> Vec<&str> {
    let (mut out, mut start, mut words, mut previous) = (Vec::new(), 0, 0, ' ');
    for (i, c) in text.char_indices() {
        if c.is_whitespace() && !previous.is_whitespace() {
            words += 1;
            if matches!(previous, '.' | '!' | '?' | '…') || words == MAX_WORDS {
                out.push(text[start..i].trim());
                (start, words) = (i, 0);
            }
        }
        previous = c;
    }
    out.push(text[start..].trim());
    out.retain(|s| !s.is_empty());
    out
}

type Engine = ct2rs::Translator<ct2rs::tokenizers::sentencepiece::Tokenizer>;
/// Loaded models by identity (`transcribe::own_model`, else the pair).
type Engines = HashMap<String, Engine>;

fn load(dir: PathBuf) -> Result<Engine, SttError> {
    use ct2rs::{Config, Translator, tokenizers::sentencepiece::Tokenizer};
    check::pack(&dir).ok_or(SttError::ModelInvalid)?;
    let tokenizer = Tokenizer::new(&dir).map_err(|_| SttError::ModelInvalid)?;
    Translator::with_tokenizer(&dir, tokenizer, &Config::default()).map_err(|_| SttError::ModelInvalid)
}

/// Loads the model in `dir` and translates a few words: some broken files only fail there. Blocking.
pub fn probe(dir: PathBuf) -> Result<(), SttError> {
    ct2rs::set_log_level(ct2rs::LogLevel::Off);
    let engine = load(dir)?;
    run_pair("Hello, how are you today? See you tomorrow.", &engine, &AtomicBool::new(false)).map(drop).map_err(|_| SttError::ModelInvalid)
}

fn run_pair(text: &str, engine: &Engine, cancel: &AtomicBool) -> Result<Zeroizing<String>, SttError> {
    use ct2rs::TranslationOptions;
    let mut parts: Vec<Zeroizing<String>> = Vec::new();
    for batch in sentences(text).chunks(BATCH) {
        if cancel.load(Ordering::Acquire) { return Err(SttError::Cancelled); }
        let done = engine.translate_batch(batch, &TranslationOptions::<String, String>::default(), None).map_err(|_| SttError::Engine)?;
        parts.extend(done.into_iter().map(|(part, _)| Zeroizing::new(part)));
    }
    // One allocation: a regrown String would leave unzeroed copies of the text in the heap.
    let mut out = Zeroizing::new(String::with_capacity(parts.iter().map(|p| p.len() + 1).sum()));
    for part in &parts {
        if !out.is_empty() { out.push(' '); }
        out.push_str(part);
    }
    Ok(out)
}

/// Blocking: call it from a worker thread. The same language on both sides returns the texts as they are.
/// `loaded` keeps the models between calls; `open` is asked only for one not in it.
fn translate_all(mut texts: Vec<Zeroizing<String>>, from: &Lang, to: &Lang, open: &dyn Fn(&str) -> Result<PathBuf, SttError>, cancel: &AtomicBool, loaded: &mut Engines) -> Result<Vec<Zeroizing<String>>, SttError> {
    ct2rs::set_log_level(ct2rs::LogLevel::Off);
    for pair in route(from, to)? {
        if cancel.load(Ordering::Acquire) { return Err(SttError::Cancelled); }
        // By model, not by pair: a model loaded or deleted meanwhile is never the one that answers.
        let model = crate::transcribe::own_model(&pair).unwrap_or_else(|| pair.clone());
        if !loaded.contains_key(&model) {
            if loaded.len() >= LOADED { loaded.clear(); }
            loaded.insert(model.clone(), load(open(&pair)?)?);
        }
        let engine = &loaded[&model];
        for text in &mut texts {
            *text = run_pair(text, engine, cancel)?;
        }
    }
    if texts.iter().all(|t| t.trim().is_empty()) { return Err(SttError::NoSpeech); }
    Ok(texts)
}

/// One transcript with models loaded for this call. Blocking.
pub fn translate(transcript: Transcript, from: &Lang, to: &Lang, open: &dyn Fn(&str) -> Result<PathBuf, SttError>, cancel: &AtomicBool) -> Result<Zeroizing<String>, SttError> {
    let mut texts = translate_all(vec![transcript.text], from, to, open, cancel, &mut Engines::new())?;
    texts.pop().ok_or(SttError::Engine)
}

/// The language of a message among those served (`transcribe::served`), `None` for any other or when there is too little to tell.
/// `short` accepts a couple of words: for a message the user asked to translate.
pub fn language(text: &str, keep: &[Range<usize>], short: bool) -> Option<&'static str> {
    use whichlang::Lang as L;
    let words: Vec<&str> = pieces(text, keep).into_iter().map(|r| &text[r]).collect();
    let sample = Zeroizing::new(words.join(" "));
    let letters = sample.chars().filter(|c| c.is_alphabetic()).count();
    if letters == 0 || (!short && (letters < 6 || sample.split_whitespace().count() < 2)) { return None; }
    crate::transcribe::served(match whichlang::detect_language(&sample) {
        L::Ita => "it", L::Eng => "en", L::Fra => "fr", L::Deu => "de", L::Spa => "es", L::Ara => "ar", L::Cmn => "zh", L::Hin => "hi",
        L::Jpn => "ja", L::Kor => "ko", L::Nld => "nl", L::Por => "pt", L::Rus => "ru", L::Swe => "sv", L::Tur => "tr", L::Vie => "vi",
    })
}

fn emoji(c: char) -> bool { matches!(c, '\u{1F000}'.. | '\u{2600}'..='\u{27BF}' | '\u{2B00}'..='\u{2BFF}' | '\u{200D}' | '\u{FE0F}' | '\u{20E3}') }

/// Links, addresses, Matrix ids, hashtags, commands: words that are not language.
fn literal(word: &str) -> bool {
    let word = word.trim_start_matches(['(', '"', '<', '[']);
    word.contains("://") || word.starts_with("www.") || word.starts_with(['@', '#', '!', '/']) && word.len() > 1
        || word.split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.'))
}

/// The stretches of `text` the model may rewrite, in order. Everything else stays byte for byte: the `keep`
/// ranges (mentions, code), backtick code, links and ids, emoji, line breaks and the space around them.
pub fn pieces(text: &str, keep: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut held = vec![false; text.len()];
    let mut hold = |r: Range<usize>| if let Some(h) = held.get_mut(r) { h.fill(true) };
    keep.iter().for_each(|r| hold(r.clone()));
    let mut at = 0;
    while let Some(open) = text[at..].find('`').map(|i| at + i) {
        let fence = if text[open..].starts_with("```") { "```" } else { "`" };
        let Some(close) = text[open + fence.len()..].find(fence).map(|i| open + fence.len() + i + fence.len()) else { break };
        hold(open..close);
        at = close;
    }
    let mut from = 0;
    for word in text.split(char::is_whitespace) {
        if literal(word) { hold(from..from + word.len()); }
        from += word.len() + text[from + word.len()..].chars().next().map_or(0, char::len_utf8);
    }
    for (i, c) in text.char_indices() {
        if c == '\n' || emoji(c) { hold(i..i + c.len_utf8()); }
    }
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain([(text.len(), ' ')]) {
        let stop = held.get(i).is_none_or(|h| *h);
        if !stop && start.is_none() && (c.is_alphanumeric() || matches!(c, '¿' | '¡' | '"' | '«' | '“' | '(')) { start = Some(i); }
        if stop && let Some(s) = start.take() {
            let piece = text[s..i].trim_end();
            if piece.chars().any(char::is_alphabetic) { out.push(s..s + piece.len()); }
        }
    }
    out
}

/// `text` with each of `ranges` replaced by its translation; also where each `keep` range ended up.
pub fn rebuild(text: &str, ranges: &[Range<usize>], done: &[Zeroizing<String>], keep: &[Range<usize>]) -> (Zeroizing<String>, Vec<Range<usize>>) {
    let mut out = Zeroizing::new(String::with_capacity(text.len() + done.iter().map(|d| d.len()).sum::<usize>()));
    let mut at = 0;
    // (end of the replaced stretch in `text`, its end in `out`): an offset after it moves by the difference.
    let mut shifts = Vec::new();
    for (range, new) in ranges.iter().zip(done) {
        out.push_str(&text[at..range.start]);
        out.push_str(new.trim());
        at = range.end;
        shifts.push((range.end, out.len()));
    }
    out.push_str(&text[at..]);
    let moved = |offset: usize| shifts.iter().rev().find(|(old, _)| *old <= offset).map_or(offset, |(old, new)| new + (offset - old));
    let kept = keep.iter().map(|r| { let start = moved(r.start); start..start + r.len() }).collect();
    (out, kept)
}

/// A single in-memory job; same ownership of `id` and `cancel` as `TranscribeCommand`.
pub struct TranslateCommand {
    pub id: u64,
    /// Translated one by one with the same models; the answer has the same length and order.
    pub texts: Vec<Zeroizing<String>>,
    pub from: Lang,
    pub to: Lang,
    /// Runs on the job's thread right before each model is loaded.
    pub open: Arc<OpenPair>,
    pub cancel: Arc<AtomicBool>,
}

/// Worker output; the text must not be logged.
pub enum TranslateEvent {
    Done { id: u64, texts: Vec<Zeroizing<String>> },
    Failed { id: u64, error: SttError },
}

/// Start one serial worker on the current Tokio runtime, at most four jobs pending (`try_send` from the UI).
pub fn start_translation_worker() -> (tokio::sync::mpsc::Sender<TranslateCommand>, tokio::sync::mpsc::Receiver<TranslateEvent>) {
    let (commands, mut queue) = tokio::sync::mpsc::channel::<TranslateCommand>(4);
    let (output, events) = tokio::sync::mpsc::channel(16);
    tokio::spawn(async move {
        let mut loaded = Engines::new();
        loop {
            let c = match tokio::time::timeout(IDLE, queue.recv()).await {
                Ok(Some(c)) => c,
                Ok(None) => break,
                Err(_) => { loaded.clear(); continue; }
            };
            let id = c.id;
            let mut engines = std::mem::take(&mut loaded);
            let (result, engines) = tokio::task::spawn_blocking(move || {
                let result = translate_all(c.texts, &c.from, &c.to, &*c.open, &c.cancel, &mut engines);
                (result, engines)
            }).await.unwrap_or_else(|_| (Err(SttError::Engine), Engines::new()));
            loaded = engines;
            let event = match result {
                Ok(texts) => TranslateEvent::Done { id, texts },
                Err(error) => TranslateEvent::Failed { id, error },
            };
            if output.send(event).await.is_err() { break; }
        }
    });
    (commands, events)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(code: &str) -> Lang { Lang::Tag(code.into()) }
    fn note(text: &str) -> Vec<Zeroizing<String>> { vec![Zeroizing::new(text.into())] }

    #[test]
    fn english_is_direct_and_the_rest_goes_through_it() {
        assert_eq!(route(&tag("it"), &tag("en")).unwrap(), ["it-en"]);
        assert_eq!(route(&tag("en"), &tag("de")).unwrap(), ["en-de"]);
        assert_eq!(route(&tag("it"), &tag("fr")).unwrap(), ["it-en", "en-fr"]);
        assert!(route(&tag("es"), &tag("es")).unwrap().is_empty());
        for (from, to) in [(Lang::Auto, tag("en")), (tag("it"), tag("ru")), (tag("../x"), tag("en"))] {
            assert_eq!(route(&from, &to), Err(SttError::Unsupported));
        }
    }

    #[test]
    fn the_twenty_ordered_pairs_use_only_the_eight_english_models() {
        let codes = ["it", "en", "fr", "de", "es"];
        let (mut direct, mut bridged, mut models) = (0, 0, std::collections::BTreeSet::new());
        for from in codes {
            for to in codes {
                let pairs = route(&tag(from), &tag(to)).unwrap();
                if from == to {
                    assert!(pairs.is_empty(), "{from}>{to}");
                } else if from == "en" || to == "en" {
                    assert_eq!(pairs, [format!("{from}-{to}")]);
                    direct += 1;
                } else {
                    assert_eq!(pairs, [format!("{from}-en"), format!("en-{to}")]);
                    bridged += 1;
                }
                models.extend(pairs);
            }
        }
        assert_eq!((direct, bridged, models.len()), (8, 12, 8));
    }

    #[test]
    fn text_is_cut_at_sentence_ends_and_long_runs() {
        assert_eq!(sentences(" Ciao. Come va?  Sono le 3.30… bene "), ["Ciao.", "Come va?", "Sono le 3.30…", "bene"]);
        assert!(sentences("  ").is_empty());
        let long = "è ".repeat(MAX_WORDS * 2 + 1);
        let cut = sentences(&long);
        assert_eq!(cut.iter().map(|s| s.split_whitespace().count()).collect::<Vec<_>>(), [MAX_WORDS, MAX_WORDS, 1]);
    }

    #[test]
    fn the_worker_answers_each_job_and_needs_no_model_for_the_same_language() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        rt.block_on(async {
            let (commands, mut events) = start_translation_worker();
            let open: Arc<OpenPair> = Arc::new(|_: &str| Err(SttError::NoModel));
            for (id, to, cancelled) in [(1, "it", false), (2, "en", false), (3, "en", true)] {
                let cancel = Arc::new(AtomicBool::new(cancelled));
                let command = TranslateCommand { id, texts: note("ciao"), from: tag("it"), to: tag(to), open: open.clone(), cancel };
                assert!(commands.try_send(command).is_ok());
            }
            assert!(matches!(events.recv().await, Some(TranslateEvent::Done { id: 1, texts }) if texts[0].as_str() == "ciao"));
            assert!(matches!(events.recv().await, Some(TranslateEvent::Failed { id: 2, error: SttError::NoModel })));
            assert!(matches!(events.recv().await, Some(TranslateEvent::Failed { id: 3, error: SttError::Cancelled })));
        });
    }

    fn parts<'a>(text: &'a str, keep: &[Range<usize>]) -> Vec<&'a str> { pieces(text, keep).into_iter().map(|r| &text[r]).collect() }

    #[test]
    fn code_links_ids_emoji_and_kept_ranges_are_left_out() {
        assert_eq!(parts("Guarda https://x.org/a?b=1 quando puoi 👍", &[]), ["Guarda", "quando puoi"]);
        assert_eq!(parts("usa `cargo build` poi\nscrivi a @anna:x.org, o a me@x.org", &[]), ["usa", "poi", "scrivi a", "o a"]);
        assert_eq!(parts("```\nlet a = 1;\n``` fatto", &[]), ["fatto"]);
        let text = "Anna Rossi, vieni domani?";
        assert_eq!(parts(text, &[0..10]), ["vieni domani?"]);
        assert!(parts("👍👍 https://x.org 12:30", &[]).is_empty());
    }

    #[test]
    fn rebuild_puts_translations_back_and_moves_the_kept_ranges() {
        let text = "ciao @bob come va\n👍";
        let keep = 5..9;
        let ranges = pieces(text, std::slice::from_ref(&keep));
        let done: Vec<_> = ["hello", "how are you"].iter().map(|s| Zeroizing::new(s.to_string())).collect();
        let (out, kept) = rebuild(text, &ranges, &done, std::slice::from_ref(&keep));
        assert_eq!(out.as_str(), "hello @bob how are you\n👍");
        assert_eq!(&out[kept[0].clone()], "@bob");
    }

    #[test]
    fn the_language_is_told_only_among_the_served_ones() {
        for (text, code) in [("ci vediamo domani alle 8", "it"), ("did you see yesterday's message?", "en"), ("tu as vu le message d'hier ?", "fr"), ("ich komme in zehn Minuten", "de"), ("nos vemos mañana a las 8", "es")] {
            assert_eq!(language(text, &[], false), Some(code), "{text}");
        }
        for text in ["ok", "lol", "👍👍", "https://example.org/the/long/path", "привет как дела", "olá tudo bem com você"] {
            assert_eq!(language(text, &[], false), None, "{text}");
        }
        assert!(language("grazie", &[], true).is_some());
    }

    /// With a real pack: `QA_PACK=<unpacked en-nl folder>`.
    #[test]
    #[ignore = "needs a real model"]
    fn a_real_own_model_is_loaded_once_per_identity() {
        let dir = PathBuf::from(std::env::var("QA_PACK").unwrap());
        probe(dir.clone()).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        rt.block_on(async {
            let opens = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = opens.clone();
            let open: Arc<OpenPair> = Arc::new(move |_: &str| { count.fetch_add(1, Ordering::SeqCst); Ok(dir.clone()) });
            let (commands, mut events) = start_translation_worker();
            for (id, model, want) in [(1, "first", 1), (2, "first", 1), (3, "second", 2)] {
                crate::transcribe::set_own_models([("en-nl".to_owned(), model.to_owned())].into());
                let command = TranslateCommand { id, texts: note("The weather is nice today."), from: tag("en"), to: tag("nl"), open: open.clone(), cancel: Default::default() };
                assert!(commands.try_send(command).is_ok());
                let Some(TranslateEvent::Done { texts, .. }) = events.recv().await else { panic!("no translation") };
                println!("{}", texts[0].as_str());
                assert_eq!(opens.load(Ordering::SeqCst), want, "{model}");
            }
        });
    }
}
