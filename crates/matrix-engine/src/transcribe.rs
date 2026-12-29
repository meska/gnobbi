//! In-memory audio preparation and the speech-to-text contract.
use zeroize::Zeroizing;

pub const LIMITE_DURATA: u32 = 600;

pub struct Pcm16k(pub Zeroizing<Vec<f32>>);
#[derive(Clone, PartialEq, Eq)]
pub enum Lang { Auto, Tag(String) }
/// The five languages of the first version: whisper code and Apple locale, in one place.
pub const LANGUAGES: [(&str, &str); 5] = [("it", "it-IT"), ("en", "en-US"), ("fr", "fr-FR"), ("de", "de-DE"), ("es", "es-ES")];

/// The languages an own translation model can be for (those `translate::language` tells apart), by their own names.
pub const MODEL_LANGUAGES: [(&str, &str); 16] = [("it", "Italiano"), ("en", "English"), ("fr", "Français"), ("de", "Deutsch"), ("es", "Español"),
    ("ar", "العربية"), ("zh", "中文"), ("hi", "हिन्दी"), ("ja", "日本語"), ("ko", "한국어"), ("nl", "Nederlands"), ("pt", "Português"),
    ("ru", "Русский"), ("sv", "Svenska"), ("tr", "Türkçe"), ("vi", "Tiếng Việt")];

/// The user's own translation models on this device: pair («en-nl») → identity.
static OWN: std::sync::RwLock<std::collections::BTreeMap<String, String>> = std::sync::RwLock::new(std::collections::BTreeMap::new());
static OWN_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn own() -> std::sync::RwLockReadGuard<'static, std::collections::BTreeMap<String, String>> { OWN.read().unwrap_or_else(|e| e.into_inner()) }

pub fn set_own_models(models: std::collections::BTreeMap<String, String>) {
    let mut own = OWN.write().unwrap_or_else(|e| e.into_inner());
    if *own == models { return; }
    *own = models;
    OWN_REVISION.fetch_add(1, std::sync::atomic::Ordering::Release);
}

/// Changes when an own model is loaded or deleted: what was translated before it is stale.
pub fn own_models_revision() -> u64 { OWN_REVISION.load(std::sync::atomic::Ordering::Acquire) }

/// The identity of the own model of `pair`; `None` = the catalogued one.
pub fn own_model(pair: &str) -> Option<String> { own().get(pair).cloned() }

/// The languages that translate: the five of the catalogue, then those of the own models.
pub fn served_languages() -> Vec<&'static str> {
    let own = own();
    let listed = |code: &str| LANGUAGES.iter().any(|(c, _)| *c == code) || own.keys().any(|p| p.split('-').any(|x| x == code));
    MODEL_LANGUAGES.iter().map(|(c, _)| *c).filter(|c| listed(c)).collect()
}

pub fn served(code: &str) -> Option<&'static str> { served_languages().into_iter().find(|c| *c == code) }

/// The translation pairs to run in order («it-en»): direct when there is a model for it, else through English.
/// The catalogue has the four others to and from English. `None` if there is no way.
pub fn translation_route(from: &str, to: &str) -> Option<Vec<String>> {
    served(from)?;
    served(to)?;
    if from == to { return Some(Vec::new()); }
    let catalogued = |code: &str| LANGUAGES.iter().any(|(c, _)| *c == code);
    let has = |a: &str, b: &str| (a == "en" && catalogued(b)) || (b == "en" && catalogued(a)) || own_model(&format!("{a}-{b}")).is_some();
    if has(from, to) { return Some(vec![format!("{from}-{to}")]); }
    (has(from, "en") && has("en", to)).then(|| vec![format!("{from}-en"), format!("en-{to}")])
}

/// Which models translate `from` into `to`: a cached translation belongs to these.
pub fn route_identity(from: &str, to: &str) -> String {
    translation_route(from, to).unwrap_or_default().into_iter().map(|p| own_model(&p).unwrap_or(p)).collect::<Vec<_>>().join(",")
}

