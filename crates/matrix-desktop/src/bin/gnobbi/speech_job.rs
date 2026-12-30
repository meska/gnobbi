//! Runs the transcription controls. `Run` is a plain state machine (rows, queue, cache) that emits `Order`s;
//! `Back` carries out the ones that are not the engine's media lane: the worker thread, the model download,
//! the model removal. Nothing but the model is ever written to disk; text and audio live in `Zeroizing` memory.
use crate::transcription::{Error, LANGS, LangRow, Model, OwnPress, Press, Row, View};
use matrix_desktop::{AppDirs, models, speech_models, translation_models, transcript_cache::{Generation, Key, TranscriptCache}};
use matrix_domain::{EventId, ScopedTimelineId, TimelineId};
#[cfg(feature = "mt-local")]
use matrix_engine::translate::{TranslateCommand, TranslateEvent};
use matrix_engine::transcribe::{self, Availability, EngineId, Lang, Pcm16k, SttError, TranscribeCommand, TranscribeEvent, Transcript};
use std::{collections::{HashMap, VecDeque}, sync::{Arc, atomic::{AtomicBool, AtomicU8, Ordering}, mpsc}};
use zeroize::Zeroizing;

/// Waiting behind the running note: the worker's own queue length.
pub const QUEUE: usize = 4;

pub enum Order {
    Fetch(ScopedTimelineId),
    CancelFetch,
    Transcribe { job: u64, pcm: Pcm16k, lang: Lang, cancel: Arc<AtomicBool> },
    Download(Lang),
    CancelDownload,
    DeleteModel(String),
    Import(std::path::PathBuf),
    Translate { job: u64, texts: Vec<Zeroizing<String>>, from: Lang, to: Lang, cancel: Arc<AtomicBool> },
    FetchModels { job: u64, models: Vec<&'static models::Model>, cancel: Arc<AtomicBool> },
}

/// The translation job of one note.
struct Translating {
    job: u64,
    cancel: Arc<AtomicBool>,
    generation: Generation,
    /// Where the result is cached.
    key: Key,
    from: String,
    to: &'static str,
}

pub enum TranslationUpdate {
    /// Models of the pair not on disk.
    Missing { job: u64, models: Vec<&'static models::Model> },
    Progress { job: u64, percent: u8 },
    Fetched { job: u64, outcome: Result<(), String> },
    Done { job: u64, texts: Vec<Zeroizing<String>> },
    Failed { job: u64, error: SttError },
}

#[cfg(feature = "mt-local")]
impl TranslationUpdate {
    pub fn job(&self) -> u64 {
        match self { Self::Missing { job, .. } | Self::Progress { job, .. } | Self::Fetched { job, .. } | Self::Done { job, .. } | Self::Failed { job, .. } => *job }
    }
}

enum Stage { Fetching, Running }

struct Active {
    id: ScopedTimelineId,
    job: u64,
    cancel: Arc<AtomicBool>,
    /// Taken before the job starts: a redaction, logout or account change in between makes the result unusable.
    generation: Generation,
    stage: Stage,
    hash: Option<[u8; 32]>,
    lang: Lang,
}

pub struct Run {
    pub orders: Vec<Order>,
    lang: Lang,
    engine: EngineId,
    model: Model,
    /// The chosen whisper model (`speech_models` id).
    selected: String,
    /// A choice the run itself makes, taken by the settings: an imported file, or `Some(None)` (a removal,
    /// a failed check) to drop the saved one and go back to the default.
    switch: Option<Option<String>>,
    importing: bool,
    import_error: Option<Error>,
    /// The model file has been checked (size and hash); until then a request waits instead of asking for a download.
    checked: bool,
    unchecked: Vec<ScopedTimelineId>,
    queue: VecDeque<ScopedTimelineId>,
    active: Option<Active>,
    /// Rows that asked for the download and start when it ends.
    waiting: Vec<ScopedTimelineId>,
    /// Hash of each note's audio, so «hide» then «show» is a cache hit with no fetch.
    hashes: HashMap<ScopedTimelineId, [u8; 32]>,
    delete_after: Option<String>,
    /// The download was asked from the settings: a row cancelling does not stop it.
    settings_download: bool,
    next_job: u64,
    translating: HashMap<ScopedTimelineId, Translating>,
    /// The own translation models the shown translations were made with (`transcribe::own_models_revision`).
    models_seen: u64,
}

impl Default for Run {
    fn default() -> Self {
        Self { orders: Vec::new(), lang: Lang::Auto, engine: match transcribe::engine_id() { EngineId::Apple => EngineId::Apple, _ => EngineId::Whisper(speech_models::DEFAULT.into()) }, model: Model::Absent, selected: speech_models::DEFAULT.into(), switch: None, importing: false, import_error: None, checked: false, unchecked: Vec::new(), queue: VecDeque::new(), active: None, waiting: Vec::new(), hashes: HashMap::new(), delete_after: None, settings_download: false, next_job: 0, translating: HashMap::new(), models_seen: transcribe::own_models_revision() }
    }
}

fn key(id: &ScopedTimelineId, hash: [u8; 32], engine: &EngineId, lang: &Lang) -> Option<Key> {
    let TimelineId::Server(event) = &id.id else { return None };
    Some(Key { account: id.scope.account_id.as_u64(), room: id.scope.room_id.as_str().to_owned(), event: event.as_str().to_owned(), media_hash: hash, engine: engine.clone(), lang: lang.clone(), target: None, via: String::new() })
}

/// shortcut: hashed on the UI thread, about 0.1 s for the 10 minute limit; move to the fetch task if it shows in frame times.
fn digest(pcm: &Pcm16k) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let (mut hash, mut buf) = (Sha256::new(), Zeroizing::new(Vec::with_capacity(16_384)));
    for chunk in pcm.0.chunks(4096) {
        buf.clear();
        buf.extend(chunk.iter().flat_map(|s| s.to_le_bytes()));
        hash.update(&buf[..]);
    }
    hash.finalize().into()
}

fn result(text: &Zeroizing<String>, spoken: Option<String>) -> Row { Row::Result(Arc::new(Zeroizing::new(text.to_string())), spoken) }

/// The language of a transcript: what the engine detected, else the one the user chose.
/// The Apple engine detects none: with «Auto» there is nothing to translate from.
fn spoken(detected: &Option<String>, asked: &Lang) -> Option<String> {
    detected.clone().or_else(|| match asked { Lang::Tag(code) => Some(code.clone()), Lang::Auto => None })
}

/// What settles «Auto» on a doubtful note: the language of the app, then those of the system.
fn preferred_languages() -> Vec<String> {
    let system = sys_locale::get_locales();
    std::iter::once(matrix_desktop::i18n::current().to_owned()).chain(system).filter_map(|l| l.split(['-', '_']).next().map(str::to_lowercase)).collect()
}

/// `None`: the user cancelled, nothing to say.
pub fn download_error(message: &str) -> Option<Error> {
    if message.to_ascii_lowercase().contains("cancel") { None }
    else if message.contains("Hash") || message.contains("Size") || message.contains("wrong content length") { Some(Error::Invalid) }
    else if message.contains("StorageFull") || message.contains("No space") { Some(Error::Storage) }
    else { Some(Error::Network) }
}

impl Run {
    pub fn model(&self) -> Model { self.model }
    pub fn lang(&self) -> Lang { self.lang.clone() }
    pub fn importing(&self) -> bool { self.importing }
    pub fn import_error(&self) -> Option<Error> { self.import_error }
    pub fn clear_import_error(&mut self) { self.import_error = None; }
    pub fn take_switch(&mut self) -> Option<Option<String>> { self.switch.take() }
    /// Only the return to the default: an imported choice stays for the settings.
    pub fn take_fallback(&mut self) -> bool { self.switch.take_if(|id| id.is_none()).is_some() }

    /// Another model: what is shown or in flight belongs to the previous one and goes; its cache entries stay, keyed by it.
    pub fn use_model(&mut self, view: &mut View, id: &str) {
        if self.selected == id { return; }
        // Error lines stay: a rejected own file brings the default back at once, and its line must still be read.
        let failed: Vec<_> = rows(view).iter().filter(|(_, r)| matches!(r, Row::Failed(_))).map(|(k, r)| (k.clone(), r.clone())).collect();
        self.reset(view);
        rows(view).extend(failed);
        self.selected = id.to_owned();
        if self.engine != EngineId::Apple { self.engine = EngineId::Whisper(id.to_owned()); }
        (self.checked, self.settings_download, self.model, self.import_error) = (false, false, Model::Absent, None);
    }

    pub fn import(&mut self, path: std::path::PathBuf) {
        if std::mem::replace(&mut self.importing, true) { return; }
        self.import_error = None;
        self.orders.push(Order::Import(path));
    }

    pub fn on_imported(&mut self, outcome: Result<String, speech_models::Refused>) {
        self.importing = false;
        match outcome {
            Ok(id) => self.switch = Some(Some(id)),
            Err(e) => self.import_error = Some(refused(e)),
        }
    }

    /// An own translation model was loaded or deleted: the translations shown or in flight came from another.
    pub fn check_translation_models(&mut self, view: &mut View) {
        let now = transcribe::own_models_revision();
        if std::mem::replace(&mut self.models_seen, now) == now { return; }
        translations(view).clear();
        for (_, t) in self.translating.drain() { t.cancel.store(true, Ordering::Release); }
    }

    pub fn set_language(&mut self, code: Option<&'static str>) {
        self.lang = code.map_or(Lang::Auto, |c| Lang::Tag(c.to_owned()));
    }

    /// The answer of the check of the model file; requests that waited for it go on.
    pub fn set_checked(&mut self, view: &mut View, cache: &mut TranscriptCache, avail: Availability, installed: bool) {
        self.checked = true;
        // An own file that is gone or altered cannot be fetched again: back to the default.
        if !installed && speech_models::is_custom(&self.selected) { self.switch = Some(None); }
        if !matches!(self.model, Model::Download(_)) { self.model = if installed { Model::Installed } else { Model::Absent }; }
        for id in std::mem::take(&mut self.unchecked) { rows(view).remove(&id); self.start(view, cache, avail, id); }
    }

    pub fn press(&mut self, view: &mut View, cache: &mut TranscriptCache, avail: Availability, id: ScopedTimelineId, press: Press) {
        match press {
            Press::Start => self.start(view, cache, avail, id),
            Press::Download => {
                if !matches!(self.model, Model::Download(_)) { self.begin_download(); }
                let pct = if let Model::Download(n) = self.model { n } else { 0 };
                self.waiting.push(id.clone());
                rows(view).insert(id, Row::Download(pct));
            }
            Press::Cancel => self.cancel(view, id),
            Press::Hide => { rows(view).remove(&id); self.drop_translation(view, &id); }
            Press::Translate(to) => self.translate(view, cache, id, to),
            Press::FetchTranslation => {
                let Some(t) = self.translating.get(&id) else { return };
                if !matches!(translations(view).get(&id), Some(Row::ConsentPair(_))) { return; }
                self.orders.push(Order::FetchModels { job: t.job, models: pair_models(&t.from, t.to), cancel: t.cancel.clone() });
                translations(view).insert(id, Row::Download(0));
            }
            Press::CancelTranslation | Press::HideTranslation => self.drop_translation(view, &id),
            Press::Delete | Press::Import => {}
        }
    }

