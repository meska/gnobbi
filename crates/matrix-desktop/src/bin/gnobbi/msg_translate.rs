//! Translation of chat messages and of the message being written, on the device. The text stays in memory:
//! nothing here formats, logs or writes it, and the event itself is never touched or sent again.
use eframe::egui;
use crate::speech_job::{Order, TranslationUpdate, download_error, missing_models};
use matrix_desktop::{AppDirs, DemoEvent};
use matrix_domain::{RoomScope, ScopedTimelineId, TimelineId};
use matrix_engine::{rich_text::{Style, StyleSpan}, transcribe::{self, Lang, SttError}, translate};
use std::{collections::{BTreeMap, BTreeSet, HashMap, VecDeque}, hash::{Hash, Hasher}, ops::Range, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use zeroize::Zeroizing;

pub mod bar;
mod top_bar;
#[cfg(test)]
mod wiring_tests;

/// Set on the job ids of messages: the voice notes count up from zero on the same worker.
pub const JOBS: u64 = 1 << 63;
/// Messages remembered; the oldest answered one leaves.
const KEEP: usize = 500;
/// Messages waiting for the worker; the oldest is dropped and asked again when seen.
const QUEUE: usize = 32;

/// The served language of `code`.
pub fn served(code: &str) -> Option<&'static str> {
    transcribe::served(code)
}

/// What can be translated: the words a person wrote, on a message the server has.
pub fn translatable(e: &DemoEvent) -> bool {
    !e.redacted && !e.utd && !e.status && e.poll.is_none() && e.location.is_none() && !e.text.trim().is_empty() && matches!(e.id.id, TimelineId::Server(_))
}

fn mark(e: &DemoEvent) -> u64 {
    let mut hash = std::hash::DefaultHasher::new();
    e.text.hash(&mut hash);
    hash.finish()
}

/// Mentions first, then code: the order `finish` splits the moved ranges back in.
fn keep(e: &DemoEvent) -> Vec<Range<usize>> {
    e.mentions.iter().map(|m| m.range.clone()).chain(e.styles.iter().filter(|s| s.style == Style::Code).map(|s| s.range.clone())).collect()
}

pub struct Done {
    text: Zeroizing<String>,
    mentions: Vec<matrix_engine::rich_text::MentionSpan>,
    styles: Vec<StyleSpan>,
}

#[derive(Clone)]
pub enum Status {
    /// Already in the target language, or nothing to tell apart: said only when asked for.
    Nothing,
    Waiting,
    /// The models are not on the device.
    Missing,
    Failed,
    Done(Arc<Done>),
}

#[derive(Clone)]
pub struct Entry {
    mark: u64,
    to: &'static str,
    status: Status,
    /// The user chose to see what was written.
    original: bool,
    asked: bool,
    from: Option<&'static str>,
    /// Left alone because its language is on the list of those not to translate.
    skipped: bool,
}

/// A message the timeline drew and nobody translated yet.
pub struct Wanted {
    event: DemoEvent,
    asked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Click { Toggle, Retry }

/// The line under a message.
#[derive(PartialEq, Eq, Debug)]
pub enum Line { ShowOriginal, ShowTranslation, Waiting, Failed, Nothing }

impl Line {
    pub fn label(&self) -> &'static str {
        use matrix_desktop::i18n::t;
        match self {
            Line::ShowOriginal => t("Show original"),
            Line::ShowTranslation => t("Show translation"),
            Line::Waiting => t("In progress"),
            Line::Failed => t("Translation failed"),
            Line::Nothing => t("Nothing to translate"),
        }
    }
}

/// What the timeline reads and writes in one frame.
#[derive(Default)]
pub struct Frame {
    rows: Arc<HashMap<ScopedTimelineId, Entry>>,
    /// Rooms with «Translate automatically» on.
    auto: Arc<BTreeSet<String>>,
    to: Option<&'static str>,
    /// «Translate into» by room, over `to`.
    into: Arc<BTreeMap<String, String>>,
    skip: Arc<BTreeSet<String>>,
    /// Rooms whose top bar the user put away.
    hidden: Arc<BTreeSet<String>>,
    pub wanted: Vec<Wanted>,
    pub click: Option<(DemoEvent, Click)>,
}

