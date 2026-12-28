//! Runs the transcription controls. `Run` is a plain state machine (rows, queue, cache) that emits `Order`s;
//! `Back` carries out the ones that are not the engine's media lane: the worker thread, the model download,
//! the model removal. Nothing but the model is ever written to disk; text and audio live in `Zeroizing` memory.
use crate::transcription::{Error, Model, Press, Row, View};
use matrix_desktop::{AppDirs, models, transcript_cache::{Generation, Key, TranscriptCache}};
use matrix_domain::{EventId, ScopedTimelineId, TimelineId};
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
    DeleteModel,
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
    /// The model file has been checked (size and hash); until then a request waits instead of asking for a download.
    checked: bool,
    unchecked: Vec<ScopedTimelineId>,
    queue: VecDeque<ScopedTimelineId>,
    active: Option<Active>,
    /// Rows that asked for the download and start when it ends.
    waiting: Vec<ScopedTimelineId>,
    /// Hash of each note's audio, so «hide» then «show» is a cache hit with no fetch.
    hashes: HashMap<ScopedTimelineId, [u8; 32]>,
    delete_after: bool,
    /// The download was asked from the settings: a row cancelling does not stop it.
    settings_download: bool,
    next_job: u64,
}

impl Default for Run {
    fn default() -> Self {
        Self { orders: Vec::new(), lang: Lang::Auto, engine: transcribe::engine_id(), model: Model::Absent, checked: false, unchecked: Vec::new(), queue: VecDeque::new(), active: None, waiting: Vec::new(), hashes: HashMap::new(), delete_after: false, settings_download: false, next_job: 0 }
    }
}

fn key(id: &ScopedTimelineId, hash: [u8; 32], engine: &EngineId, lang: &Lang) -> Option<Key> {
    let TimelineId::Server(event) = &id.id else { return None };
    Some(Key { account: id.scope.account_id.as_u64(), room: id.scope.room_id.as_str().to_owned(), event: event.as_str().to_owned(), media_hash: hash, engine: engine.clone(), lang: lang.clone(), target: None })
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

fn result(text: &Zeroizing<String>) -> Row { Row::Result(Arc::new(Zeroizing::new(text.to_string()))) }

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

    pub fn set_language(&mut self, code: Option<&'static str>) {
        self.lang = code.map_or(Lang::Auto, |c| Lang::Tag(c.to_owned()));
    }

    /// The answer of the check of the model file; requests that waited for it go on.
    pub fn set_checked(&mut self, view: &mut View, cache: &mut TranscriptCache, avail: Availability, installed: bool) {
        self.checked = true;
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
            Press::Hide => { rows(view).remove(&id); }
            Press::Delete => {}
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
        if matches!(rows(view).get(&id), Some(Row::Consent | Row::Download(_) | Row::Queued | Row::Running(_) | Row::Result(_))) { return; }
        if let Some(hash) = self.hashes.get(&id).copied()
            && let Some(key) = key(&id, hash, &self.engine, &self.lang)
            && let Some(hit) = cache.get(&key)
        {
            rows(view).insert(id, result(&hit.text));
            return;
        }
        if !self.checked { rows(view).insert(id.clone(), Row::Queued); self.unchecked.push(id); return; }
        let consent = match avail { Availability::NeedsModel { .. } => self.model != Model::Installed, Availability::NeedsSystemAsset => true, _ => false };
        if consent { rows(view).insert(id, Row::Consent); return; }
        if self.queue.len() >= QUEUE { rows(view).insert(id, Row::Failed(Error::Failed)); return; }
        rows(view).insert(id.clone(), Row::Queued);
        self.queue.push_back(id);
        self.advance(view, cache);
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
        if std::mem::take(&mut self.delete_after) { self.orders.push(Order::DeleteModel); self.model = Model::Absent; }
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
        if running { self.delete_after = true; } else { self.orders.push(Order::DeleteModel); self.model = Model::Absent; }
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
            rows(view).insert(id, result(&hit.text));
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
                    if cache.put_if_current(a.generation, key, copy) { rows(view).insert(a.id, result(&transcript.text)); } else { rows(view).remove(&a.id); }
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
                SttError::NoModel => Some(Row::Consent),
                SttError::ModelInvalid => Some(Row::Failed(Error::Invalid)),
                SttError::Decode | SttError::Engine => Some(Row::Failed(Error::Failed)),
            };
            if matches!(error, SttError::NoModel | SttError::ModelInvalid) { self.model = Model::Absent; }
            match row { Some(r) => rows(view).insert(a.id.clone(), r), None => rows(view).remove(&a.id) };
        }
        self.finish(view, cache);
    }

    /// A redaction, a gap or a removal reached the cache: what it covered leaves the view and no late answer comes back.
    pub fn forget(&mut self, view: &mut View, account: u64, room: Option<&str>, events: &[String]) {
        let hit = |id: &ScopedTimelineId| id.scope.account_id.as_u64() == account
            && room.is_none_or(|r| id.scope.room_id.as_str() == r)
            && (events.is_empty() || matches!(&id.id, TimelineId::Server(e) if events.iter().any(|x| x == e.as_str())));
        rows(view).retain(|id, _| !hit(id));
        self.queue.retain(|id| !hit(id));
        self.unchecked.retain(|id| !hit(id));
        self.waiting.retain(|id| !hit(id));
        self.hashes.retain(|id, _| !hit(id));
        if self.active.as_ref().is_some_and(|a| hit(&a.id)) { self.cancel_active(); }
    }

    /// Logout, account change, session replaced: nothing of the account stays in view or in flight.
    pub fn reset(&mut self, view: &mut View) {
        rows(view).clear();
        (self.queue, self.unchecked, self.waiting) = Default::default();
        self.hashes.clear();
        self.cancel_active();
        // A job in the worker finishes into the void: `cancel` is set, so its answer is dropped.
    }
}