    /// The model row of the settings.
    pub fn settings(&mut self, view: &mut View, press: Press) {
        match press {
            Press::Download if !matches!(self.model, Model::Download(_)) => { self.settings_download = true; self.begin_download(); }
            Press::Cancel => self.stop_download(view, None),
            Press::Delete => self.delete(view),
            _ => {}
        }
    }

    fn start(&mut self, view: &mut View, cache: &mut TranscriptCache, avail: Availability, id: ScopedTimelineId) {
        if avail == Availability::Unsupported || key(&id, [0; 32], &self.engine, &self.lang).is_none() { return; }
        if matches!(rows(view).get(&id), Some(Row::Consent(_) | Row::Download(_) | Row::Queued | Row::Running(_) | Row::Result(..))) { return; }
        if let Some(hash) = self.hashes.get(&id).copied()
            && let Some(key) = key(&id, hash, &self.engine, &self.lang)
            && let Some(hit) = cache.get(&key)
        {
            rows(view).insert(id, result(&hit.text, spoken(&hit.lang, &self.lang)));
            return;
        }
        if !self.checked { rows(view).insert(id.clone(), Row::Queued); self.unchecked.push(id); return; }
        let consent = match avail { Availability::NeedsModel { .. } => self.model != Model::Installed, Availability::NeedsSystemAsset => true, _ => false };
        if consent { rows(view).insert(id, self.consent()); return; }
        if self.queue.len() >= QUEUE { rows(view).insert(id, Row::Failed(Error::Failed)); return; }
        rows(view).insert(id.clone(), Row::Queued);
        self.queue.push_back(id);
        self.advance(view, cache);
    }

    fn consent(&self) -> Row {
        Row::Consent(speech_models::model(&self.selected))
    }

    fn advance(&mut self, view: &mut View, cache: &TranscriptCache) {
        if self.active.is_some() { return; }
        let Some(id) = self.queue.pop_front() else { return };
        self.next_job += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        rows(view).insert(id.clone(), Row::Running(None));
        self.orders.push(Order::Fetch(id.clone()));
        self.active = Some(Active { id, job: self.next_job, cancel, generation: cache.generation(), stage: Stage::Fetching, hash: None, lang: self.lang.clone() });
    }

    fn begin_download(&mut self) {
        self.model = Model::Download(0);
        self.orders.push(Order::Download(self.lang.clone()));
    }

    /// Ends the active job once its answer (or its cancellation) is in.
    fn finish(&mut self, view: &mut View, cache: &TranscriptCache) {
        self.active = None;
        if let Some(id) = self.delete_after.take() { self.forget_model(id); }
        self.advance(view, cache);
    }

    fn cancel(&mut self, view: &mut View, id: ScopedTimelineId) {
        let was = rows(view).remove(&id);
        if matches!(was, Some(Row::Download(_))) {
            self.waiting.retain(|w| *w != id);
            if self.waiting.is_empty() && !self.settings_download { self.stop_download(view, None); }
            return;
        }
        self.queue.retain(|q| *q != id);
        self.unchecked.retain(|q| *q != id);
        if self.active.as_ref().is_some_and(|a| a.id == id) { self.cancel_active(); }
    }

    /// The fetch stops at once; a job in the worker is told to stop and its answer is dropped.
    fn cancel_active(&mut self) {
        let Some(a) = &self.active else { return };
        a.cancel.store(true, Ordering::Release);
        if matches!(a.stage, Stage::Fetching) {
            self.orders.push(Order::CancelFetch);
            self.active = None;
        }
    }

    fn stop_download(&mut self, view: &mut View, error: Option<Error>) {
        self.orders.push(Order::CancelDownload);
        self.settings_download = false;
        if !matches!(self.model, Model::Installed) { self.model = Model::Absent; }
        for id in std::mem::take(&mut self.waiting) {
            match error { Some(e) => rows(view).insert(id, Row::Failed(e)), None => rows(view).remove(&id) };
        }
    }

    pub fn on_download_progress(&mut self, view: &mut View, percent: u8) {
        if !matches!(self.model, Model::Download(_)) { return; }
        self.model = Model::Download(percent);
        for id in &self.waiting { rows(view).insert(id.clone(), Row::Download(percent)); }
    }

    pub fn on_download(&mut self, view: &mut View, cache: &mut TranscriptCache, avail: Availability, outcome: Result<(), String>) {
        match outcome {
            Ok(()) => {
                self.model = Model::Installed;
                for id in std::mem::take(&mut self.waiting) { rows(view).remove(&id); self.start(view, cache, avail, id); }
            }
            Err(message) => {
                self.model = Model::Absent;
                let error = download_error(&message);
                for id in std::mem::take(&mut self.waiting) {
                    match error { Some(e) => rows(view).insert(id, Row::Failed(e)), None => rows(view).remove(&id) };
                }
            }
        }
        self.settings_download = false;
    }

    fn delete(&mut self, view: &mut View) {
        for id in self.queue.drain(..) { rows(view).remove(&id); }
        if let Some(a) = &self.active { rows(view).remove(&a.id); }
        let running = matches!(self.active.as_ref().map(|a| &a.stage), Some(Stage::Running));
        self.cancel_active();
        let id = self.selected.clone();
        if speech_models::is_custom(&id) { self.switch = Some(None); }
        if running { self.delete_after = Some(id); } else { self.forget_model(id); }
    }

    fn forget_model(&mut self, id: String) {
        if id == self.selected { self.model = Model::Absent; }
        self.orders.push(Order::DeleteModel(id));
    }

    /// The audio of the note being fetched; dropped (and zeroized) when nobody waits for it any more.
    pub fn on_audio(&mut self, view: &mut View, cache: &mut TranscriptCache, event: &EventId, audio: Result<Pcm16k, SttError>) {
        let Some(a) = self.active.as_mut() else { return };
        if !matches!(&a.id.id, TimelineId::Server(e) if e == event) || a.cancel.load(Ordering::Acquire) || !matches!(a.stage, Stage::Fetching) { return; }
        let pcm = match audio { Ok(pcm) => pcm, Err(e) => return self.fail(view, cache, e) };
        let hash = digest(&pcm);
        a.hash = Some(hash);
        let id = a.id.clone();
        self.hashes.insert(id.clone(), hash);
        if let Some(key) = key(&id, hash, &self.engine, &a.lang) && let Some(hit) = cache.get(&key) {
            rows(view).insert(id, result(&hit.text, spoken(&hit.lang, &a.lang)));
            return self.finish(view, cache);
        }
        a.stage = Stage::Running;
        self.orders.push(Order::Transcribe { job: a.job, pcm, lang: a.lang.clone(), cancel: a.cancel.clone() });
    }

    pub fn on_event(&mut self, view: &mut View, cache: &mut TranscriptCache, event: TranscribeEvent) {
        let current = |a: &Option<Active>, job: u64| a.as_ref().is_some_and(|a| a.job == job && matches!(a.stage, Stage::Running));
        match event {
            TranscribeEvent::Progress { id: job, fraction } => {
                if let Some(a) = &self.active && current(&self.active, job) && !a.cancel.load(Ordering::Acquire) {
                    rows(view).insert(a.id.clone(), Row::Running(Some((fraction.clamp(0., 1.) * 100.) as u8)));
                }
            }
            TranscribeEvent::Done { id: job, transcript } => {
                if !current(&self.active, job) { return; }
                let Some(a) = self.active.take() else { return };
                if !a.cancel.load(Ordering::Acquire) && let Some(hash) = a.hash && let Some(key) = key(&a.id, hash, &self.engine, &a.lang) {
                    let copy = Transcript { text: Zeroizing::new(transcript.text.to_string()), lang: transcript.lang.clone(), engine: transcript.engine.clone() };
                    // A stale result is neither stored nor shown.
                    if cache.put_if_current(a.generation, key, copy) { rows(view).insert(a.id, result(&transcript.text, spoken(&transcript.lang, &a.lang))); } else { rows(view).remove(&a.id); }
                }
                self.finish(view, cache);
            }
            TranscribeEvent::Failed { id: job, error } => {
                if !current(&self.active, job) { return; }
                self.fail(view, cache, error);
            }
        }
    }

    fn fail(&mut self, view: &mut View, cache: &TranscriptCache, error: SttError) {
        if let Some(a) = &self.active && !a.cancel.load(Ordering::Acquire) {
            let row = match error {
                SttError::Cancelled => None,
                SttError::NoSpeech => Some(Row::Empty),
                SttError::TooLong => Some(Row::Failed(Error::TooLong)),
                SttError::Unsupported => Some(Row::Failed(Error::Language)),
                SttError::Cpu => Some(Row::Failed(Error::Cpu)),
                SttError::NoModel => Some(self.consent()),
                SttError::ModelInvalid if speech_models::is_custom(&self.selected) => Some(Row::Failed(Error::InvalidModel)),
                SttError::ModelInvalid => Some(Row::Failed(Error::Invalid)),
                SttError::Memory => Some(Row::Failed(Error::Memory)),
                SttError::Decode | SttError::Engine => Some(Row::Failed(Error::Failed)),
            };
            if matches!(error, SttError::NoModel | SttError::ModelInvalid) {
                self.model = Model::Absent;
                if speech_models::is_custom(&self.selected) { self.switch = Some(None); }
            }
            match row { Some(r) => rows(view).insert(a.id.clone(), r), None => rows(view).remove(&a.id) };
        }
        self.finish(view, cache);
    }

    fn translate(&mut self, view: &mut View, cache: &mut TranscriptCache, id: ScopedTimelineId, to: &'static str) {
        if matches!(translations(view).get(&id), Some(Row::ConsentPair(_) | Row::Download(_) | Row::Running(_) | Row::Result(..))) { return; }
        let Some(Row::Result(_, Some(from))) = rows(view).get(&id) else { return };
        let from = from.clone();
        let Some(hash) = self.hashes.get(&id).copied() else { return };
        let Some(mut key) = key(&id, hash, &self.engine, &Lang::Tag(from.clone())) else { return };
        key.target = Some(Lang::Tag(to.to_owned()));
        key.via = transcribe::route_identity(&from, to);
        if let Some(hit) = cache.get(&key) {
            translations(view).insert(id, result(&hit.text, None));
            return;
        }
        self.next_job += 1;
        let t = Translating { job: self.next_job, cancel: Arc::new(AtomicBool::new(false)), generation: cache.generation(), key, from, to };
        self.translating.insert(id.clone(), t);
        self.submit(view, cache, id);
    }

    /// Hands the shown transcript to the translation worker (again, after the models of its pair arrived).
    fn submit(&mut self, view: &mut View, cache: &TranscriptCache, id: ScopedTimelineId) {
        let Some(Row::Result(text, _)) = rows(view).get(&id) else { return self.drop_translation(view, &id) };
        let texts = vec![Zeroizing::new(text.to_string())];
        let Some(t) = self.translating.get_mut(&id) else { return };
        t.generation = cache.generation();
        self.orders.push(Order::Translate { job: t.job, texts, from: Lang::Tag(t.from.clone()), to: Lang::Tag(t.to.to_owned()), cancel: t.cancel.clone() });
        translations(view).insert(id, Row::Running(None));
    }