impl Frame {
    /// The same translations for another drawing of a row: nothing is asked or clicked through it.
    pub fn frame(&self) -> Frame {
        Frame { rows: self.rows.clone(), auto: self.auto.clone(), to: self.to, into: self.into.clone(), skip: self.skip.clone(), hidden: self.hidden.clone(), wanted: Vec::new(), click: None }
    }

    fn to_for(&self, room: &str) -> Option<&'static str> {
        self.into.get(room).and_then(|code| served(code)).or(self.to)
    }

    fn skips(&self, from: Option<&str>) -> bool {
        from.is_some_and(|from| self.skip.contains(from))
    }

    /// What holds now: asked for from the menu, or in a room that translates with the list unchanged for it.
    fn entry(&self, e: &DemoEvent) -> Option<&Entry> {
        let room = e.id.scope.room_id.as_str();
        let to = self.to_for(room)?;
        self.rows.get(&e.id).filter(|x| x.to == to && x.mark == mark(e) && !e.redacted && !e.utd
            && (x.asked || self.auto.contains(room) && x.skipped == self.skips(x.from)))
    }

    /// The message as it is drawn: a copy with the translation in place of the words, when there is one to show.
    pub fn shown(&self, e: &DemoEvent) -> Option<DemoEvent> {
        let entry = self.entry(e)?;
        let Status::Done(done) = &entry.status else { return None };
        if entry.original { return None; }
        let mut out = e.clone();
        out.text = done.text.to_string();
        out.mentions = done.mentions.clone();
        out.styles = done.styles.clone();
        Some(out)
    }

    pub fn line(&self, e: &DemoEvent) -> Option<Line> {
        let entry = self.entry(e)?;
        match &entry.status {
            Status::Done(_) => Some(if entry.original { Line::ShowTranslation } else { Line::ShowOriginal }),
            Status::Waiting if entry.asked => Some(Line::Waiting),
            Status::Failed => Some(Line::Failed),
            Status::Nothing if entry.asked => Some(Line::Nothing),
            _ => None,
        }
    }

    /// Called for each message on screen: in a room that translates, what others wrote is asked for once.
    pub fn seen(&mut self, e: &DemoEvent) {
        if self.to_for(e.id.scope.room_id.as_str()).is_some() && !e.outgoing && self.auto.contains(e.id.scope.room_id.as_str()) && translatable(e) && self.entry(e).is_none() {
            self.wanted.push(Wanted { event: e.clone(), asked: false });
        }
    }
}

/// The answer for the draft: what was translated and into what.
pub struct Draft {
    pub source: Zeroizing<String>,
    pub text: Zeroizing<String>,
}

/// The state of the draft's translation.
struct Writing {
    scope: RoomScope,
    status: Status,
}

struct Work {
    /// `None`: the message being written.
    id: Option<ScopedTimelineId>,
    scope: RoomScope,
    text: Zeroizing<String>,
    keep: Vec<Range<usize>>,
    /// `None` for the draft.
    event: Option<DemoEvent>,
    from: &'static str,
    to: &'static str,
}

struct Active {
    job: u64,
    cancel: Arc<AtomicBool>,
    work: Work,
    ranges: Vec<Range<usize>>,
}