impl Lang {
    /// Apple locale for a served language; `None` for anything else (`Auto` is the system locale, decided by Swift).
    pub fn apple_locale(&self) -> Option<&'static str> {
        match self { Lang::Auto => None, Lang::Tag(t) => LANGUAGES.iter().find(|(code, _)| code == t).map(|(_, loc)| *loc) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability { Ready, NeedsModel { id: &'static str, bytes: u64 }, NeedsSystemAsset, Unsupported }
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineId { Whisper(String), Apple }
pub struct Transcript {
    pub text: Zeroizing<String>,
    pub lang: Option<String>,
    pub engine: EngineId,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SttError { Unsupported, Cpu, NoModel, ModelInvalid, Memory, TooLong, Decode, NoSpeech, Cancelled, Engine }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend { Whisper, Apple, Unsupported }

/// A single in-memory transcription job. The caller owns `id` and cancellation;
/// set `cancel` to true to cancel either a queued or running job.
#[cfg(feature = "stt-whisper")]
pub struct TranscribeCommand {
    pub id: u64,
    pub pcm: Pcm16k,
    pub lang: Lang,
    /// Languages this user is likely to speak, best first: they settle «Auto» when the audio alone does not.
    pub prefer: Vec<String>,
    pub model: std::path::PathBuf,
    /// Runs on the job's thread right before the model file is opened: size and hash are checked at every
    /// opening, so a file altered after install never reaches the C++ parser.
    pub verify: std::sync::Arc<dyn Fn() -> Result<(), SttError> + Send + Sync>,
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Worker output; match `id` to the submitted command and discard stale jobs.
#[cfg(feature = "stt-whisper")]
pub enum TranscribeEvent {
    /// Best-effort inference progress between 0 and 1; updates may be coalesced.
    Progress { id: u64, fraction: f32 },
    /// Completed transcript; text stays in zeroizing memory and must not be logged.
    Done { id: u64, transcript: Transcript },
    /// Terminal failure, including cooperative cancellation.
    Failed { id: u64, error: SttError },
}

/// Start one serial worker on the current Tokio runtime. The command queue holds
/// at most four pending jobs; `try_send` avoids blocking a UI thread.
#[cfg(feature = "stt-whisper")]
pub fn start_whisper_worker() -> (tokio::sync::mpsc::Sender<TranscribeCommand>, tokio::sync::mpsc::Receiver<TranscribeEvent>) {
    let (commands, mut queue) = tokio::sync::mpsc::channel::<TranscribeCommand>(4);
    let (output, events) = tokio::sync::mpsc::channel(16);
    tokio::spawn(async move {
        while let Some(command) = queue.recv().await {
            let id = command.id;
            let progress = output.clone();
            let result = tokio::task::spawn_blocking(move || {
                #[cfg(all(feature = "stt-apple", target_vendor = "apple"))]
                if backend() == Backend::Apple {
                    return crate::transcribe_apple::transcribe(command.pcm, &command.lang, &command.cancel);
                }
                if command.cancel.load(std::sync::atomic::Ordering::Acquire) { return Err(SttError::Cancelled); }
                (command.verify)()?;
                transcribe_whisper(command.pcm, &command.lang, &command.prefer, &command.model, &command.cancel, |fraction| {
                    let _ = progress.try_send(TranscribeEvent::Progress { id, fraction });
                })
            }).await.unwrap_or(Err(SttError::Engine));
            let event = match result {
                Ok(transcript) => TranscribeEvent::Done { id, transcript },
                Err(error) => TranscribeEvent::Failed { id, error },
            };
            if output.send(event).await.is_err() { break; }
        }
    });
    (commands, events)
}

// P10: on iOS the dependency is not even compiled, so the stub keeps the worker building.
#[cfg(all(feature = "stt-whisper", target_os = "ios"))]
fn transcribe_whisper(_: Pcm16k, _: &Lang, _: &[String], _: &std::path::Path, _: &std::sync::atomic::AtomicBool, _: impl FnMut(f32)) -> Result<Transcript, SttError> {
    Err(SttError::Unsupported)
}

#[cfg(all(feature = "stt-whisper", not(target_os = "ios")))]
fn transcribe_whisper(
    pcm: Pcm16k,
    lang: &Lang,
    prefer: &[String],
    model: &std::path::Path,
    cancel: &std::sync::atomic::AtomicBool,
    mut progress: impl FnMut(f32),
) -> Result<Transcript, SttError> {
    use std::sync::atomic::Ordering;
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    if cancel.load(Ordering::Acquire) { return Err(SttError::Cancelled); }
    if pcm.0.len() > LIMITE_DURATA as usize * 16_000 { return Err(SttError::TooLong); }
    #[cfg(target_arch = "x86_64")]
    check_cpu(cpu_has)?;
    whisper_rs::install_logging_hooks();
    let language = match lang {
        Lang::Auto => None,
        Lang::Tag(tag) if !tag.contains('\0') && whisper_rs::get_lang_id(tag).is_some() => Some(tag.as_str()),
        Lang::Tag(_) => return Err(SttError::Unsupported),
    };
    if !model.is_file() { return Err(SttError::NoModel); }
    let context = WhisperContext::new_with_params(model, WhisperContextParameters::default())
        .map_err(|_| SttError::ModelInvalid)?;
    if cancel.load(Ordering::Acquire) { return Err(SttError::Cancelled); }
    if pcm.0.is_empty() || pcm.0.iter().all(|sample| *sample == 0.0) { return Err(SttError::NoSpeech); }
    // Whisper invents text on noise: only what the voice detector hears as speech reaches it.
    let threads = threads();
    let pcm = speech_only(pcm, model, threads)?;
    if cancel.load(Ordering::Acquire) { return Err(SttError::Cancelled); }
    let mut state = context.create_state().map_err(|_| SttError::Engine)?;
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_print_realtime(false);
    params.set_print_progress(false);
    params.set_print_special(false);
    params.set_print_timestamps(false);
    params.set_debug_mode(false);
    // «Auto» with a guess the audio does not support: settle it before the decoder starts.
    let language = match language {
        None if !prefer.is_empty() => {
            state.pcm_to_mel(&pcm.0, threads as usize).map_err(|_| SttError::Engine)?;
            let (_, probs) = state.lang_detect(0, threads as usize).map_err(|_| SttError::Engine)?;
            settle_language(&probs, prefer)
        }
        chosen => chosen,
    };
    params.set_language(language);
    params.set_n_threads(threads);

    unsafe extern "C" fn abort(data: *mut std::ffi::c_void) -> bool {
        // SAFETY: data points to the live AtomicBool until full() returns.
        unsafe { &*data.cast::<std::sync::atomic::AtomicBool>() }.load(Ordering::Acquire)
    }
    unsafe extern "C" fn report<F: FnMut(f32)>(
        _: *mut whisper_rs::WhisperSysContext,
        _: *mut whisper_rs::WhisperSysState,
        percent: i32,
        data: *mut std::ffi::c_void,
    ) {
        // SAFETY: data points to the live callback until full() returns.
        let callback = unsafe { &mut *data.cast::<F>() };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| callback(percent.clamp(0, 100) as f32 / 100.0)));
    }
    fn configure_progress<F: FnMut(f32)>(params: &mut FullParams<'_, '_>, callback: &mut F) {
        // SAFETY: full() runs synchronously, with callback alive and not accessed elsewhere.
        unsafe {
            params.set_progress_callback(Some(report::<F>));
            params.set_progress_callback_user_data((callback as *mut F).cast());
        }
    }
    // SAFETY: the referenced flag remains alive for the synchronous inference.
    unsafe {
        params.set_abort_callback(Some(abort));
        params.set_abort_callback_user_data((cancel as *const _ as *mut std::sync::atomic::AtomicBool).cast());
    }
    configure_progress(&mut params, &mut progress);
    let result = state.full(params, &pcm.0);
    if cancel.load(Ordering::Acquire) { return Err(SttError::Cancelled); }
    result.map_err(|_| SttError::Engine)?;
    // One allocation: a regrown String would leave unzeroed copies of the text in the heap.
    let mut parts = Vec::new();
    for index in 0..state.full_n_segments() {
        let segment = state.get_segment(index).ok_or(SttError::Engine)?;
        let part = segment.to_str().map_err(|_| SttError::Engine)?;
        if !is_annotation(part) { parts.push(part.to_owned()); }
    }
    let mut text = Zeroizing::new(String::with_capacity(parts.iter().map(String::len).sum()));
    for part in parts.iter_mut() { text.push_str(part); zeroize::Zeroize::zeroize(part); }
    if text.trim().is_empty() { return Err(SttError::NoSpeech); }
    Ok(Transcript {
        text,
        lang: whisper_rs::get_lang_str(state.full_lang_id_from_state()).map(str::to_owned),
        // The file is named after the model (catalogued id, or the hash of an own file).
        engine: EngineId::Whisper(model.file_stem().and_then(|s| s.to_str()).unwrap_or_default().into()),
    })
}

/// What .cargo/config.toml lets ggml use on x86_64: on a CPU without one of them it dies of an illegal instruction.
#[cfg(all(feature = "stt-whisper", target_arch = "x86_64"))]
const GGML_ISA: [&str; 6] = ["SSE42", "AVX", "AVX2", "BMI2", "FMA", "F16C"];

#[cfg(all(feature = "stt-whisper", target_arch = "x86_64"))]
fn check_cpu(has: impl Fn(&str) -> bool) -> Result<(), SttError> {
    if GGML_ISA.iter().all(|isa| has(isa)) { Ok(()) } else { Err(SttError::Cpu) }
}

#[cfg(all(feature = "stt-whisper", target_arch = "x86_64"))]
fn cpu_has(isa: &str) -> bool {
    use std::arch::is_x86_feature_detected as detected;
    match isa {
        "SSE42" => detected!("sse4.2"),
        "AVX" => detected!("avx"),
        "AVX2" => detected!("avx2"),
        "BMI2" => detected!("bmi2"),
        "FMA" => detected!("fma"),
        "F16C" => detected!("f16c"),
        _ => false,
    }
}

/// One thread per physical core: ggml's threads busy-wait, and on SMT siblings they were slower and erratic. At most 8:
/// past it little is gained (12 cores: 0.98 s with 8, 0.80 s with 12).
#[cfg(all(feature = "stt-whisper", target_arch = "x86_64"))]
fn inference_threads(physical: usize, available: usize) -> std::ffi::c_int {
    physical.min(available).clamp(1, 8) as std::ffi::c_int
}

/// Threads for every ggml call: `inference_threads` on x86_64, whisper's own default elsewhere.
#[cfg(all(feature = "stt-whisper", not(target_os = "ios")))]
fn threads() -> std::ffi::c_int {
    let available = std::thread::available_parallelism().map_or(1, usize::from);
    #[cfg(target_arch = "x86_64")]
    return inference_threads(num_cpus::get_physical(), available);
    #[cfg(not(target_arch = "x86_64"))]
    return available.min(4) as std::ffi::c_int;
}

/// Whisper's language when it is sure; otherwise the first preferred one (or English) that the audio
/// does not clearly contradict. Measured on base-q5_1: right detections scored 0.85 or more, wrong ones
/// (short Italian heard as German, Portuguese or Spanish) 0.69 or less.
#[cfg(all(feature = "stt-whisper", not(target_os = "ios")))]
fn settle_language(probs: &[f32], prefer: &[String]) -> Option<&'static str> {
    let prob = |id: i32| usize::try_from(id).ok().and_then(|i| probs.get(i)).copied().unwrap_or(0.0);
    let top = (0..probs.len() as i32).max_by(|a, b| prob(*a).total_cmp(&prob(*b)))?;
    let id = if prob(top) >= 0.75 {
        top
    } else {
        prefer.iter().map(String::as_str).chain(["en"])
            // Latin is an interface language nobody speaks in a voice note.
            .filter(|tag| !tag.contains('\0') && *tag != "la")
            .filter_map(whisper_rs::get_lang_id)
            .reduce(|best, next| if prob(next) > 3.0 * prob(best) { next } else { best })?
    };
    whisper_rs::get_lang_str(id)
}

/// Silero VAD v5.1.2 (MIT), small enough to ship inside the app; whisper.cpp only reads it from a file.
#[cfg(all(feature = "stt-whisper", not(target_os = "ios")))]
const VAD_MODEL: &[u8] = include_bytes!("../vad/ggml-silero-v5.1.2.bin");

/// `pcm` without its long stretches of non-speech; `NoSpeech` if it has no speech at all.
/// One second is kept around each stretch: tighter cuts lose words, and short notes stay whole.
#[cfg(all(feature = "stt-whisper", not(target_os = "ios")))]
fn speech_only(pcm: Pcm16k, model: &std::path::Path, threads: std::ffi::c_int) -> Result<Pcm16k, SttError> {
    use whisper_rs::{WhisperVadContext, WhisperVadContextParams, WhisperVadParams};
    let file = model.with_file_name("ggml-silero-v5.1.2.bin");
    if std::fs::read(&file).ok().as_deref() != Some(VAD_MODEL) {
        let tmp = file.with_extension(format!("tmp{}", std::process::id()));
        std::fs::write(&tmp, VAD_MODEL).and_then(|()| std::fs::rename(&tmp, &file)).map_err(|_| SttError::Engine)?;
    }
    let path = file.to_str().ok_or(SttError::Engine)?;
    let mut params = WhisperVadContextParams::new();
    params.set_n_threads(threads);
    let mut vad = WhisperVadContext::new(path, params).map_err(|_| SttError::Engine)?;
    let segments = vad.segments_from_samples(WhisperVadParams::new(), &pcm.0).map_err(|_| SttError::Engine)?;
    // Timestamps are in hundredths of a second: 160 samples each.
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for segment in segments {
        let start = (((segment.start - 100.0).max(0.0) * 160.0) as usize).min(pcm.0.len());
        let end = (((segment.end + 100.0) * 160.0) as usize).min(pcm.0.len());
        match ranges.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => ranges.push((start, end)),
        }
    }
    if ranges.is_empty() { return Err(SttError::NoSpeech); }
    // Whisper skips audio under one second: a lone «sì» is padded with silence.
    const MIN: usize = 17_600;
    let len: usize = ranges.iter().map(|(a, b)| b - a).sum();
    let mut speech = Zeroizing::new(Vec::with_capacity(len.max(MIN)));
    for (start, end) in ranges { speech.extend_from_slice(&pcm.0[start..end]); }
    if speech.len() < MIN { speech.resize(MIN, 0.0); }
    Ok(Pcm16k(speech))
}

/// Whisper writes non-speech as a bracketed tag (" [Musica]", "[BLANK_AUDIO]", "(music)", "♪"): not a transcript.
#[cfg(feature = "stt-whisper")]
fn is_annotation(segment: &str) -> bool {
    let t = segment.trim();
    t.chars().all(|c| matches!(c, '♪' | '♫' | ' ')) && !t.is_empty()
        || (t.starts_with('[') && t.ends_with(']') || t.starts_with('(') && t.ends_with(')')) && !t[1..t.len() - 1].contains(['[', ']', '(', ')'])
}

pub fn select_backend(os: &str, major: u32) -> Backend {
    match os {
        "linux" | "windows" | "android" => Backend::Whisper,
        "macos" if major >= 26 => Backend::Apple,
        "macos" if major >= 12 => Backend::Whisper,
        "ios" if major >= 26 => Backend::Apple,
        // Decisione P10 (Marco 12/12): iOS 17-25 senza trascrizione, nessun Whisper su iOS.
        _ => Backend::Unsupported,
    }
}

/// The engine this process runs on, read at run time (macOS/iOS depend on the OS version).
#[cfg(feature = "stt-whisper")]
pub fn backend() -> Backend {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let major = u32::try_from(objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion().majorVersion).unwrap_or(0);
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    let major = 0;
    select_backend(std::env::consts::OS, major)
}

/// Part of the transcript cache key: a different engine or model revision is a miss.
#[cfg(feature = "stt-whisper")]
pub fn engine_id() -> EngineId {
    if backend() == Backend::Apple { EngineId::Apple } else { EngineId::Whisper("ggml-base-q5_1".into()) }
}

#[cfg(feature = "stt-whisper")]
const WHISPER_MODEL: Availability = Availability::NeedsModel { id: "base-q5_1", bytes: 59_707_625 };

/// A CPU whisper cannot run on is not offered the model download.
#[cfg(all(feature = "stt-whisper", target_arch = "x86_64"))]
fn whisper_availability(has: impl Fn(&str) -> bool) -> Availability {
    if check_cpu(has).is_ok() { WHISPER_MODEL } else { Availability::Unsupported }
}

pub fn availability(_lang: &Lang) -> Availability {
    #[cfg(feature = "stt-whisper")]
    {
        match backend() {
            #[cfg(target_arch = "x86_64")]
            Backend::Whisper => whisper_availability(cpu_has),
            #[cfg(not(target_arch = "x86_64"))]
            Backend::Whisper => WHISPER_MODEL,
            Backend::Apple => {
                #[cfg(all(feature = "stt-apple", target_vendor = "apple"))]
                { crate::transcribe_apple::availability(_lang) }
                #[cfg(not(all(feature = "stt-apple", target_vendor = "apple")))]
                { Availability::NeedsSystemAsset }
            }
            Backend::Unsupported => Availability::Unsupported,
        }
    }
    #[cfg(not(feature = "stt-whisper"))]
    Availability::Unsupported
}

#[cfg(feature = "stt-whisper")]
pub async fn fetch_audio(
    client: &matrix_sdk::Client,
    source: matrix_sdk::ruma::events::room::MediaSource,
    tag: &crate::RequestTag,
    progress: impl FnMut(usize),
) -> Result<Pcm16k, SttError> {
    let bytes = crate::video_file::fetch_bytes(client, source, crate::media::MAX_MEDIA_BYTES, tag, false, progress)
        .await.map_err(|e| if e == crate::media::MediaError::Cancelled { SttError::Cancelled } else { SttError::Engine })?;
    let mut bytes = Zeroizing::new(bytes);
    if tag.is_cancelled() { return Err(SttError::Cancelled); }
    let result = tokio::task::spawn_blocking(move || decode_bytes(std::mem::take(&mut *bytes)))
        .await.map_err(|_| SttError::Engine)?;
    if tag.is_cancelled() { return Err(SttError::Cancelled); }
    result
}

/// The audio of one chat event, ready for the worker: fetched, decoded and resampled in memory only.
#[cfg(feature = "stt-whisper")]
pub async fn fetch_event_audio(
    client: &matrix_sdk::Client,
    account: matrix_domain::AccountId,
    tag: &crate::RequestTag,
    event: &matrix_domain::EventId,
) -> Result<Pcm16k, SttError> {
    let (source, ..) = crate::video_file::attachment(client, account, tag, event, false).await.map_err(|_| SttError::Engine)?;
    fetch_audio(client, source, tag, |_| ()).await
}

#[cfg(feature = "stt-whisper")]
pub fn decode_bytes(bytes: Vec<u8>) -> Result<Pcm16k, SttError> {
    let bytes = Zeroizing::new(bytes);
    let decoded = crate::audio_file::decode_audio_limited(&bytes, LIMITE_DURATA)
        .map_err(|e| match e {
            crate::audio_file::LimitedDecodeError::TooLong => SttError::TooLong,
            crate::audio_file::LimitedDecodeError::Decode(_) => SttError::Decode,
        });
    drop(bytes);
    let decoded = decoded?;
    let samples = Zeroizing::new(decoded.samples);
    resample(&samples, decoded.sample_rate)
}

#[cfg(feature = "stt-whisper")]
fn resample(input: &[f32], rate: u32) -> Result<Pcm16k, SttError> {
    if rate == 0 { return Err(SttError::Decode); }
    let len = (input.len() as u64 * 16_000 / u64::from(rate)) as usize;
    let mut output = Zeroizing::new(Vec::with_capacity(len));
    if rate == 16_000 {
        output.extend_from_slice(input);
        return Ok(Pcm16k(output));
    }
    const HALF: i64 = 48;
    const PHASES: usize = 256;
    let cutoff = (7_200.0_f64 / f64::from(rate)).min(0.45);
    let mut kernels = vec![[0.0_f32; 97]; PHASES];
    for (phase, kernel) in kernels.iter_mut().enumerate() {
        let fraction = phase as f64 / PHASES as f64;
        let mut sum = 0.0;
        for (tap, weight) in kernel.iter_mut().enumerate() {
            let x = tap as f64 - HALF as f64 - fraction;
            let sinc = if x.abs() < 1e-12 { 2.0 * cutoff } else { (2.0 * std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x) };
            let window = 0.42 + 0.5 * (std::f64::consts::PI * x / (HALF as f64 + 1.0)).cos() + 0.08 * (2.0 * std::f64::consts::PI * x / (HALF as f64 + 1.0)).cos();
            *weight = (sinc * window) as f32;
            sum += f64::from(*weight);
        }
        for weight in kernel { *weight /= sum as f32; }
    }
    for i in 0..len {
        let position = i as u64 * u64::from(rate);
        let center = (position / 16_000) as i64;
        let phase = ((position % 16_000) * PHASES as u64 / 16_000) as usize;
        let mut value = 0.0;
        for (tap, weight) in kernels[phase].iter().enumerate() {
            let index = (center + tap as i64 - HALF).clamp(0, input.len() as i64 - 1) as usize;
            value += input[index] * weight;
        }
        output.push(value.clamp(-1.0, 1.0));
    }
    Ok(Pcm16k(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "stt-whisper")]
    #[test]
    #[ignore = "requires STT_TEST_MODEL and espeak-ng"]
    fn whisper_transcribes_synthetic_italian_and_english_and_rejects_silence() {
        use std::{path::PathBuf, process::Command, sync::atomic::AtomicBool};
        let model = PathBuf::from(std::env::var_os("STT_TEST_MODEL").expect("STT_TEST_MODEL"));
        let cancel = AtomicBool::new(false);
        for (voice, words, expected) in [
            ("it", "Ciao mondo, questo è un messaggio vocale.", "mondo"),
            ("en", "Hello world, this is a voice message.", "hello"),
        ] {
            let output = Command::new("espeak-ng").args(["-v", voice, "--stdout", words]).output().unwrap();
            assert!(output.status.success());
            let pcm = decode_bytes(output.stdout).expect("synthetic audio");
            let mut updates = Vec::new();
            let result = transcribe_whisper(pcm, &Lang::Tag(voice.into()), &[], &model, &cancel, |p| updates.push(p));
            let transcript = result.expect("inference");
            assert!(transcript.text.to_lowercase().contains(expected));
            assert_eq!(transcript.lang.as_deref(), Some(voice));
            assert!(!updates.is_empty());
            assert!(updates.windows(2).all(|pair| pair[0] <= pair[1]));
        }
        let output = Command::new("espeak-ng").args(["-v", "en", "--stdout", "Hello world, this is a voice message."]).output().unwrap();
        assert!(output.status.success());
        let pcm = decode_bytes(output.stdout).expect("synthetic audio");
        let cancelled = transcribe_whisper(pcm, &Lang::Tag("en".into()), &[], &model, &cancel, |_| {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        });
        assert!(matches!(cancelled, Err(SttError::Cancelled)));
        cancel.store(false, std::sync::atomic::Ordering::Release);
        // «Auto» on the real model. Whisper alone hears the two-word Italian note as Russian.
        for (voice, words) in [
            ("it", "Ciao, a dopo."),
            ("it", "Buongiorno a tutti, oggi vi racconto come è andata la riunione di ieri con il cliente. Abbiamo parlato dei tempi di consegna e del preventivo."),
            ("en", "Hello, I will be late this evening, please start the meeting without me and send me the notes."),
            ("de", "Guten Morgen, ich komme heute etwas später ins Büro, bitte fangt ohne mich mit der Besprechung an."),
        ] {
            let output = Command::new("espeak-ng").args(["-v", voice, "--stdout", words]).output().unwrap();
            assert!(output.status.success());
            let pcm = decode_bytes(output.stdout).expect("synthetic audio");
            let heard = transcribe_whisper(pcm, &Lang::Auto, &["it".to_owned()], &model, &cancel, |_| {}).expect("inference");
            assert_eq!(heard.lang.as_deref(), Some(voice), "{words}");
        }
        // No preferred language: nothing but the voice detector stands between this noise and invented text.
        let noise = transcribe_whisper(Pcm16k(Zeroizing::new(desk_noise())), &Lang::Auto, &[], &model, &cancel, |_| {});
        assert!(matches!(noise, Err(SttError::NoSpeech)));
        let silence = Pcm16k(Zeroizing::new(vec![0.0; 160_000]));
        assert!(matches!(transcribe_whisper(silence, &Lang::Tag("it".into()), &[], &model, &cancel, |_| {}), Err(SttError::NoSpeech)));
    }

    /// TV-13 [TEST] CA-02 (WER), L5-L8: real model, fixtures from `STT_TEST_FIXTURES` (it-10s.ogg/.txt, en-10s.ogg/.txt), ffmpeg for the odd formats.
    /// The fixtures are eSpeak voice with a canary word whisper cannot spell, measured it 0.545 / en 0.455 (base-q5_1): the default 0.60 is a smoke bound for
    /// them. The gate on real speech is 0.45 (TV-02, provisional) in tools/transcribe-lang-run.sh on FLEURS (fr 0.336, de 0.264, es 0.133).
    #[cfg(feature = "stt-whisper")]
    #[test]
    #[ignore = "requires STT_TEST_MODEL, STT_TEST_FIXTURES and ffmpeg"]
    fn real_model_wer_and_input_edge_cases() {
        use std::{path::PathBuf, process::Command, sync::atomic::AtomicBool};
        fn words(s: &str) -> Vec<String> {
            s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
        }
        fn wer(reference: &[String], hypothesis: &[String]) -> f32 {
            let mut row: Vec<usize> = (0..=hypothesis.len()).collect();
            for (i, r) in reference.iter().enumerate() {
                let mut prev = row[0]; row[0] = i + 1;
                for (j, h) in hypothesis.iter().enumerate() {
                    let cur = row[j + 1];
                    row[j + 1] = (prev + usize::from(r != h)).min(row[j] + 1).min(cur + 1);
                    prev = cur;
                }
            }
            row[hypothesis.len()] as f32 / reference.len() as f32
        }
        let model = PathBuf::from(std::env::var_os("STT_TEST_MODEL").expect("STT_TEST_MODEL"));
        let dir = PathBuf::from(std::env::var_os("STT_TEST_FIXTURES").expect("STT_TEST_FIXTURES"));
        let wer_max: f32 = std::env::var("STT_WER_MAX").ok().and_then(|v| v.parse().ok()).unwrap_or(0.60);
        let cancel = AtomicBool::new(false);
        let run = |pcm: Pcm16k, lang: &str| transcribe_whisper(pcm, &Lang::Tag(lang.into()), &[], &model, &cancel, |_| {});
        let ffmpeg = |args: &[&str], source: &std::path::Path| -> Vec<u8> {
            let out = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(source).args(args).arg("-").output().unwrap();
            assert!(out.status.success(), "ffmpeg {args:?}");
            out.stdout
        };
        let mut defects = Vec::new();
        for lang in ["it", "en"] {
            let reference = words(&std::fs::read_to_string(dir.join(format!("{lang}-10s.txt"))).unwrap());
            let pcm = decode_bytes(std::fs::read(dir.join(format!("{lang}-10s.ogg"))).unwrap()).expect("decode fixture");
            let samples = pcm.0.len() as i64 - 160_000;
            assert!(samples.abs() <= 1_600, "{lang}: {samples} samples from 10 s");
            let text = run(pcm, lang).expect("transcribe").text.to_string();
            let score = wer(&reference, &words(&text));
            // Synthetic fixture text only; the assertion comes last so the edge cases below still run.
            // writeln, not println: packaging/check-transcribe-privacy.sh bans print macros in transcription sources.
            { use std::io::Write; let _ = writeln!(std::io::stderr(), "WER {lang} = {score:.3} (max {wer_max}) hypothesis: {text}"); }
            if score > wer_max { defects.push(format!("WER {lang} {score:.3} > {wer_max}")); }
        }
        // L5: the Opus-encoded silence is not digital zero, yet must give no invented text.
        let ogg = dir.join("it-10s.ogg");
        let silence = Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=mono", "-t", "10", "-c:a", "libopus", "-f", "ogg", "-"]).output().unwrap();
        let result = run(decode_bytes(silence.stdout).expect("silence"), "it");
        if !(matches!(&result, Err(SttError::NoSpeech)) || result.as_ref().is_ok_and(|t| t.text.trim().is_empty())) {
            defects.push(format!("L5 Opus silence produced text: {:?}", result.as_ref().ok().map(|t| t.text.to_string())));
        }
        // L6: noise (deterministic LCG) never panics and invents nothing.
        let mut seed = 1u32;
        let noise: Vec<f32> = (0..160_000).map(|_| { seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); ((seed >> 16) as f32 / 32_768.0 - 1.0) * 0.05 }).collect();
        let result = run(Pcm16k(Zeroizing::new(noise)), "it");
        if !(matches!(&result, Err(SttError::NoSpeech)) || result.as_ref().is_ok_and(|t| t.text.trim().is_empty())) {
            defects.push(format!("L6 noise produced text: {:?}", result.as_ref().ok().map(|t| t.text.to_string())));
        }
        // L8: damaged and strange inputs end in Decode (or, for a cut stream, decoded audio), never a panic; stereo and 8 kHz are accepted.
        let bytes = std::fs::read(&ogg).unwrap();
        if !matches!(decode_bytes(bytes.iter().map(|b| b ^ 0x5a).collect()), Err(SttError::Decode)) { defects.push("L8 garbage not Decode".into()); }
        if !matches!(decode_bytes(bytes[..40].to_vec()), Err(SttError::Decode)) { defects.push("L8 header only not Decode".into()); }
        let _ = decode_bytes(bytes[..bytes.len() / 2].to_vec());
        for args in [&["-ac", "2", "-c:a", "libopus", "-f", "ogg"][..], &["-ar", "8000", "-c:a", "libopus", "-f", "ogg"][..]] {
            match decode_bytes(ffmpeg(args, &ogg)) {
                Ok(pcm) if (pcm.0.len() as i64 - 160_000).abs() <= 3_200 => {}
                Ok(pcm) => defects.push(format!("L8 {args:?}: {} samples", pcm.0.len())),
                Err(e) => defects.push(format!("L8 {args:?}: {e:?}")),
            }
        }
        for codec in ["pcm_u8", "pcm_s24le"] {
            if !matches!(decode_bytes(ffmpeg(&["-ac", "1", "-ar", "16000", "-c:a", codec, "-f", "wav"], &ogg)), Err(SttError::Decode)) { defects.push(format!("L8 WAV {codec} accepted")); }
        }
        assert!(defects.is_empty(), "{defects:?}");
    }

    #[cfg(feature = "stt-whisper")]
    #[tokio::test]
    async fn worker_queue_is_bounded() {
        use std::sync::{Arc, atomic::AtomicBool};
        let (worker, _events) = start_whisper_worker();
        for id in 0..5 {
            let result = worker.try_send(TranscribeCommand {
                id,
                pcm: Pcm16k(Zeroizing::new(Vec::new())),
                lang: Lang::Auto,
                prefer: Vec::new(),
                model: "missing-model".into(),
                verify: Arc::new(|| Ok(())),
                cancel: Arc::new(AtomicBool::new(false)),
            });
            assert_eq!(result.is_ok(), id < 4);
        }
    }

    #[cfg(feature = "stt-whisper")]
    #[tokio::test]
    async fn worker_reports_cancelled_and_continues_in_order() {
        use std::sync::{Arc, atomic::AtomicBool};
        let (worker, mut events) = start_whisper_worker();
        for id in 0..2 {
            assert!(worker.send(TranscribeCommand {
                id,
                pcm: Pcm16k(Zeroizing::new(vec![0.0; 16_000])),
                lang: Lang::Tag("it".into()),
                prefer: Vec::new(),
                model: "missing-model".into(),
                verify: Arc::new(|| Ok(())),
                cancel: Arc::new(AtomicBool::new(id == 0)),
            }).await.is_ok());
        }
        assert!(matches!(events.recv().await, Some(TranscribeEvent::Failed { id: 0, error: SttError::Cancelled })));
        assert!(matches!(events.recv().await, Some(TranscribeEvent::Failed { id: 1, error: SttError::NoModel })));
    }

    /// TV-14 B2: the model is checked at every job, before whisper is given the path.
    #[cfg(feature = "stt-whisper")]
    #[tokio::test]
    async fn every_job_verifies_the_model_before_it_is_opened() {
        use std::sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}};
        let (worker, mut events) = start_whisper_worker();
        let checks = Arc::new(AtomicUsize::new(0));
        for id in 0..2 {
            let checks = checks.clone();
            assert!(worker.send(TranscribeCommand {
                id,
                pcm: Pcm16k(Zeroizing::new(vec![0.0; 16_000])),
                lang: Lang::Tag("it".into()),
                prefer: Vec::new(),
                // Missing path: had whisper been reached the answer would be NoModel, not ModelInvalid.
                model: "missing-model".into(),
                verify: Arc::new(move || { checks.fetch_add(1, Ordering::SeqCst); Err(SttError::ModelInvalid) }),
                cancel: Arc::new(AtomicBool::new(false)),
            }).await.is_ok());
        }
        for id in 0..2 {
            assert!(matches!(events.recv().await, Some(TranscribeEvent::Failed { id: got, error: SttError::ModelInvalid }) if got == id));
        }
        assert_eq!(checks.load(Ordering::SeqCst), 2);
    }

    /// TV-13 D-A/D-B: whisper's own non-speech tags are not text.
    #[cfg(feature = "stt-whisper")]
    #[test]
    fn non_speech_tags_are_annotations_and_speech_is_not() {
        for tag in [" [Musica]", "[BLANK_AUDIO]", " (music)", " ♪ ", "[ Silence ]"] { assert!(is_annotation(tag), "{tag:?}"); }
        for speech in [" Ciao mondo", " ciao [Musica]", "[", "()x", " (a) (b)", "", " "] { assert!(!is_annotation(speech), "{speech:?}"); }
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn worker_rejects_audio_above_duration_limit_before_opening_model() {
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        assert!(matches!(transcribe_whisper(
            Pcm16k(Zeroizing::new(vec![0.0; LIMITE_DURATA as usize * 16_000 + 1])),
            &Lang::Auto,
            &[],
            std::path::Path::new("missing-model"),
            &cancelled,
            |_| {},
        ), Err(SttError::TooLong)));
    }

    #[cfg(all(feature = "stt-whisper", target_arch = "x86_64"))]
    #[test]
    fn one_thread_per_physical_core_up_to_eight() {
        for (physical, available, threads) in [(12, 24, 8), (8, 16, 8), (6, 12, 6), (2, 4, 2), (16, 4, 4), (1, 1, 1), (0, 1, 1)] {
            assert_eq!(inference_threads(physical, available), threads, "{physical} cores, {available} available");
        }
    }

    #[cfg(all(feature = "stt-whisper", target_arch = "x86_64"))]
    #[test]
    fn a_cpu_lacking_any_set_ggml_is_built_with_is_refused() {
        assert_eq!(check_cpu(|_| true), Ok(()));
        for missing in GGML_ISA {
            assert_eq!(check_cpu(|isa| isa != missing), Err(SttError::Cpu), "{missing}");
        }
        // Every name is known to cpu_has: this machine runs the tests, so it has them all.
        assert_eq!(check_cpu(cpu_has), Ok(()));
    }

    #[cfg(all(feature = "stt-whisper", target_arch = "x86_64"))]
    #[test]
    fn a_cpu_whisper_cannot_run_on_is_not_offered_the_model() {
        assert_eq!(whisper_availability(|_| true), WHISPER_MODEL);
        assert_eq!(whisper_availability(|isa| isa != "AVX2"), Availability::Unsupported);
    }

    /// Reads the library actually linked: a target or CI cache from before a .cargo/config.toml change keeps the old one.
    #[cfg(all(feature = "stt-whisper", target_arch = "x86_64"))]
    #[test]
    fn the_linked_ggml_uses_exactly_the_checked_instruction_sets() {
        let info = whisper_rs::print_system_info();
        let mut built: Vec<&str> = info.split('|')
            .filter_map(|entry| entry.trim().strip_suffix(" = 1")?.rsplit(' ').next())
            .filter(|name| ["SSE", "SSSE", "AVX", "BMI", "FMA", "F16C", "AMX"].iter().any(|x86| name.starts_with(x86)))
            // ggml does not report SSE4.2; SSE3 and SSSE3 come with it.
            .filter(|name| !matches!(*name, "SSE3" | "SSSE3"))
            .collect();
        let mut checked: Vec<&str> = GGML_ISA.into_iter().filter(|isa| *isa != "SSE42").collect();
        checked.sort_unstable();
        built.sort_unstable();
        assert_eq!(built, checked, "stale ggml? `cargo clean -p whisper-rs-sys` ({info})");
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn invalid_language_never_panics() {
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        for language in ["xx-invalid", "en\0it"] {
            assert!(matches!(transcribe_whisper(
                Pcm16k(Zeroizing::new(vec![0.0; 16_000])),
                &Lang::Tag(language.into()),
                &[],
                std::path::Path::new("missing-model"),
                &cancelled,
                |_| {},
            ), Err(SttError::Unsupported)));
        }
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn cancelled_job_does_not_open_a_missing_model() {
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        assert!(matches!(transcribe_whisper(
            Pcm16k(Zeroizing::new(vec![0.0; 16_000])),
            &Lang::Tag("it".into()),
            &[],
            std::path::Path::new("missing-model"),
            &cancelled,
            |_| {},
        ), Err(SttError::Cancelled)));
    }

    #[test]
    fn an_own_model_adds_its_pair_and_changes_the_identity_of_the_route() {
        // The registry is one for the process: this runs in its own, so no other test sees it change.
        const ALONE: &str = "transcribe::tests::an_own_model_adds_its_pair_and_changes_the_identity_of_the_route";
        if std::env::var_os("GNOBBI_ALONE").is_none() {
            let done = std::process::Command::new(std::env::current_exe().unwrap()).args([ALONE, "--exact"]).env("GNOBBI_ALONE", ALONE).output().unwrap();
            let out = String::from_utf8_lossy(&done.stdout);
            assert!(done.status.success() && out.contains("1 passed"), "{out}");
            return;
        }
        let own = |pairs: &[(&str, &str)]| set_own_models(pairs.iter().map(|(p, id)| (p.to_string(), id.to_string())).collect());
        own(&[]);
        assert_eq!((translation_route("en", "nl"), served("nl")), (None, None));
        let before = own_models_revision();
        own(&[("en-nl", "one"), ("nl-en", "two"), ("en-it", "three")]);
        assert!(own_models_revision() > before);
        assert_eq!(translation_route("it", "nl").unwrap(), ["it-en", "en-nl"]);
        assert_eq!(translation_route("nl", "de").unwrap(), ["nl-en", "en-de"]);
        assert_eq!(translation_route("nl", "ar"), None);
        assert_eq!(route_identity("it", "nl"), "it-en,one");
        assert_eq!(route_identity("en", "it"), "three", "in place of the catalogued one");
        #[cfg(feature = "mt-local")]
        assert_eq!(crate::translate::language("we zien elkaar morgen om acht uur bij het station", &[], false), Some("nl"));
        own(&[]);
        assert_eq!(route_identity("en", "it"), "en-it", "deleted: the catalogued one again");
    }

    #[test]
    fn languages_map_to_apple_locales_and_reject_others() {
        for (code, locale) in LANGUAGES {
            assert_eq!(Lang::Tag(code.into()).apple_locale(), Some(locale));
            assert!(locale.starts_with(code));
            #[cfg(feature = "stt-whisper")]
            assert!(whisper_rs::get_lang_id(code).is_some(), "{code}");
        }
        assert_eq!(Lang::Tag("pt".into()).apple_locale(), None);
        assert_eq!(Lang::Auto.apple_locale(), None);
    }

    #[test]
    fn selects_backend_for_each_platform_and_version() {
        for (os, version, expected) in [
            ("linux", 0, Backend::Whisper), ("windows", 0, Backend::Whisper),
            ("android", 0, Backend::Whisper), ("macos", 12, Backend::Whisper),
            ("macos", 25, Backend::Whisper), ("macos", 26, Backend::Apple),
            ("ios", 0, Backend::Unsupported), ("ios", 17, Backend::Unsupported), ("ios", 25, Backend::Unsupported),
            ("ios", 26, Backend::Apple), ("other", 26, Backend::Unsupported),
        ] { assert_eq!(select_backend(os, version), expected); }
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn fir_rejects_aliasing_and_preserves_speech_band() {
        fn rms(v: &[f32]) -> f32 { (v.iter().map(|x| x*x).sum::<f32>() / v.len() as f32).sqrt() }
        fn tone(hz: f32) -> Vec<f32> { (0..48_000).map(|i| (std::f32::consts::TAU * hz * i as f32 / 48_000.).sin()).collect() }
        let pass = resample(&tone(1000.), 48_000).unwrap();
        let stop = resample(&tone(12_000.), 48_000).unwrap();
        assert_eq!(pass.0.len(), 16_000);
        assert!(rms(&pass.0[100..15_900]) > 0.65);
        assert!(rms(&stop.0[100..15_900]) < 0.03);
    }

    #[cfg(not(feature = "stt-whisper"))]
    #[test]
    fn disabled_feature_is_unsupported() {
        assert_eq!(availability(&Lang::Auto), Availability::Unsupported);
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn wav_limit_is_checked_before_pcm_conversion() {
        fn wav(frames: u32) -> Vec<u8> {
            let mut wav = Vec::new();
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + frames * 2).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&[1, 0, 1, 0]);
            wav.extend_from_slice(&1u32.to_le_bytes());
            wav.extend_from_slice(&2u32.to_le_bytes());
            wav.extend_from_slice(&[2, 0, 16, 0]);
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&(frames * 2).to_le_bytes());
            wav.resize(wav.len() + frames as usize * 2, 0);
            wav
        }
        assert!(crate::audio_file::decode_audio_limited(&wav(LIMITE_DURATA), LIMITE_DURATA).is_ok());
        assert!(matches!(decode_bytes(wav(LIMITE_DURATA + 1)), Err(SttError::TooLong)));
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn unsupported_input_returns_decode() {
        assert!(matches!(decode_bytes(vec![1, 2, 3]), Err(SttError::Decode)));
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn auto_keeps_a_sure_language_and_settles_a_doubtful_one() {
        let probs = |pairs: &[(&str, f32)]| {
            let mut probs = vec![0.0; whisper_rs::get_lang_max_id() as usize + 1];
            for (tag, p) in pairs { probs[whisper_rs::get_lang_id(tag).unwrap() as usize] = *p; }
            probs
        };
        let italian = ["it".to_owned()];
        // Probabilities measured on short Italian clips that «Auto» got wrong.
        for doubtful in [
            &[("de", 0.354), ("it", 0.083), ("en", 0.040)][..],
            &[("pt", 0.345), ("el", 0.180), ("en", 0.040), ("it", 0.036)],
            &[("es", 0.686), ("it", 0.196), ("en", 0.032)],
        ] {
            assert_eq!(settle_language(&probs(doubtful), &italian), Some("it"), "{doubtful:?}");
        }
        // A language heard for sure stays, preferred or not.
        for tag in ["en", "de", "ru"] { assert_eq!(settle_language(&probs(&[(tag, 0.95), ("it", 0.01)]), &italian), Some(tag)); }
        // Doubtful but clearly more English than Italian.
        assert_eq!(settle_language(&probs(&[("en", 0.60), ("it", 0.02)]), &italian), Some("en"));
        // A Latin interface does not turn a doubtful note into Latin.
        assert_eq!(settle_language(&probs(&[("pt", 0.4), ("la", 0.3), ("en", 0.1)]), &["la".to_owned()]), Some("en"));
        // The app's language, then the system's; a tag whisper does not know is skipped.
        let both = ["xx".to_owned(), "de".to_owned(), "it".to_owned()];
        assert_eq!(settle_language(&probs(&[("pt", 0.4), ("it", 0.1), ("de", 0.05)]), &both), Some("de"));
        assert_eq!(settle_language(&probs(&[("pt", 0.4), ("it", 0.2), ("de", 0.05)]), &both), Some("it"));
    }

    /// A phone left on a desk, no speech: low rumble, hiss and irregular key clicks. Thirty seconds of it in
    /// «Auto» without the voice detector came out of whisper as «Autocool Artestyle Artestyle…».
    #[cfg(feature = "stt-whisper")]
    fn desk_noise() -> Vec<f32> {
        let mut seed = 1_u32;
        let mut random = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; (seed as f32 / u32::MAX as f32) * 2.0 - 1.0 };
        let mut low = 0.0_f32;
        let mut samples: Vec<f32> = (0..60 * 16_000).map(|_| { low = 0.97 * low + 0.03 * random(); 0.005 * (low * 4.0 + 0.3 * random()) }).collect();
        let mut t = 0.0_f32;
        while t < 59.0 {
            t += if random() > -0.78 { 0.19 + 0.11 * random() } else { 3.5 + 2.5 * random() };
            let loudness = 0.275 + 0.225 * random();
            let at = (t * 16_000.0) as usize;
            for k in 0..240 { if at + k < samples.len() { samples[at + k] += loudness * random() * (-(k as f32) / 40.0).exp(); } }
        }
        samples.truncate(30 * 16_000);
        samples
    }

    #[cfg(feature = "stt-whisper")]
    #[test]
    fn a_note_with_only_noise_and_typing_has_no_speech() {
        let dir = std::env::temp_dir().join(format!("gnobbi-vad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let heard = speech_only(Pcm16k(Zeroizing::new(desk_noise())), &dir.join("model.bin"), 4);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(heard, Err(SttError::NoSpeech)));
    }

}