    fn drop_translation(&mut self, view: &mut View, id: &ScopedTimelineId) {
        if let Some(t) = self.translating.remove(id) { t.cancel.store(true, Ordering::Release); }
        translations(view).remove(id);
    }

    /// An answer for a job nobody waits for any more (cancelled, hidden, redacted) is dropped.
    pub fn on_translation(&mut self, view: &mut View, cache: &mut TranscriptCache, update: TranslationUpdate) {
        use TranslationUpdate as U;
        let (U::Missing { job, .. } | U::Progress { job, .. } | U::Fetched { job, .. } | U::Done { job, .. } | U::Failed { job, .. }) = &update;
        let Some(id) = self.translating.iter().find(|(_, t)| t.job == *job).map(|(id, _)| id.clone()) else { return };
        let end = |error: Option<Error>| error.map(Row::Failed);
        let row = match update {
            U::Missing { models, .. } => { translations(view).insert(id, Row::ConsentPair(models)); return; }
            U::Progress { percent, .. } => { translations(view).insert(id, Row::Download(percent)); return; }
            U::Fetched { outcome: Ok(()), .. } => return self.submit(view, cache, id),
            U::Fetched { outcome: Err(message), .. } => end(download_error(&message)),
            U::Done { mut texts, .. } => {
                let Some(text) = texts.pop() else { return self.drop_translation(view, &id) };
                let Some(t) = self.translating.remove(&id) else { return };
                let row = result(&text, None);
                let value = Transcript { text, lang: Some(t.to.to_owned()), engine: t.key.engine.clone() };
                // A stale result is neither stored nor shown.
                if cache.put_if_current(t.generation, t.key, value) { translations(view).insert(id, row); } else { translations(view).remove(&id); }
                return;
            }
            U::Failed { error, .. } => end(match error {
                SttError::Cancelled => None,
                SttError::ModelInvalid => Some(Error::Invalid),
                SttError::Unsupported => Some(Error::Language),
                _ => Some(Error::Translation),
            }),
        };
        self.translating.remove(&id);
        match row { Some(r) => translations(view).insert(id, r), None => translations(view).remove(&id) };
    }

    /// A redaction, a gap or a removal reached the cache: what it covered leaves the view and no late answer comes back.
    pub fn forget(&mut self, view: &mut View, account: u64, room: Option<&str>, events: &[String]) {
        let hit = |id: &ScopedTimelineId| id.scope.account_id.as_u64() == account
            && room.is_none_or(|r| id.scope.room_id.as_str() == r)
            && (events.is_empty() || matches!(&id.id, TimelineId::Server(e) if events.iter().any(|x| x == e.as_str())));
        rows(view).retain(|id, _| !hit(id));
        translations(view).retain(|id, _| !hit(id));
        self.translating.retain(|id, t| { if hit(id) { t.cancel.store(true, Ordering::Release); } !hit(id) });
        self.queue.retain(|id| !hit(id));
        self.unchecked.retain(|id| !hit(id));
        self.waiting.retain(|id| !hit(id));
        self.hashes.retain(|id, _| !hit(id));
        if self.active.as_ref().is_some_and(|a| hit(&a.id)) { self.cancel_active(); }
    }

    /// Logout, account change, session replaced: nothing of the account stays in view or in flight.
    pub fn reset(&mut self, view: &mut View) {
        rows(view).clear();
        translations(view).clear();
        for (_, t) in self.translating.drain() { t.cancel.store(true, Ordering::Release); }
        (self.queue, self.unchecked, self.waiting) = Default::default();
        self.hashes.clear();
        self.cancel_active();
        // A job in the worker finishes into the void: `cancel` is set, so its answer is dropped.
    }
}

fn rows(view: &mut View) -> &mut HashMap<ScopedTimelineId, Row> { Arc::make_mut(&mut view.rows) }
fn translations(view: &mut View) -> &mut HashMap<ScopedTimelineId, Row> { Arc::make_mut(&mut view.translations) }

/// The parts of the work that are not the engine's media lane.
pub struct Back {
    dirs: AppDirs,
    selected: String,
    /// Reads the free memory (tests give their own).
    memory: fn() -> Option<u64>,
    import: Option<mpsc::Receiver<Result<String, speech_models::Refused>>>,
    ctx: Option<eframe::egui::Context>,
    worker: Option<(Box<dyn Fn(TranscribeCommand) -> bool>, mpsc::Receiver<TranscribeEvent>)>,
    pending: Vec<TranscribeEvent>,
    download: Option<(Arc<AtomicBool>, Arc<AtomicU8>, mpsc::Receiver<Result<(), String>>)>,
    check: Option<mpsc::Receiver<bool>>,
    checking: bool,
    #[cfg(feature = "mt-local")]
    translator: Option<Translator>,
    translation_pending: Vec<TranslationUpdate>,
    fetches: Vec<(u64, Arc<AtomicU8>, mpsc::Receiver<Result<(), String>>)>,
}

#[cfg(feature = "mt-local")]
type Translator = (Box<dyn Fn(TranslateCommand) -> bool>, mpsc::Receiver<TranslateEvent>);

pub enum Update { Checked(bool), Progress(u8), Downloaded(Result<(), String>), Imported(Result<String, speech_models::Refused>), Event(TranscribeEvent), Translation(TranslationUpdate) }

impl Back {
    pub fn new(dirs: AppDirs) -> Self {
        Self { dirs, selected: speech_models::DEFAULT.into(), memory: speech_models::available_memory, import: None, ctx: None, worker: None, pending: Vec::new(), download: None, check: None, checking: false, #[cfg(feature = "mt-local")] translator: None, translation_pending: Vec::new(), fetches: Vec::new() }
    }

    pub fn set_ctx(&mut self, ctx: &eframe::egui::Context) {
        if self.ctx.is_none() { self.ctx = Some(ctx.clone()); }
    }

    /// The choice remembered on this device.
    pub fn saved(&self) -> String { speech_models::selected(&self.dirs) }

    pub fn custom(&self) -> Option<(String, u64)> { speech_models::custom(&self.dirs) }

    /// The user's own choice, kept on this device.
    pub fn choose(&self, id: &str) {
        if let Err(e) = speech_models::select(&self.dirs, id) { matrix_domain::qeprintln!("speech model choice: {e}"); }
    }

    pub fn forget_choice(&self) {
        if let Err(e) = speech_models::forget(&self.dirs) { matrix_domain::qeprintln!("speech model choice: {e}"); }
    }

    /// Takes the model in use (saves nothing); what concerned the previous one is dropped.
    pub fn select(&mut self, id: &str) {
        if self.selected == id { return; }
        if let Some((cancel, ..)) = self.download.take() { cancel.store(true, Ordering::Release); }
        (self.check, self.checking) = (None, false);
        self.selected = id.to_owned();
    }

    /// Hashes the chosen model once, off the UI thread.
    pub fn check_model(&mut self) {
        if std::mem::replace(&mut self.checking, true) { return; }
        let (dirs, ctx, (tx, rx)) = (self.dirs.clone(), self.ctx.clone(), mpsc::channel());
        self.check = Some(rx);
        let id = self.selected.clone();
        std::thread::spawn(move || {
            let _ = tx.send(speech_models::verify(&dirs, &id));
            if let Some(ctx) = ctx { ctx.request_repaint(); }
        });
    }

    pub fn exec(&mut self, order: Order) {
        match order {
            Order::Transcribe { job, pcm, lang, cancel } => {
                let model = speech_models::path(&self.dirs, &self.selected).unwrap_or_default();
                let (dirs, path, id) = (self.dirs.clone(), model.clone(), self.selected.clone());
                // Size and hash at every job (the worker runs this on its own thread): the file may have changed since the first check.
                let memory = self.memory;
                let verify = Arc::new(move || {
                    if !path.is_file() { Err(SttError::NoModel) }
                    else if !speech_models::verify(&dirs, &id) { Err(SttError::ModelInvalid) }
                    else if !speech_models::fits(&dirs, &id, memory()) { Err(SttError::Memory) }
                    else { Ok(()) }
                });
                let sent = self.worker().is_some_and(|send| send(TranscribeCommand { id: job, pcm, lang, prefer: preferred_languages(), model, verify, cancel }));
                if !sent { self.pending.push(TranscribeEvent::Failed { id: job, error: SttError::Engine }); }
            }
            Order::Download(lang) => self.begin_download(lang),
            Order::CancelDownload => if let Some((cancel, ..)) = &self.download { cancel.store(true, Ordering::Release); },
            Order::DeleteModel(id) => {
                if let Some(path) = speech_models::path(&self.dirs, &id) { let _ = std::fs::remove_file(path); }
            }
            Order::Import(source) => {
                let dirs = self.dirs.clone();
                self.import = Some(import_on_thread(self.ctx.clone(), source, move |source| speech_models::import(&dirs, source, speech_models::LIMIT)));
            }
            Order::Translate { job, texts, from, to, cancel } => self.translate(job, texts, from, to, cancel),
            Order::FetchModels { job, models, cancel } => self.fetch_pair(job, models, cancel),
            Order::Fetch(_) | Order::CancelFetch => {}
        }
    }

    fn worker(&mut self) -> Option<&dyn Fn(TranscribeCommand) -> bool> {
        if self.worker.is_none() {
            let (commands, from_thread) = mpsc::channel();
            let (events, receiver) = mpsc::channel();
            let ctx = self.ctx.clone();
            // The worker needs a tokio runtime: its own thread, parked while idle.
            std::thread::Builder::new().name("transcribe".into()).spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                rt.block_on(async move {
                    let (command, mut done) = transcribe::start_whisper_worker();
                    if commands.send(command).is_err() { return; }
                    while let Some(event) = done.recv().await {
                        if events.send(event).is_err() { break; }
                        if let Some(ctx) = &ctx { ctx.request_repaint(); }
                    }
                });
            }).ok()?;
            let commands = from_thread.recv().ok()?;
            self.worker = Some((Box::new(move |c| commands.try_send(c).is_ok()), receiver));
        }
        self.worker.as_ref().map(|(send, _)| &**send)
    }

    fn translate(&mut self, job: u64, texts: Vec<Zeroizing<String>>, from: Lang, to: Lang, cancel: Arc<AtomicBool>) {
        let (Lang::Tag(a), Lang::Tag(b)) = (&from, &to) else { return };
        // Sizes only, no hashing here: the worker verifies each model before loading it.
        let missing: Vec<_> = pair_models(a, b).into_iter().filter(|m| !models::path(&self.dirs, m).is_ok_and(|p| p.is_dir())).collect();
        if !missing.is_empty() {
            self.translation_pending.push(TranslationUpdate::Missing { job, models: missing });
            return;
        }
        #[cfg(feature = "mt-local")]
        {
            let dirs = self.dirs.clone();
            let open = Arc::new(move |pair: &str| {
                if transcribe::own_model(pair).is_some() {
                    // Damaged: removed, and the pair goes back to the catalogued model.
                    return translation_models::open(&dirs, pair).map_err(|_| { translation_models::refresh(&dirs); SttError::ModelInvalid });
                }
                let model = pair_model(pair).ok_or(SttError::Unsupported)?;
                // A damaged model is removed, so that «Retry» asks to download it again.
                models::open_dir(&dirs, model).map_err(|_| { let _ = models::delete(&dirs, model); SttError::ModelInvalid })
            });
            let command = TranslateCommand { id: job, texts, from, to, open, cancel };
            if self.translator().is_some_and(|send| send(command)) { return; }
        }
        #[cfg(not(feature = "mt-local"))]
        drop((texts, cancel));
        self.translation_pending.push(TranslationUpdate::Failed { job, error: SttError::Engine });
    }