struct Fetch { job: u64, percent: u8, cancel: Arc<AtomicBool>, models: Vec<&'static matrix_desktop::models::Model> }

/// The bar above the composer: the one place for the models and for the draft.
#[derive(PartialEq, Eq, Debug)]
pub enum Bar {
    /// The models the parked messages still need.
    Missing(Vec<&'static matrix_desktop::models::Model>),
    Download(u8),
    Waiting,
    Failed,
    Nothing,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press { Download, Cancel }

/// One row: the label and, at the far end, the X that cancels or closes; or the download button.
pub fn show_bar(ui: &mut egui::Ui, bar: &Bar, t: &matrix_desktop::DesignTokens) -> Option<Press> {
    use crate::list::rgb;
    use matrix_desktop::i18n::t as tr;
    let mut pressed = None;
    if let Bar::Missing(models) = bar {
        let what = crate::transcription::Download::Translation(models);
        let inset = crate::composer::trailing_inset(ui);
        ui.horizontal(|ui| ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            ui.add_space(inset);
            // The button, then its «i», in reading order.
            let size = egui::vec2(crate::transcription::offer_width(ui, &what).ceil().min(ui.available_width() - 12.) + 1., crate::metrics::button());
            ui.allocate_ui_with_layout(size, crate::dir::row(egui::Align::Center), |ui| {
                if crate::transcription::offer(ui, &what) { pressed = Some(Press::Download); }
            });
        }));
        return pressed;
    }
    let close = matches!(bar, Bar::Failed | Bar::Nothing);
    let cancelled = crate::composer::activity_bar(ui, tr(if close { "Close" } else { "Cancel" }), |ui| {
        let text = |ui: &mut egui::Ui, label: &str, color: u32| { ui.colored_label(rgb(color), label); };
        match bar {
            Bar::Missing(_) => {}
            Bar::Download(percent) => text(ui, &tr("Download {n} %").replace("{n}", &percent.to_string()), t.secondary),
            Bar::Waiting => text(ui, tr("In progress"), t.secondary),
            Bar::Failed => text(ui, tr("Translation failed"), t.error),
            Bar::Nothing => text(ui, tr("Nothing to translate"), t.secondary),
        }
    });
    if cancelled { pressed = Some(Press::Cancel); }
    pressed
}

#[derive(Default)]
pub struct Run {
    pub orders: Vec<Order>,
    frame: Frame,
    order: VecDeque<ScopedTimelineId>,
    queue: VecDeque<Work>,
    /// Waiting for models.
    parked: Vec<Work>,
    active: Option<Active>,
    fetch: Option<Fetch>,
    /// The models of the last download that failed.
    fetch_failed: Vec<&'static matrix_desktop::models::Model>,
    /// The room whose bar is proposing a download.
    proposing: Option<RoomScope>,
    writing: Option<Writing>,
    /// The top bar drawn last, and its room.
    shown: Option<(RoomScope, top_bar::TopBar)>,
    /// What was picked on a bar or in a chat menu, `None` = show the bar again: waits for who owns the preferences.
    chosen: Vec<(RoomScope, Option<(top_bar::TopBar, top_bar::Action)>)>,
    pub draft_done: Option<(RoomScope, Draft)>,
    next: u64,
    /// The own models the translations were made with (`transcribe::own_models_revision`).
    models_seen: u64,
}

impl Run {
    /// Set by the app each frame: the rooms that translate and the language read.
    pub fn configure(&mut self, prefs: &matrix_desktop::Preferences, to: Option<&'static str>) {
        // A model loaded or deleted: nothing translated by the previous one stays.
        let models = transcribe::own_models_revision();
        if self.models_seen != models {
            self.reset();
            self.models_seen = models;
        }
        let changed = self.frame.to != to || *self.frame.auto != prefs.translate_rooms
            || *self.frame.into != prefs.translate_into || *self.frame.skip != prefs.translate_skip || *self.frame.hidden != prefs.translate_hidden;
        if !changed { return; }
        self.frame.auto = Arc::new(prefs.translate_rooms.clone());
        self.frame.into = Arc::new(prefs.translate_into.clone());
        self.frame.skip = Arc::new(prefs.translate_skip.clone());
        self.frame.hidden = Arc::new(prefs.translate_hidden.clone());
        self.frame.to = to;
        self.drop_unwanted();
    }

    /// Waiting work nobody picked and the choices no longer call for: it must not run or ask for models.
    fn drop_unwanted(&mut self) {
        let frame = &self.frame;
        let unwanted = |w: &Work| w.id.as_ref().is_some_and(|id| {
            let room = id.scope.room_id.as_str();
            frame.rows.get(id).is_some_and(|x| !x.asked)
                && (!frame.auto.contains(room) || frame.skips(Some(w.from)) || frame.to_for(room) != Some(w.to))
        });
        let dropped: Vec<_> = self.queue.iter().chain(&self.parked).filter(|w| unwanted(w)).filter_map(|w| w.id.clone()).collect();
        self.queue.retain(|w| !w.id.as_ref().is_some_and(|id| dropped.contains(id)));
        self.parked.retain(|w| !w.id.as_ref().is_some_and(|id| dropped.contains(id)));
        for id in &dropped { self.rows().remove(id); }
    }

    pub fn frame(&self) -> Frame { self.frame.frame() }

    pub fn take(&mut self, frame: Frame) {
        for w in frame.wanted { self.want(w.event, w.asked); }
        if let Some((event, click)) = frame.click {
            match click {
                Click::Toggle => if let Some(x) = self.rows().get_mut(&event.id) { x.original = !x.original; },
                Click::Retry => { self.rows().remove(&event.id); self.want(event, true); }
            }
        }
        self.advance();
    }