fn rows(view: &mut View) -> &mut HashMap<ScopedTimelineId, Row> { Arc::make_mut(&mut view.rows) }

/// The parts of the work that are not the engine's media lane.
pub struct Back {
    dirs: AppDirs,
    ctx: Option<eframe::egui::Context>,
    worker: Option<(Box<dyn Fn(TranscribeCommand) -> bool>, mpsc::Receiver<TranscribeEvent>)>,
    pending: Vec<TranscribeEvent>,
    download: Option<(Arc<AtomicBool>, Arc<AtomicU8>, mpsc::Receiver<Result<(), String>>)>,
    check: Option<mpsc::Receiver<bool>>,
    checking: bool,
}

pub enum Update { Checked(bool), Progress(u8), Downloaded(Result<(), String>), Event(TranscribeEvent) }

impl Back {
    pub fn new(dirs: AppDirs) -> Self {
        Self { dirs, ctx: None, worker: None, pending: Vec::new(), download: None, check: None, checking: false }
    }

    pub fn set_ctx(&mut self, ctx: &eframe::egui::Context) {
        if self.ctx.is_none() { self.ctx = Some(ctx.clone()); }
    }

    /// Hashes the installed model once, off the UI thread.
    pub fn check_model(&mut self) {
        if std::mem::replace(&mut self.checking, true) { return; }
        let (dirs, ctx, (tx, rx)) = (self.dirs.clone(), self.ctx.clone(), mpsc::channel());
        self.check = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(models::open(&dirs, &models::MODELS[0]).is_ok());
            if let Some(ctx) = ctx { ctx.request_repaint(); }
        });
    }

    pub fn exec(&mut self, order: Order) {
        match order {
            Order::Transcribe { job, pcm, lang, cancel } => {
                let model = models::path(&self.dirs, &models::MODELS[0]).unwrap_or_default();
                let (dirs, path) = (self.dirs.clone(), model.clone());
                // Size and hash at every job (the worker runs this on its own thread): the file may have changed since the first check.
                let verify = Arc::new(move || if !path.is_file() { Err(SttError::NoModel) } else { models::open(&dirs, &models::MODELS[0]).map(drop).map_err(|_| SttError::ModelInvalid) });
                let sent = self.worker().is_some_and(|send| send(TranscribeCommand { id: job, pcm, lang, model, verify, cancel }));
                if !sent { self.pending.push(TranscribeEvent::Failed { id: job, error: SttError::Engine }); }
            }
            Order::Download(lang) => self.begin_download(lang),
            Order::CancelDownload => if let Some((cancel, ..)) = &self.download { cancel.store(true, Ordering::Release); },
            Order::DeleteModel => {
                if let Ok(path) = models::path(&self.dirs, &models::MODELS[0]) { let _ = std::fs::remove_file(path); }
            }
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

    fn begin_download(&mut self, lang: Lang) {
        if self.download.is_some() { return; }
        let (cancel, percent, (tx, rx)) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU8::new(0)), mpsc::channel());
        self.download = Some((cancel.clone(), percent.clone(), rx));
        let (dirs, ctx) = (self.dirs.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let outcome = download(&dirs, &lang, &cancel, &percent);
            let _ = tx.send(outcome);
            if let Some(ctx) = ctx { ctx.request_repaint(); }
        });
    }

    pub fn poll(&mut self) -> Vec<Update> {
        let mut out: Vec<Update> = self.pending.drain(..).map(Update::Event).collect();
        if let Some(Ok(installed)) = self.check.as_ref().map(|r| r.try_recv()) { self.check = None; out.push(Update::Checked(installed)); }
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
        out
    }
}