    #[cfg(feature = "mt-local")]
    fn translator(&mut self) -> Option<&dyn Fn(TranslateCommand) -> bool> {
        if self.translator.is_none() {
            let (commands, from_thread) = mpsc::channel();
            let (events, receiver) = mpsc::channel();
            let ctx = self.ctx.clone();
            std::thread::Builder::new().name("translate".into()).spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                rt.block_on(async move {
                    let (command, mut done) = matrix_engine::translate::start_translation_worker();
                    if commands.send(command).is_err() { return; }
                    while let Some(event) = done.recv().await {
                        if events.send(event).is_err() { break; }
                        if let Some(ctx) = &ctx { ctx.request_repaint(); }
                    }
                });
            }).ok()?;
            let commands = from_thread.recv().ok()?;
            self.translator = Some((Box::new(move |c| commands.try_send(c).is_ok()), receiver));
        }
        self.translator.as_ref().map(|(send, _)| &**send)
    }

    fn fetch_pair(&mut self, job: u64, pair: Vec<&'static models::Model>, cancel: Arc<AtomicBool>) {
        let (percent, (tx, rx)) = (Arc::new(AtomicU8::new(0)), mpsc::channel());
        self.fetches.push((job, percent.clone(), rx));
        let (dirs, ctx) = (self.dirs.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let (total, mut before) = (pair.iter().map(|m| m.size).sum::<u64>().max(1), 0);
            let outcome = pair.into_iter().try_for_each(|model| {
                loop {
                    let done = models::download(&dirs, model, &cancel, &mut |bytes| percent.store(((before + bytes).saturating_mul(100) / total).min(100) as u8, Ordering::Relaxed));
                    // Another note or the settings row holds this model: wait for it instead of failing.
                    if done.as_ref().is_err_and(|e| e == "download in progress") && !cancel.load(Ordering::Acquire) {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                        continue;
                    }
                    before += model.size;
                    break done;
                }
            });
            let _ = tx.send(outcome);
            if let Some(ctx) = ctx { ctx.request_repaint(); }
        });
    }

    fn begin_download(&mut self, lang: Lang) {
        if self.download.is_some() { return; }
        let (cancel, percent, (tx, rx)) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU8::new(0)), mpsc::channel());
        self.download = Some((cancel.clone(), percent.clone(), rx));
        let (dirs, ctx, id) = (self.dirs.clone(), self.ctx.clone(), self.selected.clone());
        std::thread::spawn(move || {
            let outcome = download(&dirs, &id, &lang, &cancel, &percent);
            let _ = tx.send(outcome);
            if let Some(ctx) = ctx { ctx.request_repaint(); }
        });
    }

    pub fn poll(&mut self) -> Vec<Update> {
        let mut out: Vec<Update> = self.pending.drain(..).map(Update::Event).collect();
        if let Some(Ok(installed)) = self.check.as_ref().map(|r| r.try_recv()) { self.check = None; out.push(Update::Checked(installed)); }
        if let Some(outcome) = imported(&mut self.import) { out.push(Update::Imported(outcome)); }
        if let Some((_, receiver)) = &self.worker { out.extend(receiver.try_iter().map(Update::Event)); }
        if let Some((_, percent, rx)) = &self.download {
            match rx.try_recv() {
                Ok(outcome) => { self.download = None; out.push(Update::Downloaded(outcome)); }
                Err(mpsc::TryRecvError::Empty) => {
                    out.push(Update::Progress(percent.load(Ordering::Relaxed)));
                    if let Some(ctx) = &self.ctx { ctx.request_repaint_after(std::time::Duration::from_millis(200)); }
                }
                Err(mpsc::TryRecvError::Disconnected) => { self.download = None; out.push(Update::Downloaded(Err("download thread".into()))); }
            }
        }
        out.extend(self.translation_pending.drain(..).map(Update::Translation));
        #[cfg(feature = "mt-local")]
        if let Some((_, receiver)) = &self.translator {
            out.extend(receiver.try_iter().map(|event| Update::Translation(match event {
                TranslateEvent::Done { id, texts } => TranslationUpdate::Done { job: id, texts },
                TranslateEvent::Failed { id, error } => TranslationUpdate::Failed { job: id, error },
            })));
        }
        let ctx = &self.ctx;
        self.fetches.retain(|(job, percent, rx)| {
            let (update, waiting) = match rx.try_recv() {
                Ok(outcome) => (TranslationUpdate::Fetched { job: *job, outcome }, false),
                Err(mpsc::TryRecvError::Empty) => (TranslationUpdate::Progress { job: *job, percent: percent.load(Ordering::Relaxed) }, true),
                Err(mpsc::TryRecvError::Disconnected) => (TranslationUpdate::Fetched { job: *job, outcome: Err("download thread".into()) }, false),
            };
            if waiting && let Some(ctx) = ctx { ctx.request_repaint_after(std::time::Duration::from_millis(200)); }
            out.push(Update::Translation(update));
            waiting
        });
        out
    }
}

/// Runs an own file's import off the UI thread.
fn import_on_thread<T: Send + 'static>(ctx: Option<eframe::egui::Context>, source: std::path::PathBuf, import: impl FnOnce(&std::path::Path) -> T + Send + 'static) -> mpsc::Receiver<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let outcome = import(&source);
        // On a phone the picked file is the app's own copy: no second one stays.
        if cfg!(any(target_os = "android", target_os = "ios")) { let _ = std::fs::remove_file(source); }
        let _ = tx.send(outcome);
        if let Some(ctx) = ctx { ctx.request_repaint(); }
    });
    rx
}

/// The answer of a running import, once. A thread that died leaves no model: nothing stays «in progress».
fn imported<T>(import: &mut Option<mpsc::Receiver<Result<T, speech_models::Refused>>>) -> Option<Result<T, speech_models::Refused>> {
    let answer = match import.as_ref()?.try_recv() {
        Ok(answer) => answer,
        Err(mpsc::TryRecvError::Empty) => return None,
        Err(mpsc::TryRecvError::Disconnected) => Err(speech_models::Refused::Invalid),
    };
    *import = None;
    Some(answer)
}

fn refused(e: speech_models::Refused) -> Error {
    match e {
        speech_models::Refused::Invalid => Error::InvalidModel,
        speech_models::Refused::TooLarge => Error::ModelTooLarge,
        speech_models::Refused::Storage => Error::Storage,
        speech_models::Refused::Memory => Error::Memory,
    }
}

fn pair_model(pair: &str) -> Option<&'static models::Model> {
    models::MODELS.iter().find(|m| m.id.strip_prefix("opus-mt-") == Some(pair))
}

/// The catalogued models a translation needs: none, one, or two through English.
fn pair_models(from: &str, to: &str) -> Vec<&'static models::Model> {
    transcribe::translation_route(from, to).unwrap_or_default().iter().filter(|pair| transcribe::own_model(pair).is_none()).filter_map(|pair| pair_model(pair)).collect()
}

#[cfg(feature = "mt-local")]
/// The models these (from, to) pairs still need on this device, each once.
pub fn missing_models(dirs: &AppDirs, pairs: &[(&str, &str)]) -> Vec<&'static models::Model> {
    let mut out: Vec<&'static models::Model> = Vec::new();
    for model in pairs.iter().flat_map(|(from, to)| pair_models(from, to)) {
        if !out.iter().any(|m| m.id == model.id) && !models::path(dirs, model).is_ok_and(|p| p.is_dir()) { out.push(model); }
    }
    out
}

fn download(dirs: &AppDirs, id: &str, lang: &Lang, cancel: &AtomicBool, percent: &AtomicU8) -> Result<(), String> {
    #[cfg(all(feature = "stt-apple", target_vendor = "apple"))]
    if transcribe::backend() == transcribe::Backend::Apple {
        return matrix_engine::transcribe_apple::install_asset(lang, cancel, |f| percent.store((f * 100.) as u8, Ordering::Relaxed)).map_err(|e| format!("{e:?}"));
    }
    let _ = lang;
    let model = speech_models::catalogued(id).ok_or("invalid model")?;
    models::download(dirs, model, cancel, &mut |bytes| percent.store((bytes.saturating_mul(100) / model.size).min(100) as u8, Ordering::Relaxed))
}

pub fn speech_model() -> &'static models::Model {
    models::MODELS.iter().find(|m| m.kind == models::Kind::Speech).expect("the catalogue has a speech model")
}

pub fn translation_models() -> impl Iterator<Item = &'static models::Model> {
    models::MODELS.iter().filter(|m| matches!(m.kind, models::Kind::Translation { .. }))
}

/// The two models of a row: `lang` to English and back.
pub fn lang_models(lang: &str) -> impl Iterator<Item = &'static models::Model> {
    translation_models().filter(move |m| m.id.strip_prefix("opus-mt-").and_then(|p| p.split_once('-'))
        .is_some_and(|(from, to)| (from == lang && to == "en") || (from == "en" && to == lang)))
}

/// The translation rows of the settings: one language is downloaded and removed at a time.
pub struct Translation {
    dirs: AppDirs,
    downloads: Vec<(&'static str, Arc<AtomicBool>, Arc<AtomicU8>, std::thread::JoinHandle<()>)>,
    /// The pair the file dialog is open for.
    picking: Option<(&'static str, &'static str)>,
    import: Option<mpsc::Receiver<Result<(), speech_models::Refused>>>,
    error: Option<Error>,
    /// `own()` as last read, and the registry's revision then.
    own: Option<(u64, Vec<(String, u64)>)>,
}

impl Translation {
    pub fn new(dirs: AppDirs) -> Self { Self { dirs, downloads: Vec::new(), picking: None, import: None, error: None, own: None } }

    /// The own models on this device: pair and bytes.
    pub fn own(&mut self) -> Vec<(String, u64)> {
        let revision = transcribe::own_models_revision();
        if self.own.as_ref().is_none_or(|(at, _)| *at != revision) {
            let own = translation_models::list(&self.dirs).into_keys().map(|pair| { let size = translation_models::size(&self.dirs, &pair); (pair, size) }).collect();
            self.own = Some((revision, own));
        }
        self.own.as_ref().map(|(_, own)| own.clone()).unwrap_or_default()
    }

    pub fn importing(&self) -> bool { self.import.is_some() }
    pub fn error(&self) -> Option<Error> { self.error }
    pub fn clear_error(&mut self) { self.error = None; }
    #[cfg(test)]
    pub fn refuse(&mut self) { self.error = Some(Error::InvalidModel); }

    /// The dialog's title names the pair, which also tells its answer from the other file buttons'.
    fn dialog(from: &str, to: &str) -> String { format!("{} → {}", crate::transcription::language_name(from), crate::transcription::language_name(to)) }