    fn rows(&mut self) -> &mut HashMap<ScopedTimelineId, Entry> { Arc::make_mut(&mut self.frame.rows) }

    /// Whether the menu of a message offers the original instead of «Translate»; `None` when it offers neither.
    pub fn menu(&self, e: &DemoEvent) -> Option<bool> {
        if self.frame.to_for(e.id.scope.room_id.as_str()).is_none() || !translatable(e) { return None; }
        match self.frame.line(e) {
            Some(Line::Waiting) => None,
            line => Some(line == Some(Line::ShowOriginal)),
        }
    }

    /// «Translate» / «Show original» from the menu.
    pub fn choose(&mut self, event: DemoEvent) {
        if let Some(Status::Done(_)) = self.frame.entry(&event).map(|x| &x.status) {
            if let Some(x) = self.rows().get_mut(&event.id) { x.original = !x.original; }
        } else {
            self.rows().remove(&event.id);
            self.want(event, true);
        }
        self.advance();
    }

    fn want(&mut self, event: DemoEvent, asked: bool) {
        let Some(to) = self.frame.to_for(event.id.scope.room_id.as_str()) else { return };
        if !translatable(&event) || self.frame.entry(&event).is_some() { return; }
        let id = event.id.clone();
        let keep = keep(&event);
        let language = translate::language(&event.text, &keep, asked);
        let skipped = !asked && self.frame.skips(language);
        let from = language.filter(|from| *from != to && !skipped && transcribe::translation_route(from, to).is_some());
        if !self.frame.rows.contains_key(&id) {
            self.order.push_back(id.clone());
            self.evict();
        }
        let status = if from.is_some() { Status::Waiting } else { Status::Nothing };
        let entry = Entry { mark: mark(&event), to, status, original: false, asked, from: language, skipped };
        self.rows().insert(id.clone(), entry);
        self.queue.retain(|w| w.id.as_ref() != Some(&id));
        self.parked.retain(|w| w.id.as_ref() != Some(&id));
        let Some(from) = from else { return };
        let work = Work { id: Some(id.clone()), scope: id.scope.clone(), text: Zeroizing::new(event.text.clone()), keep, event: Some(event), from, to };
        if asked { self.queue.push_front(work) } else { self.queue.push_back(work) }
        // Over the limit the oldest message nobody asked for leaves, never the draft or one picked from the menu.
        if self.queue.len() > QUEUE
            && let Some(at) = self.queue.iter().position(|w| w.id.as_ref().is_some_and(|id| self.frame.rows.get(id).is_some_and(|x| !x.asked)))
            && let Some(dropped) = self.queue.remove(at).and_then(|w| w.id)
        {
            self.rows().remove(&dropped);
        }
    }

    fn evict(&mut self) {
        while self.order.len() > KEEP {
            let Some(old) = self.order.pop_front() else { break };
            self.rows().remove(&old);
            self.queue.retain(|w| w.id.as_ref() != Some(&old));
            self.parked.retain(|w| w.id.as_ref() != Some(&old));
        }
    }

    /// «Translate» in the composer. `own` is the app language, taken when the draft is too short to tell.
    pub fn write(&mut self, scope: RoomScope, draft: &str, mentions: &[matrix_engine::sending::Mention], own: &str, to: &'static str) {
        self.drop_draft();
        if draft.trim().is_empty() { return; }
        let keep: Vec<Range<usize>> = mentions.iter().flat_map(|m| draft.match_indices(&m.label).map(|(at, s)| at..at + s.len())).collect();
        let from = translate::language(draft, &keep, false).or_else(|| served(own)).filter(|from| *from != to && transcribe::translation_route(from, to).is_some());
        let status = if from.is_some() { Status::Waiting } else { Status::Nothing };
        self.writing = Some(Writing { scope: scope.clone(), status });
        if let Some(from) = from {
            self.queue.push_front(Work { id: None, scope, text: Zeroizing::new(draft.to_owned()), keep, event: None, from, to });
        }
        self.advance();
    }

    fn drop_draft(&mut self) {
        self.writing = None;
        self.queue.retain(|w| w.id.is_some());
        self.parked.retain(|w| w.id.is_some());
        if let Some(a) = &self.active && a.work.id.is_none() { a.cancel.store(true, Ordering::Release); }
    }