fn download(dirs: &AppDirs, lang: &Lang, cancel: &AtomicBool, percent: &AtomicU8) -> Result<(), String> {
    #[cfg(all(feature = "stt-apple", target_vendor = "apple"))]
    if transcribe::backend() == transcribe::Backend::Apple {
        return matrix_engine::transcribe_apple::install_asset(lang, cancel, |f| percent.store((f * 100.) as u8, Ordering::Relaxed)).map_err(|e| format!("{e:?}"));
    }
    let _ = lang;
    let model = &models::MODELS[0];
    models::download(dirs, model, cancel, &mut |bytes| percent.store((bytes.saturating_mul(100) / model.size).min(100) as u8, Ordering::Relaxed))
}

fn translation_models() -> impl Iterator<Item = &'static models::Model> {
    models::MODELS.iter().filter(|m| matches!(m.kind, models::Kind::Translation { .. }))
}

/// What the translation row downloads: every language pair.
pub fn translation_bytes() -> u64 { translation_models().map(|m| m.size).sum() }

/// The translation row of the settings: all pairs are checked, downloaded and removed together.
pub struct Translation {
    dirs: AppDirs,
    state: Model,
    checked: bool,
    check: Option<mpsc::Receiver<bool>>,
    download: Option<(Arc<AtomicBool>, Arc<AtomicU8>, mpsc::Receiver<bool>)>,
}

impl Translation {
    pub fn new(dirs: AppDirs) -> Self { Self { dirs, state: Model::Absent, checked: false, check: None, download: None } }