    pub fn own_press(&mut self, press: OwnPress, ctx: &eframe::egui::Context) {
        match press {
            OwnPress::Load(from, to) if self.import.is_none() => {
                (self.picking, self.error) = (Some((from, to)), None);
                crate::pick::start_up_to(ctx, &Self::dialog(from, to), speech_models::LIMIT);
            }
            OwnPress::Load(..) => {}
            OwnPress::Delete(pair) => {
                if let Err(e) = translation_models::delete(&self.dirs, &pair) { matrix_domain::qeprintln!("translation model removal: {e}"); }
                translation_models::refresh(&self.dirs);
            }
        }
    }

    /// Takes the chosen file and the answer of its import; called each frame, settings open or not.
    pub fn poll(&mut self, ctx: &eframe::egui::Context) {
        if let Some((from, to)) = self.picking && let Some(path) = crate::pick::done(&Self::dialog(from, to)) {
            self.picking = None;
            self.load(from, to, path, ctx);
        }
        if let Some(outcome) = imported(&mut self.import) {
            self.error = outcome.err().map(refused);
        }
    }

    #[cfg(feature = "mt-local")]
    fn load(&mut self, from: &'static str, to: &'static str, path: std::path::PathBuf, ctx: &eframe::egui::Context) {
        let dirs = self.dirs.clone();
        self.import = Some(import_on_thread(Some(ctx.clone()), path, move |source| {
            let done = translation_models::import(&dirs, from, to, source, speech_models::LIMIT, translation_models::probe);
            translation_models::refresh(&dirs);
            done
        }));
    }

    /// Without the engine the settings offer no file.
    #[cfg(not(feature = "mt-local"))]
    fn load(&mut self, _: &str, _: &str, _: std::path::PathBuf, _: &eframe::egui::Context) {}

    fn on_disk(&self, model: &models::Model) -> bool { models::path(&self.dirs, model).is_ok_and(|p| p.is_dir()) }

    /// Each row's state and pairs on disk. A pack folder appears only complete and verified
    /// (and is verified again at each use), so a look at the folders also sees what a note downloaded.
    pub fn rows(&mut self, ctx: &eframe::egui::Context) -> Vec<LangRow> {
        self.downloads.retain(|(.., thread)| !thread.is_finished());
        LANGS.iter().copied().filter(|l| *l != "en").map(|lang| {
            let have: Vec<_> = lang_models(lang).filter(|m| self.on_disk(m)).collect();
            let state = match self.downloads.iter().find(|(l, cancel, ..)| *l == lang && !cancel.load(Ordering::Acquire)) {
                Some((_, _, percent, _)) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                    Model::Download(percent.load(Ordering::Relaxed))
                }
                None if have.len() == lang_models(lang).count() => Model::Installed,
                None => Model::Absent,
            };
            LangRow { lang, state, have }
        }).collect()
    }

    pub fn press(&mut self, lang: &'static str, press: Press, ctx: &eframe::egui::Context) {
        match press {
            Press::Download if !self.downloads.iter().any(|(l, ..)| *l == lang) => {
                let (cancel, percent) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU8::new(0)));
                let (dirs, ctx, stop, shown) = (self.dirs.clone(), ctx.clone(), cancel.clone(), percent.clone());
                let missing: Vec<_> = lang_models(lang).filter(|m| !self.on_disk(m)).collect();
                let thread = std::thread::spawn(move || {
                    let (total, mut before) = (missing.iter().map(|m| m.size).sum::<u64>().max(1), 0);
                    missing.into_iter().all(|model| {
                        let fetched = models::download(&dirs, model, &stop, &mut |bytes| shown.store(((before + bytes).saturating_mul(100) / total).min(100) as u8, Ordering::Relaxed));
                        before += model.size;
                        fetched.is_ok()
                    });
                    ctx.request_repaint();
                });
                self.downloads.push((lang, cancel, percent, thread));
            }
            Press::Cancel => for (l, cancel, ..) in &self.downloads { if *l == lang { cancel.store(true, Ordering::Release); } },
            Press::Delete => {
                for model in lang_models(lang) {
                    if let Err(e) = models::delete(&self.dirs, model) { matrix_domain::qeprintln!("translation model removal: {e}"); }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use matrix_domain::{AccountId, RoomId, RoomScope};

    const NEEDS: Availability = Availability::NeedsModel { id: "base-q5_1", bytes: 1 };

    #[test]
    fn a_transcript_is_cached_per_model_and_per_own_file() {
        let (mut run, mut view, mut cache) = rig(true);
        let note = id("$a");
        let custom = |c: &str| format!("custom-{}", c.repeat(64));
        let (one, two) = (custom("1"), custom("2"));
        let models = [speech_models::DEFAULT, "ggml-large-v3-turbo-q5_0", one.as_str(), two.as_str()];
        for (n, model) in models.iter().enumerate() {
            run.use_model(&mut view, model);
            run.set_checked(&mut view, &mut cache, NEEDS, true);
            assert!(view.rows.is_empty(), "nothing of the previous model stays on screen");
            let job = running(&mut run, &mut view, &mut cache, &note);
            run.on_event(&mut view, &mut cache, done(job, &n.to_string()));
        }
        for (n, model) in models.iter().enumerate() {
            run.use_model(&mut view, model);
            run.set_checked(&mut view, &mut cache, NEEDS, true);
            run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::Start);
            take(&mut run);
            run.on_audio(&mut view, &mut cache, &event(&note), Ok(pcm()));
            assert!(take(&mut run).is_empty(), "cache hit");
            assert!(matches!(view.rows.get(&note), Some(Row::Result(t, _)) if t.as_str() == n.to_string()), "{model}");
        }
    }

    #[test]
    fn a_new_run_keys_its_transcripts_by_the_default_model() {
        let run = Run::default();
        assert!(run.engine == EngineId::Apple || run.engine == EngineId::Whisper(speech_models::DEFAULT.into()));
    }

    #[test]
    fn a_change_of_model_stops_the_running_job_and_asks_with_the_new_size() {
        let (mut run, mut view, mut cache) = rig(true);
        let note = id("$a");
        let job = running(&mut run, &mut view, &mut cache, &note);
        run.use_model(&mut view, "ggml-large-v3-turbo-q5_0");
        run.on_event(&mut view, &mut cache, done(job, "old"));
        assert!(view.rows.is_empty());
        run.set_checked(&mut view, &mut cache, NEEDS, false);
        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::Start);
        assert!(matches!(view.rows.get(&note), Some(Row::Consent(m)) if m.id == "ggml-large-v3-turbo-q5_0"));
        assert!(run.take_switch().is_none(), "a catalogued model can be downloaded again");
    }

    #[test]
    fn removing_or_losing_the_own_file_returns_to_the_default() {
        let own = format!("custom-{}", "1".repeat(64));
        for removed in [true, false] {
            let (mut run, mut view, mut cache) = rig(true);
            run.use_model(&mut view, &own);
            run.set_checked(&mut view, &mut cache, NEEDS, removed);
            if removed {
                run.settings(&mut view, Press::Delete);
                assert!(matches!(take(&mut run).pop(), Some(Order::DeleteModel(i)) if i == own));
            }
            assert_eq!(run.take_switch(), Some(None), "removed {removed}");
        }
    }

    #[test]
    fn an_import_chooses_the_file_or_says_one_line() {
        let (mut run, ..) = rig(true);
        run.import("a".into());
        run.import("b".into());
        assert!(run.importing() && matches!(take(&mut run)[..], [Order::Import(_)]));
        run.on_imported(Err(speech_models::Refused::TooLarge));
        assert!(!run.importing() && matches!(run.import_error(), Some(Error::ModelTooLarge)) && run.take_switch().is_none());
        run.import("c".into());
        assert!(run.import_error().is_none());
        run.on_imported(Ok("x".into()));
        assert_eq!(run.take_switch(), Some(Some("x".into())));
    }

    /// An installed own file holding `x`: it passes the hash check, and whisper then rejects it.
    fn own_x(back: &mut Back) {
        use sha2::{Digest, Sha256};
        let own = format!("custom-{}", Sha256::digest(b"x").iter().map(|b| format!("{b:02x}")).collect::<String>());
        std::fs::write(speech_models::path(&back.dirs, &own).unwrap(), b"x").unwrap();
        back.select(&own);
    }