    fn advance(&mut self) {
        if self.active.is_some() { return; }
        let Some(work) = self.queue.pop_front() else { return };
        self.next += 1;
        let (job, cancel) = (JOBS | self.next, Arc::new(AtomicBool::new(false)));
        let ranges = translate::pieces(&work.text, &work.keep);
        let texts = ranges.iter().map(|r| Zeroizing::new(work.text[r.clone()].to_owned())).collect();
        self.orders.push(Order::Translate { job, texts, from: Lang::Tag(work.from.into()), to: Lang::Tag(work.to.into()), cancel: cancel.clone() });
        self.active = Some(Active { job, cancel, work, ranges });
    }

    fn set(&mut self, work: &Work, status: Status) {
        match &work.id {
            Some(id) => if let Some(x) = self.rows().get_mut(id) { x.status = status; },
            None => if let Some(w) = &mut self.writing { w.status = status; },
        }
    }

    pub fn on_update(&mut self, update: TranslationUpdate) {
        use TranslationUpdate as U;
        match update {
            U::Progress { job, percent } => if let Some(f) = &mut self.fetch && f.job == job { f.percent = percent; },
            U::Fetched { job, outcome } => {
                if self.fetch.as_ref().is_none_or(|f| f.job != job) { return; }
                let Some(fetch) = self.fetch.take() else { return };
                match outcome {
                    Ok(()) => self.resume(),
                    // Cancelled: the button comes back. Anything else: «Retry» under each.
                    Err(message) => if download_error(&message).is_some() {
                        self.fetch_failed = fetch.models;
                        for work in std::mem::take(&mut self.parked) { self.set(&work, Status::Failed); }
                    },
                }
                self.advance();
            }
            U::Missing { job, .. } | U::Done { job, .. } | U::Failed { job, .. } => {
                if self.active.as_ref().is_none_or(|a| a.job != job) { return; }
                let Some(a) = self.active.take() else { return };
                // A dropped or redacted message, a newer draft: the answer goes nowhere.
                if !a.cancel.load(Ordering::Acquire) {
                    match update {
                        U::Missing { .. } => { self.set(&a.work, Status::Missing); self.parked.push(a.work); }
                        U::Done { texts, .. } => self.finish(a, texts),
                        U::Failed { error, .. } => if error != SttError::Cancelled { self.set(&a.work, Status::Failed); },
                        _ => {}
                    }
                }
                self.advance();
            }
        }
    }

    fn finish(&mut self, a: Active, texts: Vec<Zeroizing<String>>) {
        let Active { work, ranges, .. } = a;
        if texts.len() != ranges.len() { return self.set(&work, Status::Failed); }
        let (text, moved) = translate::rebuild(&work.text, &ranges, &texts, &work.keep);
        let Some(event) = &work.event else {
            self.writing = None;
            self.draft_done = Some((work.scope, Draft { source: work.text, text }));
            return;
        };
        let (mentions, code) = moved.split_at(event.mentions.len().min(moved.len()));
        let mentions = event.mentions.iter().zip(mentions).map(|(m, r)| matrix_engine::rich_text::MentionSpan { range: r.clone(), ..m.clone() }).collect();
        // Only code survives: bold and italics have no known place in the new words.
        let styles = code.iter().map(|r| StyleSpan { range: r.clone(), style: Style::Code }).collect();
        self.set(&work, Status::Done(Arc::new(Done { text, mentions, styles })));
    }

    fn missing(&self, dirs: &AppDirs, room: &RoomScope) -> Vec<&'static matrix_desktop::models::Model> {
        if !self.parked.iter().any(|w| w.scope == *room) { return Vec::new(); }
        let pairs: Vec<(&str, &str)> = self.parked.iter().map(|w| (w.from, w.to)).collect();
        missing_models(dirs, &pairs)
    }

    /// The models arrived from somewhere else (the settings, a voice note): what waited for them goes on.
    fn resume(&mut self) {
        for work in std::mem::take(&mut self.parked) { self.set(&work, Status::Waiting); self.queue.push_back(work); }
        self.advance();
    }