    /// One frame of the visible row: the first one starts the check of the files, then answers are collected.
    pub fn row(&mut self, ctx: &eframe::egui::Context) -> Model {
        if !std::mem::replace(&mut self.checked, true) {
            let (dirs, ctx, (tx, rx)) = (self.dirs.clone(), ctx.clone(), mpsc::channel());
            self.check = Some(rx);
            std::thread::spawn(move || {
                let _ = tx.send(translation_models().all(|m| models::open_dir(&dirs, m).is_ok()));
                ctx.request_repaint();
            });
        }
        if let Some(Ok(installed)) = self.check.as_ref().map(|r| r.try_recv()) {
            self.check = None;
            if installed { self.state = Model::Installed; }
        }
        if let Some((_, percent, rx)) = &self.download {
            match rx.try_recv() {
                Err(mpsc::TryRecvError::Empty) => {
                    if matches!(self.state, Model::Download(_)) { self.state = Model::Download(percent.load(Ordering::Relaxed)); }
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
                done => {
                    self.state = if done == Ok(true) { Model::Installed } else { Model::Absent };
                    self.download = None;
                }
            }
        }
        self.state
    }

    pub fn press(&mut self, press: Press, ctx: &eframe::egui::Context) {
        match press {
            Press::Download if self.download.is_none() => {
                let (cancel, percent, (tx, rx)) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU8::new(0)), mpsc::channel());
                self.download = Some((cancel.clone(), percent.clone(), rx));
                (self.state, self.check) = (Model::Download(0), None);
                let (dirs, ctx) = (self.dirs.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let (total, mut before) = (translation_bytes().max(1), 0);
                    let ok = translation_models().all(|model| {
                        let done = models::download(&dirs, model, &cancel, &mut |bytes| percent.store(((before + bytes).saturating_mul(100) / total).min(100) as u8, Ordering::Relaxed));
                        before += model.size;
                        done.is_ok()
                    });
                    let _ = tx.send(ok);
                    ctx.request_repaint();
                });
            }
            Press::Cancel => if let Some((cancel, ..)) = &self.download {
                cancel.store(true, Ordering::Release);
                self.state = Model::Absent;
            },
            Press::Delete => {
                self.check = None;
                for model in translation_models() {
                    if let Err(e) = models::delete(&self.dirs, model) { matrix_domain::qeprintln!("translation model removal: {e}"); }
                }
                self.state = Model::Absent;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::{AccountId, RoomId, RoomScope};

    const NEEDS: Availability = Availability::NeedsModel { id: "base-q5_1", bytes: 1 };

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
    fn unsupported_shows_and_starts_nothing() {
        let (mut run, mut view, mut cache) = rig(true);
        run.press(&mut view, &mut cache, Availability::Unsupported, id("$a"), Press::Start);
        assert!(view.rows.is_empty() && run.orders.is_empty());
    }

    #[test]
    fn download_waits_for_consent_then_starts_the_job_by_itself() {
        let (mut run, mut view, mut cache) = rig(false);
        let a = id("$a");
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        assert!(matches!(view.rows.get(&a), Some(Row::Consent)));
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
        assert!(matches!(view.rows.get(&a), Some(Row::Consent)), "retry asks for consent again");
    }

    #[test]
    fn a_system_asset_needs_consent_even_with_the_model_flag_set() {
        let (mut run, mut view, mut cache) = rig(true);
        let a = id("$a");
        run.press(&mut view, &mut cache, Availability::NeedsSystemAsset, a.clone(), Press::Start);
        assert!(matches!(view.rows.get(&a), Some(Row::Consent)));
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
        assert!(matches!(view.rows.get(&a), Some(Row::Result(t)) if t.as_str() == "ciao mondo"));
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Hide);
        assert!(view.rows.get(&a).is_none());
        run.press(&mut view, &mut cache, NEEDS, a.clone(), Press::Start);
        assert!(matches!(view.rows.get(&a), Some(Row::Result(t)) if t.as_str() == "ciao mondo"));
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
            (SttError::ModelInvalid, |r| matches!(r, Row::Failed(Error::Invalid))),
            (SttError::Decode, |r| matches!(r, Row::Failed(Error::Failed))),
            (SttError::Engine, |r| matches!(r, Row::Failed(Error::Failed))),
            (SttError::NoModel, |r| matches!(r, Row::Consent)),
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
        assert!(matches!(view.rows.get(&other), Some(Row::Result(_))), "other notes stay");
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
        assert!(matches!(take(&mut run)[..], [Order::DeleteModel]) && run.model() == Model::Absent);
        let c = id("$c");
        run.press(&mut view, &mut cache, NEEDS, c.clone(), Press::Start);
        assert!(matches!(view.rows.get(&c), Some(Row::Consent)), "after the delete it asks again");
    }

    #[test]
    fn deleting_an_idle_model_is_immediate_and_download_runs_from_the_settings() {
        let (mut run, mut view, _cache) = rig(true);
        run.settings(&mut view, Press::Delete);
        assert!(matches!(take(&mut run)[..], [Order::DeleteModel]) && run.model() == Model::Absent);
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
        let file = models::path(&back.dirs, &models::MODELS[0]).unwrap();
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
        let file = models::path(&dirs, &models::MODELS[0]).unwrap();
        let neighbour = file.with_file_name("keep.txt");
        std::fs::write(&file, b"x").unwrap();
        std::fs::write(&neighbour, b"y").unwrap();
        Back::new(dirs).exec(Order::DeleteModel);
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
}