    #[test]
    fn a_model_that_does_not_fit_in_memory_never_reaches_whisper() {
        let tmp = tempfile::tempdir().unwrap();
        // The hash is checked at every job, before the memory: an altered file says so.
        for (free, altered, want) in [(Some(0), false, SttError::Memory), (Some(u64::MAX), false, SttError::ModelInvalid), (Some(0), true, SttError::ModelInvalid)] {
            let mut back = Back::new(AppDirs { config: tmp.path().join("c"), data: tmp.path().join("d"), cache: tmp.path().join("k") });
            back.memory = if free == Some(0) { || Some(0) } else { || Some(u64::MAX) };
            own_x(&mut back);
            if altered { std::fs::write(speech_models::path(&back.dirs, &back.selected).unwrap(), b"y").unwrap(); }
            back.exec(Order::Transcribe { job: 1, pcm: pcm(), lang: Lang::Auto, cancel: Arc::new(AtomicBool::new(false)) });
            let start = std::time::Instant::now();
            let mut got = None;
            while got.is_none() && start.elapsed() < std::time::Duration::from_secs(10) {
                got = back.poll().into_iter().find_map(|u| if let Update::Event(TranscribeEvent::Failed { error, .. }) = u { Some(error) } else { None });
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(got, Some(want));
        }
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "windows", target_os = "macos"))]
    #[test]
    fn the_product_reads_the_memory_of_this_device() {
        let back = Back::new(AppDirs { config: "c".into(), data: "d".into(), cache: "k".into() });
        assert!((back.memory)().is_some());
    }

    #[test]
    fn a_failed_own_model_or_full_memory_says_why_and_the_line_stays() {
        let own = format!("custom-{}", "1".repeat(64));
        for (model, error, invalid) in [
            (own.as_str(), SttError::ModelInvalid, true), (speech_models::DEFAULT, SttError::ModelInvalid, false), (own.as_str(), SttError::Memory, false),
        ] {
            let (mut run, mut view, mut cache) = rig(true);
            run.use_model(&mut view, model);
            run.set_checked(&mut view, &mut cache, NEEDS, true);
            let note = id("$a");
            let job = running(&mut run, &mut view, &mut cache, &note);
            run.on_event(&mut view, &mut cache, TranscribeEvent::Failed { id: job, error });
            // What `speech_settings` does right after: the run asks for the default in place of a rejected own file.
            if run.take_switch() == Some(None) { run.use_model(&mut view, speech_models::DEFAULT); }
            let row = view.rows.get(&note);
            match error {
                SttError::Memory => assert!(matches!(row, Some(Row::Failed(Error::Memory))) && run.model() == Model::Installed && run.selected == own),
                _ if invalid => assert!(matches!(row, Some(Row::Failed(Error::InvalidModel)))),
                _ => assert!(matches!(row, Some(Row::Failed(Error::Invalid)))),
            }
        }
    }

    fn id(event: &str) -> ScopedTimelineId {
        ScopedTimelineId { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!room") }, id: TimelineId::Server(EventId::new(event)) }
    }
    fn event(id: &ScopedTimelineId) -> EventId { match &id.id { TimelineId::Server(e) => e.clone(), TimelineId::Pending(_) => unreachable!() } }
    fn pcm() -> Pcm16k { Pcm16k(Zeroizing::new(vec![0.25; 32])) }
    fn done(job: u64, text: &str) -> TranscribeEvent {
        TranscribeEvent::Done { id: job, transcript: Transcript { text: Zeroizing::new(text.into()), lang: None, engine: EngineId::Apple } }
    }
    fn take(run: &mut Run) -> Vec<Order> { std::mem::take(&mut run.orders) }
    fn fetched(orders: &[Order]) -> Vec<ScopedTimelineId> { orders.iter().filter_map(|o| if let Order::Fetch(i) = o { Some(i.clone()) } else { None }).collect() }
    fn job_of(orders: &[Order]) -> u64 { orders.iter().find_map(|o| if let Order::Transcribe { job, .. } = o { Some(*job) } else { None }).expect("a job for the worker") }
    fn rig(installed: bool) -> (Run, View, TranscriptCache) {
        let (mut run, mut view, mut cache) = (Run::default(), View::default(), TranscriptCache::new(8, 10_000));
        run.set_checked(&mut view, &mut cache, NEEDS, installed);
        (run, view, cache)
    }
    /// A note asked for and its audio arrived: the job the worker got.
    fn running(run: &mut Run, view: &mut View, cache: &mut TranscriptCache, note: &ScopedTimelineId) -> u64 {
        run.press(view, cache, NEEDS, note.clone(), Press::Start);
        assert_eq!(fetched(&take(run)), [note.clone()]);
        run.on_audio(view, cache, &event(note), Ok(pcm()));
        job_of(&take(run))
    }

    #[test]
    fn the_settings_rows_count_the_pairs_on_disk_and_delete_only_their_own() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = AppDirs { config: tmp.path().join("c"), data: tmp.path().join("d"), cache: tmp.path().join("k") };
        let (mut row, ctx) = (Translation::new(dirs.clone()), eframe::egui::Context::default());
        let shown = |row: &mut Translation| row.rows(&ctx).into_iter().map(|r| (r.lang, r.state, r.have.iter().map(|m| m.id.trim_start_matches("opus-mt-")).collect::<Vec<_>>())).collect::<Vec<_>>();
        let absent = |lang| (lang, Model::Absent, vec![]);
        assert_eq!(shown(&mut row), ["it", "fr", "de", "es"].map(absent));
        let arrive = |pair: &str| std::fs::create_dir(models::path(&dirs, pair_model(pair).unwrap()).unwrap()).unwrap(); // as a download leaves it
        arrive("it-en");
        arrive("fr-en");
        arrive("en-fr");
        assert_eq!(shown(&mut row), [("it", Model::Absent, vec!["it-en"]), ("fr", Model::Installed, vec!["fr-en", "en-fr"]), absent("de"), absent("es")]);
        row.press("it", Press::Delete, &ctx);
        assert_eq!(shown(&mut row), [absent("it"), ("fr", Model::Installed, vec!["fr-en", "en-fr"]), absent("de"), absent("es")]);
    }

    /// The own-model registry is one for the process: a test that writes it runs in a process of its own,
    /// so no other test ever sees it change. `true` there, with `test` as its full name.
    pub(crate) fn alone(test: &str) -> bool {
        if std::env::var_os("GNOBBI_ALONE").is_some_and(|v| v == test) { return true; }
        let done = std::process::Command::new(std::env::current_exe().unwrap()).args([test, "--exact"]).env("GNOBBI_ALONE", test).output().unwrap();
        let out = String::from_utf8_lossy(&done.stdout);
        assert!(done.status.success() && out.contains("1 passed"), "{out}");
        false
    }
    pub(crate) fn own_dutch(id: Option<&str>) {
        transcribe::set_own_models(id.map(|id| ("nl-en".to_owned(), id.to_owned())).into_iter().collect());
    }

    #[test]
    fn a_cached_translation_belongs_to_the_model_that_made_it() {
        if !alone("speech_job::tests::a_cached_translation_belongs_to_the_model_that_made_it") { return; }
        own_dutch(Some("first"));
        let (mut run, mut view, mut cache) = rig(true);
        let note = id("$a");
        let job = running(&mut run, &mut view, &mut cache, &note);
        run.on_event(&mut view, &mut cache, TranscribeEvent::Done { id: job, transcript: Transcript { text: Zeroizing::new("hallo".into()), lang: Some("nl".into()), engine: EngineId::Apple } });
        // What «Translate» gets after a change of model: the job for the worker, or the text already there.
        let ask = |run: &mut Run, view: &mut View, cache: &mut TranscriptCache| {
            run.check_translation_models(view);
            run.press(view, cache, NEEDS, note.clone(), Press::Translate("en"));
            take(run).into_iter().find_map(|o| if let Order::Translate { job, .. } = o { Some(job) } else { None })
        };
        let answer = |run: &mut Run, view: &mut View, cache: &mut TranscriptCache, job, text: &str| {
            run.on_translation(view, cache, TranslationUpdate::Done { job, texts: vec![Zeroizing::new(text.into())] });
        };
        let shown = |view: &View| match view.translations.get(&note) { Some(Row::Result(t, _)) => t.to_string(), _ => String::new() };
        let job = ask(&mut run, &mut view, &mut cache).unwrap();
        answer(&mut run, &mut view, &mut cache, job, "one");
        assert_eq!(shown(&view), "one");
        own_dutch(Some("second"));
        let job = ask(&mut run, &mut view, &mut cache).expect("another model: asked again");
        answer(&mut run, &mut view, &mut cache, job, "two");
        assert_eq!(shown(&view), "two");
        own_dutch(Some("first"));
        assert!(ask(&mut run, &mut view, &mut cache).is_none(), "cached for that model");
        assert_eq!(shown(&view), "one");
        own_dutch(None);
        run.check_translation_models(&mut view);
        assert!(view.translations.is_empty(), "deleted: its translation leaves the screen");
    }

    /// Every pair of the catalogue belongs to exactly one row, so the rows' downloads cover them all and overlap nowhere.
    #[test]
    fn the_rows_split_the_catalogue() {
        let rows: Vec<_> = LANGS.iter().filter(|l| **l != "en").flat_map(|l| { assert_eq!(lang_models(l).count(), 2, "{l}"); lang_models(l) }).collect();
        assert_eq!(rows, translation_models().collect::<Vec<_>>());
    }

    #[test]
    fn a_translation_asks_for_its_models_is_cached_and_leaves_with_the_note() {
        let (mut run, mut view, mut cache) = rig(true);
        let note = id("$a");
        let job = running(&mut run, &mut view, &mut cache, &note);
        let heard = Transcript { text: Zeroizing::new("ciao".into()), lang: Some("it".into()), engine: EngineId::Apple };
        run.on_event(&mut view, &mut cache, TranscribeEvent::Done { id: job, transcript: heard });
        let ordered = |run: &mut Run| std::mem::take(&mut run.orders).into_iter().find_map(|o| match o {
            Order::Translate { job, texts, from, to, cancel } => Some((job, texts[0].to_string(), from, to, cancel)),
            _ => None,
        });
        let shown = |view: &View| view.translations.get(&note).cloned();
        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::Translate("fr"));
        let (job, text, from, to, _) = ordered(&mut run).expect("a job for the translator");
        assert!(text == "ciao" && from == Lang::Tag("it".into()) && to == Lang::Tag("fr".into()));
        assert!(matches!(shown(&view), Some(Row::Running(None))));

        run.on_translation(&mut view, &mut cache, TranslationUpdate::Missing { job, models: pair_models("it", "fr") });
        assert!(matches!(shown(&view), Some(Row::ConsentPair(m)) if m == pair_models("it", "fr")));
        assert!(run.orders.is_empty(), "nothing is downloaded before the consent");
        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::FetchTranslation);
        assert!(matches!(run.orders.pop(), Some(Order::FetchModels { .. })));
        run.on_translation(&mut view, &mut cache, TranslationUpdate::Progress { job, percent: 40 });
        assert!(matches!(shown(&view), Some(Row::Download(40))));
        run.on_translation(&mut view, &mut cache, TranslationUpdate::Fetched { job, outcome: Ok(()) });
        assert_eq!(ordered(&mut run).map(|o| o.0), Some(job));

        run.on_translation(&mut view, &mut cache, TranslationUpdate::Failed { job, error: SttError::Engine });
        assert!(matches!(shown(&view), Some(Row::Failed(Error::Translation))));
        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::Translate("fr"));
        let (job, ..) = ordered(&mut run).expect("retry");
        run.on_translation(&mut view, &mut cache, TranslationUpdate::Done { job, texts: vec![Zeroizing::new("salut".into())] });
        assert!(matches!(shown(&view), Some(Row::Result(t, _)) if t.as_str() == "salut"));
        assert!(matches!(view.rows.get(&note), Some(Row::Result(t, _)) if t.as_str() == "ciao"), "the transcript stays");

        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::HideTranslation);
        assert!(shown(&view).is_none());
        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::Translate("fr"));
        assert!(ordered(&mut run).is_none(), "cache hit");
        assert!(matches!(shown(&view), Some(Row::Result(t, _)) if t.as_str() == "salut"));

        // Another target is another entry; hiding the transcript cancels it and drops the late answer.
        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::HideTranslation);
        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::Translate("de"));
        let (job, _, _, _, cancel) = ordered(&mut run).expect("a new job");
        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::Hide);
        assert!(cancel.load(Ordering::Acquire));
        run.on_translation(&mut view, &mut cache, TranslationUpdate::Done { job, texts: vec![Zeroizing::new("hallo".into())] });
        assert!(shown(&view).is_none() && view.rows.get(&note).is_none());

        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::Start);
        assert!(matches!(view.rows.get(&note), Some(Row::Result(_, Some(l))) if l == "it"), "the cached transcript keeps its language");
        run.press(&mut view, &mut cache, NEEDS, note.clone(), Press::Translate("es"));
        let (.., cancel) = ordered(&mut run).expect("a job");
        run.forget(&mut view, 1, None, &[]);
        assert!(cancel.load(Ordering::Acquire) && view.translations.is_empty());
    }

    fn megabytes(models: &[&models::Model]) -> u64 { models.iter().map(|m| m.size).sum::<u64>() / 1_000_000 }

    #[test]
    fn the_french_consent_shows_the_catalogue_size() {
        let dir = std::env::temp_dir().join(format!("gnobbi-translate-french-{}", std::process::id()));
        let mut back = Back::new(AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") });
        for (job, from, to) in [(1, "fr", "en"), (2, "en", "fr")] {
            back.exec(Order::Translate { job, texts: vec![Zeroizing::new("salut".into())], from: Lang::Tag(from.into()), to: Lang::Tag(to.into()), cancel: Arc::new(AtomicBool::new(false)) });
            let got = back.poll().into_iter().find_map(|u| if let Update::Translation(TranslationUpdate::Missing { job: j, models }) = u { (j == job).then(|| megabytes(&models)) } else { None });
            let size = models::MODELS.iter().find(|m| m.id == format!("opus-mt-{from}-{to}")).unwrap().size;
            assert_eq!(got, Some(size / 1_000_000), "{from}>{to}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_indirect_pair_asks_once_for_the_missing_models_of_both_legs() {
        let dir = std::env::temp_dir().join(format!("gnobbi-translate-legs-{}", std::process::id()));
        let mut back = Back::new(AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") });
        let size = |pair: &str| pair_model(pair).unwrap().size;
        // Every `Missing` answered to one request: its size in MB.
        let mut asked = |job| {
            back.exec(Order::Translate { job, texts: vec![Zeroizing::new("ciao".into())], from: Lang::Tag("it".into()), to: Lang::Tag("fr".into()), cancel: Arc::new(AtomicBool::new(false)) });
            back.poll().into_iter().filter_map(|u| if let Update::Translation(TranslationUpdate::Missing { models, .. }) = u { Some(megabytes(&models)) } else { None }).collect::<Vec<_>>()
        };
        assert_eq!(asked(1), [(size("it-en") + size("en-fr")) / 1_000_000]);
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        std::fs::create_dir_all(models::path(&dirs, pair_model("it-en").unwrap()).unwrap()).unwrap();
        assert_eq!(asked(2), [size("en-fr") / 1_000_000]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_pair_that_is_not_on_disk_reports_its_size_without_a_worker() {
        let dir = std::env::temp_dir().join(format!("gnobbi-translate-missing-{}", std::process::id()));
        let mut back = Back::new(AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") });
        // The size asked for in the consent is the catalogue's, for each direction and through English.
        let size = |pair: &str| models::MODELS.iter().find(|m| m.id == format!("opus-mt-{pair}")).unwrap().size;
        for (job, from, to, pairs) in [(1, "it", "en", &["it-en"][..]), (2, "en", "it", &["en-it"]), (3, "it", "fr", &["it-en", "en-fr"])] {
            back.exec(Order::Translate { job, texts: vec![Zeroizing::new("ciao".into())], from: Lang::Tag(from.into()), to: Lang::Tag(to.into()), cancel: Arc::new(AtomicBool::new(false)) });
            let got = back.poll().into_iter().find_map(|u| if let Update::Translation(TranslationUpdate::Missing { job: j, models }) = u { (j == job).then(|| megabytes(&models)) } else { None });
            assert_eq!(got, Some(pairs.iter().map(|p| size(p)).sum::<u64>() / 1_000_000), "{from}>{to}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn spanish_offers_translate_and_asks_consent_for_the_catalogue_size() {
        let dir = std::env::temp_dir().join(format!("gnobbi-translate-es-{}", std::process::id()));
        let mut back = Back::new(AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") });
        for (job, from, to) in [(1, "es", "en"), (2, "en", "es")] {
            let shown = Row::Result(Arc::new(Zeroizing::new("x".to_owned())), Some(from.into()));
            assert!(crate::transcription::translation_menu(true, to, Some(&shown), None).is_some(), "{from}-{to}");
            back.exec(Order::Translate { job, texts: vec![Zeroizing::new("x".into())], from: Lang::Tag(from.into()), to: Lang::Tag(to.into()), cancel: Arc::new(AtomicBool::new(false)) });
            let got = back.poll().into_iter().find_map(|u| if let Update::Translation(TranslationUpdate::Missing { models, .. }) = u { Some(megabytes(&models)) } else { None });
            let model = models::MODELS.iter().find(|m| m.id == format!("opus-mt-{from}-{to}")).expect("in the catalogue");
            assert_eq!(got, Some(model.size / 1_000_000));
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unsupported_shows_and_starts_nothing() {
        let (mut run, mut view, mut cache) = rig(true);
        run.press(&mut view, &mut cache, Availability::Unsupported, id("$a"), Press::Start);
        assert!(view.rows.is_empty() && run.orders.is_empty());
    }

    #[test]
    fn the_german_consent_shows_the_catalogue_size() {
        let dir = std::env::temp_dir().join(format!("gnobbi-translate-german-{}", std::process::id()));
        let mut back = Back::new(AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") });
        for (job, from, to) in [(1, "de", "en"), (2, "en", "de")] {
            back.exec(Order::Translate { job, texts: vec![Zeroizing::new("hallo".into())], from: Lang::Tag(from.into()), to: Lang::Tag(to.into()), cancel: Arc::new(AtomicBool::new(false)) });
            let got = back.poll().into_iter().find_map(|u| if let Update::Translation(TranslationUpdate::Missing { job: j, models }) = u { (j == job).then(|| megabytes(&models)) } else { None });
            let size = models::MODELS.iter().find(|m| m.id == format!("opus-mt-{from}-{to}")).unwrap().size;
            assert_eq!(got, Some(size / 1_000_000), "{from}>{to}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn download_waits_for_consent_then_starts_the_job_by_itself() {
        let (mut run, mut view, mut cache) = rig(false);
        let a = id("$a");
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        assert!(matches!(view.rows.get(&a), Some(Row::Consent(_))));
        assert!(run.orders.is_empty(), "no download before the tap");
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Download);
        assert!(matches!(take(&mut run)[..], [Order::Download(_)]));
        run.on_download_progress(&mut view, 40);
        assert!(matches!(view.rows.get(&a), Some(Row::Download(40))) && run.model() == Model::Download(40));
        run.on_download(&mut view, &mut cache, NEEDS, Ok(()));
        assert!(matches!(view.rows.get(&a), Some(Row::Running(None))) && run.model() == Model::Installed);
        assert_eq!(fetched(&take(&mut run)), [a]);
    }

    #[test]
    fn cancelling_the_only_waiting_row_stops_the_download() {
        let (mut run, mut view, mut cache) = rig(false);
        let a = id("$a");
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Download);
        take(&mut run);
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Cancel);
        assert!(view.rows.get(&a).is_none() && run.model() == Model::Absent);
        assert!(matches!(take(&mut run)[..], [Order::CancelDownload]));
    }

    #[test]
    fn a_failed_download_says_why_and_never_retries_by_itself() {
        let (mut run, mut view, mut cache) = rig(false);
        let a = id("$a");
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Download);
        take(&mut run);
        run.on_download(&mut view, &mut cache, NEEDS, Err("Hash".into()));
        assert!(matches!(view.rows.get(&a), Some(Row::Failed(Error::Invalid))) && run.model() == Model::Absent);
        assert!(run.orders.is_empty());
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        assert!(matches!(view.rows.get(&a), Some(Row::Consent(_))), "retry asks for consent again");
    }

    #[test]
    fn a_system_asset_needs_consent_even_with_the_model_flag_set() {
        let (mut run, mut view, mut cache) = rig(true);
        let a = id("$a");
        run.press(&mut view, &mut cache, Availability::NeedsSystemAsset, a.clone(), Press::Start);
        assert!(matches!(view.rows.get(&a), Some(Row::Consent(_))));
        run.press(&mut view, &mut cache, Availability::NeedsSystemAsset, a.clone(), Press::Download);
        run.on_download(&mut view, &mut cache, Availability::Ready, Ok(()));
        assert_eq!(fetched(&take(&mut run)), [a]);
    }

    #[test]
    fn a_job_shows_progress_then_the_text_and_hide_then_show_reuses_the_cache() {
        let (mut run, mut view, mut cache) = rig(true);
        let a = id("$a");
        let job = running(&mut run, &mut view, &mut cache, &a);
        run.on_event(&mut view, &mut cache, TranscribeEvent::Progress { id: job, fraction: 0.5 });
        assert!(matches!(view.rows.get(&a), Some(Row::Running(Some(50)))));
        run.on_event(&mut view, &mut cache, done(job, "ciao mondo"));
        assert!(matches!(view.rows.get(&a), Some(Row::Result(t, _)) if t.as_str() == "ciao mondo"));
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Hide);
        assert!(view.rows.get(&a).is_none());
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        assert!(matches!(view.rows.get(&a), Some(Row::Result(t, _)) if t.as_str() == "ciao mondo"));
        assert!(run.orders.is_empty(), "a cache hit needs no fetch and no job");
    }

    #[test]
    fn the_same_audio_under_another_language_is_a_miss() {
        let (mut run, mut view, mut cache) = rig(true);
        let a = id("$a");
        let job = running(&mut run, &mut view, &mut cache, &a);
        run.on_event(&mut view, &mut cache, done(job, "ciao"));
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Hide);
        run.set_language(Some("en"));
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        assert_eq!(fetched(&take(&mut run)), [a]);
    }

    #[test]
    fn each_failure_has_its_row_and_retry_starts_again() {
        for (error, check) in [
            (SttError::NoSpeech, (|r: &Row| matches!(r, Row::Empty)) as fn(&Row) -> bool),
            (SttError::TooLong, |r| matches!(r, Row::Failed(Error::TooLong))),
            (SttError::Unsupported, |r| matches!(r, Row::Failed(Error::Language))),
            (SttError::Cpu, |r| matches!(r, Row::Failed(Error::Cpu))),
            (SttError::ModelInvalid, |r| matches!(r, Row::Failed(Error::Invalid))),
            (SttError::Decode, |r| matches!(r, Row::Failed(Error::Failed))),
            (SttError::Engine, |r| matches!(r, Row::Failed(Error::Failed))),
            (SttError::NoModel, |r| matches!(r, Row::Consent(_))),
        ] {
            let (mut run, mut view, mut cache) = rig(true);
            let a = id("$a");
            let job = running(&mut run, &mut view, &mut cache, &a);
            run.on_event(&mut view, &mut cache, TranscribeEvent::Failed { id: job, error });
            assert!(check(view.rows.get(&a).unwrap()), "{error:?}");
            if matches!(error, SttError::NoModel | SttError::ModelInvalid) { assert_eq!(run.model(), Model::Absent); continue; }
            run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
            assert_eq!(fetched(&take(&mut run)), [a], "{error:?}");
        }
    }

    #[test]
    fn a_fetch_error_fails_the_row_and_frees_the_worker_for_the_next_note() {
        let (mut run, mut view, mut cache) = rig(true);
        let (a, b) = (id("$a"), id("$b"));
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        run.press(&mut view, &mut cache, NEEDS, b.clone(), Press::Start);
        assert_eq!(fetched(&take(&mut run)), [a.clone()]);
        assert!(matches!(view.rows.get(&b), Some(Row::Queued)));
        run.on_audio(&mut view, &mut cache, &event(&a), Err(SttError::Engine));
        assert!(matches!(view.rows.get(&a), Some(Row::Failed(Error::Failed))));
        assert_eq!(fetched(&take(&mut run)), [b]);
    }

    #[test]
    fn the_queue_is_bounded_and_runs_one_job_at_a_time_in_order() {
        let (mut run, mut view, mut cache) = rig(true);
        let notes: Vec<_> = (0..QUEUE + 2).map(|i| id(&format!("$n{i}"))).collect();
        for n in &notes { run.press(&mut view, &mut cache, NEEDS, n.clone(), Press::Start); }
        assert_eq!(fetched(&take(&mut run)), [notes[0].clone()], "only the first one is fetched");
        assert!(matches!(view.rows.get(&notes[QUEUE + 1]), Some(Row::Failed(Error::Failed))));
        assert!(notes[1..=QUEUE].iter().all(|n| matches!(view.rows.get(n), Some(Row::Queued))));
        run.on_audio(&mut view, &mut cache, &event(&notes[0]), Ok(pcm()));
        let job = job_of(&take(&mut run));
        run.on_event(&mut view, &mut cache, done(job, "uno"));
        assert_eq!(fetched(&take(&mut run)), [notes[1].clone()]);
    }

    #[test]
    fn cancelling_a_queued_row_removes_it_and_cancelling_the_running_one_drops_its_answer() {
        let (mut run, mut view, mut cache) = rig(true);
        let (a, b) = (id("$a"), id("$b"));
        let job = running(&mut run, &mut view, &mut cache, &a);
        run.press(&mut view, &mut cache, NEEDS, b.clone(), Press::Start);
        run.press(&mut view, &mut cache, NEEDS, b.clone(), Press::Cancel);
        assert!(view.rows.get(&b).is_none());
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Cancel);
        assert!(view.rows.get(&a).is_none());
        run.on_event(&mut view, &mut cache, done(job, "late"));
        assert!(view.rows.get(&a).is_none(), "the cancelled answer never comes back");
        assert!(cache.get(&key(&a, digest(&pcm()), &run.engine, &Lang::Auto).unwrap()).is_none());
    }

    #[test]
    fn cancelling_while_fetching_stops_the_fetch_at_once() {
        let (mut run, mut view, mut cache) = rig(true);
        let a = id("$a");
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        take(&mut run);
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Cancel);
        assert!(matches!(take(&mut run)[..], [Order::CancelFetch]));
        run.on_audio(&mut view, &mut cache, &event(&a), Ok(pcm()));
        assert!(run.orders.is_empty() && view.rows.is_empty());
    }

    #[test]
    fn a_redaction_while_the_job_runs_discards_view_and_cache() {
        let (mut run, mut view, mut cache) = rig(true);
        let (a, other) = (id("$a"), id("$other"));
        run.press(&mut view, &mut cache, NEEDS, other.clone(), Press::Start);
        take(&mut run);
        let job_other = { run.on_audio(&mut view, &mut cache, &event(&other), Ok(pcm())); job_of(&take(&mut run)) };
        run.on_event(&mut view, &mut cache, done(job_other, "keep"));
        let job = running(&mut run, &mut view, &mut cache, &a);
        cache.invalidate(1, "!room", "$a");
        run.forget(&mut view, 1, Some("!room"), &["$a".to_owned()]);
        run.on_event(&mut view, &mut cache, done(job, "secret"));
        assert!(view.rows.get(&a).is_none(), "a late answer for a redacted note is not shown");
        assert!(matches!(view.rows.get(&other), Some(Row::Result(..))), "other notes stay");
        assert!(cache.get(&key(&a, digest(&pcm()), &run.engine, &Lang::Auto).unwrap()).is_none());
    }

    #[test]
    fn a_stale_cache_generation_alone_hides_the_result() {
        let (mut run, mut view, mut cache) = rig(true);
        let a = id("$a");
        let job = running(&mut run, &mut view, &mut cache, &a);
        cache.invalidate(1, "!room", "$elsewhere");
        run.on_event(&mut view, &mut cache, done(job, "late"));
        assert!(view.rows.get(&a).is_none());
    }

    #[test]
    fn logout_or_account_change_leaves_nothing_in_view_or_in_flight() {
        let (mut run, mut view, mut cache) = rig(true);
        let (a, b) = (id("$a"), id("$b"));
        let job = running(&mut run, &mut view, &mut cache, &a);
        run.press(&mut view, &mut cache, NEEDS, b.clone(), Press::Start);
        cache.clear();
        run.reset(&mut view);
        assert!(view.rows.is_empty());
        run.on_event(&mut view, &mut cache, done(job, "late"));
        assert!(view.rows.is_empty() && run.orders.is_empty(), "the queue is gone too");
        let (c, d) = (id("$c"), id("$d"));
        run.press(&mut view, &mut cache, NEEDS, c.clone(), Press::Start);
        assert_eq!(fetched(&take(&mut run)), [c.clone()], "the next session works");
        run.press(&mut view, &mut cache, NEEDS, d, Press::Cancel);
    }

    #[test]
    fn deleting_the_model_waits_for_the_running_job() {
        let (mut run, mut view, mut cache) = rig(true);
        let (a, b) = (id("$a"), id("$b"));
        let job = running(&mut run, &mut view, &mut cache, &a);
        run.press(&mut view, &mut cache, NEEDS, b.clone(), Press::Start);
        run.settings(&mut view, Press::Delete);
        assert!(run.orders.is_empty(), "the file stays while the worker may read it");
        assert!(view.rows.get(&a).is_none() && view.rows.get(&b).is_none());
        run.on_event(&mut view, &mut cache, TranscribeEvent::Failed { id: job, error: SttError::Cancelled });
        assert!(matches!(take(&mut run)[..], [Order::DeleteModel(_)]) && run.model() == Model::Absent);
        let c = id("$c");
        run.press(&mut view, &mut cache, NEEDS, c.clone(), Press::Start);
        assert!(matches!(view.rows.get(&c), Some(Row::Consent(_))), "after the delete it asks again");
    }

    #[test]
    fn deleting_an_idle_model_is_immediate_and_download_runs_from_the_settings() {
        let (mut run, mut view, _cache) = rig(true);
        run.settings(&mut view, Press::Delete);
        assert!(matches!(take(&mut run)[..], [Order::DeleteModel(_)]) && run.model() == Model::Absent);
        run.settings(&mut view, Press::Download);
        assert!(matches!(take(&mut run)[..], [Order::Download(_)]) && run.model() == Model::Download(0));
        run.settings(&mut view, Press::Cancel);
        assert!(matches!(take(&mut run)[..], [Order::CancelDownload]) && run.model() == Model::Absent);
    }

    #[test]
    fn a_request_before_the_model_check_waits_for_it() {
        let (mut run, mut view, mut cache) = (Run::default(), View::default(), TranscriptCache::new(8, 10_000));
        let a = id("$a");
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        assert!(matches!(view.rows.get(&a), Some(Row::Queued)) && run.orders.is_empty());
        run.set_checked(&mut view, &mut cache, NEEDS, true);
        assert_eq!(fetched(&take(&mut run)), [a]);
    }

    #[test]
    fn a_pending_local_echo_is_not_transcribed() {
        let (mut run, mut view, mut cache) = rig(true);
        let pending = ScopedTimelineId { id: TimelineId::Pending(matrix_domain::TransactionId::new("t")), ..id("$a") };
        run.press(&mut view, &mut cache, NEEDS, pending, Press::Start);
        assert!(view.rows.is_empty() && run.orders.is_empty());
    }

    #[test]
    fn the_real_worker_answers_through_back_and_a_missing_model_is_not_a_crash() {
        let dir = std::env::temp_dir().join(format!("gnobbi-speech-back-{}", std::process::id()));
        let mut back = Back::new(AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") });
        back.exec(Order::Transcribe { job: 7, pcm: pcm(), lang: Lang::Auto, cancel: Arc::new(AtomicBool::new(false)) });
        let start = std::time::Instant::now();
        let mut got = None;
        while got.is_none() && start.elapsed() < std::time::Duration::from_secs(10) {
            got = back.poll().into_iter().find_map(|u| if let Update::Event(e) = u { Some(e) } else { None });
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(got, Some(TranscribeEvent::Failed { id: 7, error: SttError::NoModel })));
    }

    #[test]
    fn a_model_altered_after_install_fails_the_job_as_invalid() {
        let dir = std::env::temp_dir().join(format!("gnobbi-speech-bad-{}", std::process::id()));
        let mut back = Back::new(AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") });
        let file = models::path(&back.dirs, speech_models::model(speech_models::DEFAULT)).unwrap();
        std::fs::write(&file, b"not the catalogued model").unwrap();
        back.exec(Order::Transcribe { job: 9, pcm: pcm(), lang: Lang::Auto, cancel: Arc::new(AtomicBool::new(false)) });
        let start = std::time::Instant::now();
        let mut got = None;
        while got.is_none() && start.elapsed() < std::time::Duration::from_secs(10) {
            got = back.poll().into_iter().find_map(|u| if let Update::Event(e) = u { Some(e) } else { None });
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(matches!(got, Some(TranscribeEvent::Failed { id: 9, error: SttError::ModelInvalid })));
    }

    #[test]
    fn deleting_the_model_removes_only_the_model_file() {
        let dir = std::env::temp_dir().join(format!("gnobbi-speech-del-{}", std::process::id()));
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let file = models::path(&dirs, speech_models::model(speech_models::DEFAULT)).unwrap();
        let neighbour = file.with_file_name("keep.txt");
        std::fs::write(&file, b"x").unwrap();
        std::fs::write(&neighbour, b"y").unwrap();
        Back::new(dirs).exec(Order::DeleteModel(speech_models::DEFAULT.into()));
        let (gone, kept) = (!file.exists(), neighbour.exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(gone && kept);
    }

    #[test]
    fn download_errors_are_told_apart() {
        assert!(download_error("Cancelled").is_none() && download_error("cancelled").is_none());
        assert!(matches!(download_error("Hash"), Some(Error::Invalid)) && matches!(download_error("wrong content length"), Some(Error::Invalid)));
        assert!(matches!(download_error("Io(Os { kind: StorageFull })"), Some(Error::Storage)));
        assert!(matches!(download_error("error sending request"), Some(Error::Network)));
    }

    fn dead<T>() -> mpsc::Receiver<T> { mpsc::channel().1 }

    #[test]
    fn an_import_whose_thread_died_is_an_error_not_in_progress_for_ever() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = AppDirs { config: tmp.path().join("c"), data: tmp.path().join("d"), cache: tmp.path().join("k") };
        let mut row = Translation::new(dirs.clone());
        row.import = Some(dead());
        row.poll(&eframe::egui::Context::default());
        assert!(!row.importing() && matches!(row.error(), Some(Error::InvalidModel)));
        let mut back = Back::new(dirs);
        back.import = Some(dead());
        assert!(matches!(back.poll().as_slice(), [Update::Imported(Err(speech_models::Refused::Invalid))]));
        assert!(back.import.is_none());
    }

    #[test]
    fn the_own_models_are_read_from_disk_only_after_a_change() {
        if !alone("speech_job::tests::the_own_models_are_read_from_disk_only_after_a_change") { return; }
        let tmp = tempfile::tempdir().unwrap();
        let dirs = AppDirs { config: tmp.path().join("c"), data: tmp.path().join("d"), cache: tmp.path().join("k") };
        let mut row = Translation::new(dirs.clone());
        assert!(row.own().is_empty());
        let models = dirs.models().unwrap().with_file_name("translation");
        std::fs::create_dir_all(models.join(format!("custom-en-nl-{}", "a".repeat(64)))).unwrap();
        assert!(row.own().is_empty(), "not looked at again each frame");
        translation_models::refresh(&dirs);
        assert_eq!(row.own(), [("en-nl".to_owned(), 0)]);
    }
}
