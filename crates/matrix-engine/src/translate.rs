//! Local translation of a transcript (OPUS-MT on CTranslate2), in memory only: nothing here formats, logs or writes text.
//! shortcut: the token buffers inside ct2rs/CTranslate2 are freed without being zeroized; needs an upstream change.
use crate::transcribe::{Lang, SttError, Transcript};
use std::{path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use zeroize::Zeroizing;

/// The models translate one sentence at a time and stop at 256 tokens: a longer stretch is cut.
const MAX_WORDS: usize = 60;
/// Sentences per engine call; cancellation is checked between calls.
const BATCH: usize = 8;

/// Ruy's bundled cpuinfo has no Windows ARM64 port, yet its header reads this global: all false means
/// «no dot-product kernels», the same answer its failed initialisation gives.
#[cfg(all(windows, target_arch = "aarch64"))]
#[unsafe(no_mangle)]
#[allow(non_upper_case_globals)]
static cpuinfo_isa: [u8; 64] = [0; 64];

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

fn run_pair(text: &str, dir: PathBuf, cancel: &AtomicBool) -> Result<Zeroizing<String>, SttError> {
    use ct2rs::{Config, TranslationOptions, Translator, tokenizers::sentencepiece::Tokenizer};
    let tokenizer = Tokenizer::new(&dir).map_err(|_| SttError::ModelInvalid)?;
    let engine = Translator::with_tokenizer(&dir, tokenizer, &Config::default()).map_err(|_| SttError::ModelInvalid)?;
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

/// Blocking: call it from a worker thread. The same language on both sides returns the text as it is.
pub fn translate(transcript: Transcript, from: &Lang, to: &Lang, open: &dyn Fn(&str) -> Result<PathBuf, SttError>, cancel: &AtomicBool) -> Result<Zeroizing<String>, SttError> {
    ct2rs::set_log_level(ct2rs::LogLevel::Off);
    let mut text = transcript.text;
    for pair in route(from, to)? {
        if cancel.load(Ordering::Acquire) { return Err(SttError::Cancelled); }
        text = run_pair(&text, open(&pair)?, cancel)?;
    }
    if text.trim().is_empty() { return Err(SttError::NoSpeech); }
    Ok(text)
}

/// A single in-memory job; same ownership of `id` and `cancel` as `TranscribeCommand`.
pub struct TranslateCommand {
    pub id: u64,
    pub transcript: Transcript,
    pub from: Lang,
    pub to: Lang,
    /// Runs on the job's thread right before each model is loaded.
    pub open: Arc<OpenPair>,
    pub cancel: Arc<AtomicBool>,
}

/// Worker output; the text must not be logged.
pub enum TranslateEvent {
    Done { id: u64, text: Zeroizing<String> },
    Failed { id: u64, error: SttError },
}

/// Start one serial worker on the current Tokio runtime, at most four jobs pending (`try_send` from the UI).
pub fn start_translation_worker() -> (tokio::sync::mpsc::Sender<TranslateCommand>, tokio::sync::mpsc::Receiver<TranslateEvent>) {
    let (commands, mut queue) = tokio::sync::mpsc::channel::<TranslateCommand>(4);
    let (output, events) = tokio::sync::mpsc::channel(16);
    tokio::spawn(async move {
        while let Some(c) = queue.recv().await {
            let id = c.id;
            let result = tokio::task::spawn_blocking(move || translate(c.transcript, &c.from, &c.to, &*c.open, &c.cancel))
                .await.unwrap_or(Err(SttError::Engine));
            let event = match result {
                Ok(text) => TranslateEvent::Done { id, text },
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
    use crate::transcribe::EngineId;

    fn tag(code: &str) -> Lang { Lang::Tag(code.into()) }
    fn note(text: &str) -> Transcript { Transcript { text: Zeroizing::new(text.into()), lang: None, engine: EngineId::Apple } }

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
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async {
            let (commands, mut events) = start_translation_worker();
            let open: Arc<OpenPair> = Arc::new(|_: &str| Err(SttError::NoModel));
            for (id, to, cancelled) in [(1, "it", false), (2, "en", false), (3, "en", true)] {
                let cancel = Arc::new(AtomicBool::new(cancelled));
                let command = TranslateCommand { id, transcript: note("ciao"), from: tag("it"), to: tag(to), open: open.clone(), cancel };
                assert!(commands.try_send(command).is_ok());
            }
            assert!(matches!(events.recv().await, Some(TranslateEvent::Done { id: 1, text }) if text.as_str() == "ciao"));
            assert!(matches!(events.recv().await, Some(TranslateEvent::Failed { id: 2, error: SttError::NoModel })));
            assert!(matches!(events.recv().await, Some(TranslateEvent::Failed { id: 3, error: SttError::Cancelled })));
        });
    }
}