    pub fn bar(&mut self, dirs: &AppDirs, room: &RoomScope) -> Option<Bar> {
        if self.parked.iter().any(|w| w.scope == *room) {
            // What the top bar already offers or shows is not said twice.
            let top = self.shown.as_ref().filter(|(at, _)| at == room).map(|(_, bar)| &bar.phase);
            if let Some(f) = &self.fetch {
                if !matches!(top, Some(top_bar::Phase::Downloading(_))) { return Some(Bar::Download(f.percent)); }
            } else {
                let models = self.missing(dirs, room);
                if models.is_empty() {
                    self.resume();
                } else if !matches!(top, Some(top_bar::Phase::Missing(offered)) if models.iter().all(|m| offered.iter().any(|o| o.id == m.id))) {
                    return Some(Bar::Missing(models));
                }
            }
        }
        match &self.writing.as_ref().filter(|w| w.scope == *room)?.status {
            Status::Waiting => Some(Bar::Waiting),
            Status::Failed => Some(Bar::Failed),
            Status::Nothing => Some(Bar::Nothing),
            _ => None,
        }
    }

    pub fn download(&mut self, dirs: &AppDirs, room: &RoomScope) {
        let models = self.missing(dirs, room);
        self.fetch(models);
    }

    fn fetch(&mut self, models: Vec<&'static matrix_desktop::models::Model>) {
        if self.fetch.is_some() { return; }
        self.next += 1;
        let (job, cancel) = (JOBS | self.next, Arc::new(AtomicBool::new(false)));
        self.fetch_failed.clear();
        // An empty list (another download brought the files) answers at once and the parked ones go on.
        self.orders.push(Order::FetchModels { job, models: models.clone(), cancel: cancel.clone() });
        self.fetch = Some(Fetch { job, percent: 0, cancel, models });
    }

    /// «Cancel» or «Close» on the bar.
    pub fn cancel(&mut self) {
        match &self.fetch {
            Some(f) => f.cancel.store(true, Ordering::Release),
            None => self.drop_draft(),
        }
    }

    /// A redaction or a gap: what it covered leaves memory and no late answer comes back.
    pub fn forget(&mut self, account: u64, room: Option<&str>, events: &[String]) {
        let hit = |id: &ScopedTimelineId| id.scope.account_id.as_u64() == account
            && room.is_none_or(|r| id.scope.room_id.as_str() == r)
            && (events.is_empty() || matches!(&id.id, TimelineId::Server(e) if events.iter().any(|x| x == e.as_str())));
        self.rows().retain(|id, _| !hit(id));
        self.order.retain(|id| !hit(id));
        self.queue.retain(|w| !w.id.as_ref().is_some_and(hit));
        self.parked.retain(|w| !w.id.as_ref().is_some_and(hit));
        if let Some(a) = &self.active && a.work.id.as_ref().is_some_and(hit) { a.cancel.store(true, Ordering::Release); }
    }

    /// Logout or account change: nothing stays.
    pub fn reset(&mut self) {
        if let Some(a) = self.active.take() { a.cancel.store(true, Ordering::Release); }
        if let Some(f) = self.fetch.take() { f.cancel.store(true, Ordering::Release); }
        let (mut frame, next) = (self.frame.frame(), self.next);
        frame.rows = Default::default();
        *self = Run { next, frame, ..Default::default() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: &str = "!r:x";

    fn event(n: u32, text: &str) -> DemoEvent {
        let mut e = crate::timeline::test_media(&format!("${n}:x"), matrix_engine::history::MediaKind::File, "File", None);
        (e.media, e.text, e.outgoing) = (None, text.into(), false);
        e.id.scope.room_id = matrix_domain::RoomId::new(ROOM);
        e
    }

    fn run(auto: bool) -> Run {
        let mut run = Run::default();
        let rooms = if auto { BTreeSet::from([ROOM.to_owned()]) } else { BTreeSet::new() };
        let prefs = matrix_desktop::Preferences { translate_rooms: rooms, ..Default::default() };
        run.configure(&prefs, Some("it"));
        run
    }

    fn see(run: &mut Run, e: &DemoEvent) {
        let mut frame = run.frame();
        frame.seen(e);
        run.take(frame);
    }

    /// The job ordered: its id, pieces and source language.
    fn ordered(run: &mut Run) -> Option<(u64, Vec<String>, String)> {
        std::mem::take(&mut run.orders).into_iter().find_map(|o| match o {
            Order::Translate { job, texts, from: Lang::Tag(from), .. } => Some((job, texts.iter().map(|t| t.to_string()).collect(), from)),
            _ => None,
        })
    }

    fn answer(run: &mut Run, job: u64, texts: &[&str]) {
        run.on_update(TranslationUpdate::Done { job, texts: texts.iter().map(|t| Zeroizing::new((*t).to_owned())).collect() });
    }

    const FOREIGN: &str = "see you tomorrow at the office";

    #[test]
    fn a_foreign_message_on_screen_is_translated_once_and_a_touch_shows_the_original() {
        let mut run = run(true);
        let e = event(1, FOREIGN);
        see(&mut run, &e);
        see(&mut run, &e);
        let (job, texts, from) = ordered(&mut run).expect("one job");
        assert!(job & JOBS != 0 && from == "en" && texts == [FOREIGN]);
        answer(&mut run, job, &["ci vediamo domani in ufficio"]);
        let frame = run.frame();
        assert_eq!(frame.shown(&e).map(|x| x.text), Some("ci vediamo domani in ufficio".into()));
        assert_eq!((frame.line(&e), e.text.as_str()), (Some(Line::ShowOriginal), FOREIGN), "the event is not touched");
        let mut frame = run.frame();
        frame.click = Some((e.clone(), Click::Toggle));
        run.take(frame);
        assert!(run.frame().shown(&e).is_none());
        assert_eq!(run.frame().line(&e), Some(Line::ShowTranslation));
        assert!(ordered(&mut run).is_none());
    }

    #[test]
    fn nothing_is_asked_for_own_or_same_language_messages_or_with_the_switch_off() {
        let mut own = event(1, FOREIGN);
        own.outgoing = true;
        for (auto, e) in [(true, own), (true, event(2, "ci vediamo domani in ufficio")), (true, event(3, "👍 https://x.org")), (false, event(4, FOREIGN))] {
            let mut run = run(auto);
            see(&mut run, &e);
            assert!(ordered(&mut run).is_none() && run.frame().line(&e).is_none(), "{}", e.text);
        }
        // Asked from the menu, the switch does not matter.
        let mut run = run(false);
        run.choose(event(5, FOREIGN));
        assert!(ordered(&mut run).is_some());
        assert_eq!(run.frame().line(&event(5, FOREIGN)), Some(Line::Waiting));
    }

    #[test]
    fn mentions_links_and_code_stay_and_move_with_the_words() {
        let mut run = run(true);
        let mut e = event(1, "@bob look at `cargo build` https://x.org please");
        e.mentions = vec![matrix_engine::rich_text::MentionSpan { range: 0..4, kind: matrix_engine::rich_text::MentionKind::AtRoom }];
        e.styles = vec![StyleSpan { range: 13..26, style: Style::Code }];
        see(&mut run, &e);
        let (job, texts, _) = ordered(&mut run).expect("a job");
        assert_eq!(texts, ["look at", "please"]);
        answer(&mut run, job, &["guarda", "per favore"]);
        let shown = run.frame().shown(&e).unwrap();
        assert_eq!(shown.text, "@bob guarda `cargo build` https://x.org per favore");
        assert_eq!(&shown.text[shown.mentions[0].range.clone()], "@bob");
        assert_eq!(&shown.text[shown.styles[0].range.clone()], "`cargo build`");
    }

    #[test]
    fn loading_or_deleting_a_model_drops_what_the_previous_one_translated() {
        use crate::speech_job::tests::{alone, own_dutch};
        if !alone("msg_translate::tests::loading_or_deleting_a_model_drops_what_the_previous_one_translated") { return; }
        own_dutch(Some("first"));
        let mut run = Run::default();
        let prefs = matrix_desktop::Preferences::default();
        run.configure(&prefs, Some("en"));
        let e = event(1, "we zien elkaar morgen om acht uur bij het station");
        run.choose(e.clone());
        let job = run.active.as_ref().expect("Dutch has a model").job;
        run.on_update(TranslationUpdate::Done { job, texts: vec![Zeroizing::new("see you".into())] });
        assert_eq!(run.frame().shown(&e).unwrap().text, "see you");
        own_dutch(Some("second"));
        run.configure(&prefs, Some("en"));
        assert!(run.frame().shown(&e).is_none());
        own_dutch(None);
        run.configure(&prefs, Some("en"));
        run.choose(e.clone());
        assert!(run.active.is_none() && run.frame().line(&e) == Some(Line::Nothing), "no model for Dutch any more");
    }

    #[test]
    fn missing_models_wait_for_the_download_button_and_then_the_message_goes_on() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = AppDirs { config: tmp.path().join("c"), data: tmp.path().join("d"), cache: tmp.path().join("k") };
        let mut run = run(true);
        let e = event(1, FOREIGN);
        see(&mut run, &e);
        let (job, ..) = ordered(&mut run).unwrap();
        let pack: Vec<_> = matrix_desktop::models::MODELS.iter().filter(|m| m.id == "opus-mt-en-it").collect();
        run.on_update(TranslationUpdate::Missing { job, models: pack.clone() });
        assert_eq!(run.bar(&dirs, &e.id.scope), Some(Bar::Missing(pack)));
        assert!(run.orders.is_empty(), "nothing is downloaded by itself");
        see(&mut run, &e);
        assert!(run.orders.is_empty());
        run.download(&dirs, &e.id.scope);
        let Some(Order::FetchModels { job, models, .. }) = run.orders.pop() else { panic!("a download") };
        assert_eq!(models.iter().map(|m| m.id).collect::<Vec<_>>(), ["opus-mt-en-it"]);
        run.on_update(TranslationUpdate::Progress { job, percent: 30 });
        assert_eq!(run.bar(&dirs, &e.id.scope), Some(Bar::Download(30)));
        run.on_update(TranslationUpdate::Fetched { job, outcome: Ok(()) });
        assert!(ordered(&mut run).is_some());
        assert_eq!(run.bar(&dirs, &e.id.scope), None);
    }

    #[test]
    fn a_long_backlog_drops_old_messages_but_not_the_draft_or_the_one_picked() {
        let mut run = run(true);
        see(&mut run, &event(0, FOREIGN));
        let scope = event(0, "x").id.scope;
        run.write(scope, "ci vediamo domani", &[], "it", "en");
        run.choose(event(1, FOREIGN));
        for n in 2..(QUEUE as u32 + 10) { see(&mut run, &event(n, FOREIGN)); }
        assert_eq!(run.queue.len(), QUEUE);
        assert!(run.queue.iter().any(|w| w.id.is_none()) && run.queue.iter().any(|w| w.id == Some(event(1, "").id)));
        assert!(run.frame().line(&event(1, FOREIGN)) == Some(Line::Waiting));
    }

    #[test]
    fn a_redaction_an_edit_and_logout_leave_nothing_of_the_translation() {
        let mut run = run(true);
        let mut e = event(1, FOREIGN);
        see(&mut run, &e);
        let (job, ..) = ordered(&mut run).unwrap();
        run.forget(e.id.scope.account_id.as_u64(), Some(ROOM), &["$1:x".into()]);
        answer(&mut run, job, &["ci vediamo"]);
        assert!(run.frame().shown(&e).is_none() && run.frame().line(&e).is_none());
        see(&mut run, &e);
        let (job, ..) = ordered(&mut run).unwrap();
        answer(&mut run, job, &["ci vediamo"]);
        e.text = "see you next week at the office".into();
        assert!(run.frame().shown(&e).is_none(), "an edited message is translated again");
        see(&mut run, &e);
        assert!(ordered(&mut run).is_some());
        run.reset();
        assert!(run.frame().shown(&e).is_none() && run.queue.is_empty() && run.active.is_none());
    }

    #[test]
    fn the_draft_is_translated_for_the_reader_to_check_and_never_sent() {
        let mut run = run(false);
        let scope = event(1, "x").id.scope;
        let mention = matrix_engine::sending::Mention { user_id: "@bob:x".into(), label: "@Bob".into() };
        run.write(scope.clone(), "@Bob ci vediamo domani", std::slice::from_ref(&mention), "it", "en");
        let (job, texts, from) = ordered(&mut run).unwrap();
        assert_eq!((texts.as_slice(), from.as_str()), (&["ci vediamo domani".to_owned()][..], "it"));
        answer(&mut run, job, &["see you tomorrow"]);
        let (at, draft) = run.draft_done.take().unwrap();
        assert_eq!((at, draft.source.as_str(), draft.text.as_str()), (scope.clone(), "@Bob ci vediamo domani", "@Bob see you tomorrow"));
        run.write(scope.clone(), "ciao", &[], "it", "it");
        assert!(ordered(&mut run).is_none(), "already in that language");
    }
}
