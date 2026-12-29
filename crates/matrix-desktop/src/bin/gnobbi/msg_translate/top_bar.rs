//! The translation bar at the top of a chat: what it offers, what a tap does, what is remembered.
//! No drawing here; the text of the messages is read to tell the language and never kept.

use super::{Run, Status, translatable};
use crate::speech_job::missing_models;
use eframe::egui;
use matrix_desktop::{AppDirs, DemoEvent, DesignTokens, Preferences, models::Model};
use matrix_domain::RoomScope;
use matrix_engine::{transcribe::{LANGUAGES, translation_route}, translate};
use std::{collections::BTreeSet, sync::atomic::Ordering};

/// What the bar shows.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Phase {
    /// «Translate into <to>».
    Offer,
    /// The download proposal, with the models and so their size.
    Missing(Vec<&'static Model>),
    Downloading(u8),
    /// On, some messages still on the way; offers «Show original».
    Translating,
    /// On; offers «Show original».
    Translated,
    /// A download or a translation failed; offers «Retry».
    Failed,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TopBar {
    pub from: &'static str,
    pub to: &'static str,
    pub phase: Phase,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Translate,
    ShowOriginal,
    Download,
    Cancel,
    Retry,
    /// «Translate into…».
    Into(&'static str),
    /// «Don't translate <from>».
    Never,
    Hide,
}

/// Messages looked at to tell the language of a chat.
const RECENT: usize = 20;

/// The languages «Translate into…» lists for messages in `from`.
pub fn targets(from: &str) -> impl Iterator<Item = &'static str> {
    LANGUAGES.iter().map(|(code, _)| *code).filter(move |code| *code != from && translation_route(from, code).is_some())
}

/// The language most of the recent messages of others are in, leaving out those never to translate.
/// A tie goes to the newest one.
// shortcut: told again each frame the bar is asked for (20 short texts); cache by newest event if it shows in frame times.
fn recent_language<'a>(events: impl DoubleEndedIterator<Item = &'a DemoEvent>, skip: &BTreeSet<String>) -> Option<&'static str> {
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    for e in events.rev().filter(|e| !e.outgoing && translatable(e)).take(RECENT) {
        let Some(code) = translate::language(&e.text, &super::keep(e), false).filter(|code| !skip.contains(*code)) else { continue };
        match counts.iter_mut().find(|(c, _)| *c == code) {
            Some((_, n)) => *n += 1,
            None => counts.push((code, 1)),
        }
    }
    // `max_by_key` keeps the last of equals: reversed, that is the newest.
    counts.into_iter().rev().max_by_key(|(_, n)| *n).map(|(code, _)| code)
}

fn save(prefs: &Preferences, dirs: &AppDirs) {
    let (rooms, into, skip, hidden) = (prefs.translate_rooms.clone(), prefs.translate_into.clone(), prefs.translate_skip.clone(), prefs.translate_hidden.clone());
    Preferences::update_later(dirs, move |p| (p.translate_rooms, p.translate_into, p.translate_skip, p.translate_hidden) = (rooms, into, skip, hidden),
        |e| matrix_domain::qeprintln!("translation choices not saved: {e}"));
}

impl Run {
    /// The bar of `room`, `None` when there is none to show. `recent` is its timeline, oldest first.
    /// `configure` must have run with these preferences.
    pub fn top_bar<'a>(&mut self, prefs: &Preferences, dirs: &AppDirs, room: &RoomScope, recent: impl DoubleEndedIterator<Item = &'a DemoEvent>) -> Option<TopBar> {
        let id = room.room_id.as_str();
        if prefs.translate_hidden.contains(id) { return None; }
        let to = self.frame.to_for(id)?;
        let on = prefs.translate_rooms.contains(id);
        let from = recent_language(recent, &prefs.translate_skip)
            // Nothing recent in another language: the bar stays while something on show is translated.
            .filter(|from| *from != to && Some(*from) != self.frame.to)
            .or_else(|| self.frame.rows.iter()
                .filter(|(at, x)| on && at.scope == *room && !x.asked && !self.frame.skips(x.from) && matches!(x.status, Status::Done(_)))
                .find_map(|(_, x)| x.from))?;
        let models = missing_models(dirs, &[(from, to)]);
        let phase = if !models.is_empty() && (on || self.proposing.as_ref() == Some(room)) {
            let among = |list: &[&Model]| models.iter().any(|m| list.contains(m));
            match &self.fetch {
                Some(f) if among(&f.models) => Phase::Downloading(f.percent),
                _ if among(&self.fetch_failed) => Phase::Failed,
                _ => Phase::Missing(models),
            }
        } else if !on {
            Phase::Offer
        } else {
            // The files came from somewhere else (the settings, a voice note): what waited goes on.
            if models.is_empty() && self.parked.iter().any(|w| w.scope == *room) { self.resume(); }
            let has = |wanted: fn(&Status) -> bool| self.frame.rows.iter().any(|(at, x)| at.scope == *room && !x.asked && wanted(&x.status));
            if has(|s| matches!(s, Status::Waiting)) { Phase::Translating }
            else if has(|s| matches!(s, Status::Failed)) { Phase::Failed }
            else { Phase::Translated }
        };
        Some(TopBar { from, to, phase })
    }

    /// A tap on the bar or on its menu; `bar` is the one drawn. The choice takes effect and is saved.
    pub fn press(&mut self, prefs: &mut Preferences, dirs: &AppDirs, room: &RoomScope, bar: &TopBar, action: Action) {
        let id = room.room_id.as_str().to_owned();
        let proposing = self.proposing.take();
        match action {
            Action::Translate | Action::Into(_) => {
                let to = match action { Action::Into(to) => to, _ => bar.to };
                if to != bar.to { prefs.translate_into.insert(id.clone(), to.to_owned()); }
                if missing_models(dirs, &[(bar.from, to)]).is_empty() { prefs.translate_rooms.insert(id); }
                else { self.proposing = Some(room.clone()); }
            }
            Action::ShowOriginal => { prefs.translate_rooms.remove(&id); }
            Action::Download => {
                prefs.translate_rooms.insert(id);
                self.fetch(missing_models(dirs, &[(bar.from, bar.to)]));
            }
            // Another pair's download is not this bar's to cancel.
            Action::Cancel => match self.fetch.as_ref().filter(|f| missing_models(dirs, &[(bar.from, bar.to)]).iter().any(|m| f.models.contains(m))) {
                Some(f) => { f.cancel.store(true, Ordering::Release); self.proposing = proposing; }
                None => { prefs.translate_rooms.remove(&id); }
            },
            Action::Retry => {
                let models = missing_models(dirs, &[(bar.from, bar.to)]);
                if models.is_empty() {
                    self.rows().retain(|at, x| at.scope != *room || !matches!(x.status, Status::Failed));
                } else {
                    self.fetch(models);
                }
            }
            Action::Never => { prefs.translate_skip.insert(bar.from.to_owned()); }
            Action::Hide => { prefs.translate_hidden.insert(id); }
        }
        self.configure(prefs, self.frame.to);
        save(prefs, dirs);
    }

    /// Draws the bar of `room` on top of `ui`, a view of its chat, and keeps what is pressed for `apply`.
    pub fn top_bar_ui<'a>(&mut self, ui: &mut egui::Ui, prefs: &Preferences, dirs: &AppDirs, room: &RoomScope, recent: impl DoubleEndedIterator<Item = &'a DemoEvent>, t: &DesignTokens) {
        let bar = self.top_bar(prefs, dirs, room, recent);
        if let Some(bar) = &bar
            && let Some(action) = super::bar::show(ui, bar, t)
        {
            self.chosen.push((room.clone(), Some((bar.clone(), action))));
            ui.ctx().request_repaint();
        }
        self.shown = bar.map(|bar| (room.clone(), bar));
        if !self.orders.is_empty() { ui.ctx().request_repaint(); }
    }

    /// Whether the bar of `room` was put away with «Hide».
    pub fn is_hidden(&self, room: &str) -> bool { self.frame.hidden.contains(room) }

    /// «Show translation bar» of a chat menu.
    pub fn ask_show_again(&mut self, room: RoomScope) { self.chosen.push((room, None)); }

    /// What was picked since the last call, on the preferences that hold it.
    pub fn apply(&mut self, prefs: &mut Preferences, dirs: &AppDirs) {
        for (room, choice) in std::mem::take(&mut self.chosen) {
            match choice {
                Some((bar, action)) => self.press(prefs, dirs, &room, &bar, action),
                None => self.show_again(prefs, dirs, &room),
            }
        }
    }

    /// Brings a hidden bar back.
    fn show_again(&mut self, prefs: &mut Preferences, dirs: &AppDirs, room: &RoomScope) {
        prefs.translate_hidden.remove(room.room_id.as_str());
        self.configure(prefs, self.frame.to);
        save(prefs, dirs);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{msg_translate::Line, speech_job::{Order, TranslationUpdate}};
    use matrix_desktop::models::{self, MODELS};
    use zeroize::Zeroizing;

    const EN: [&str; 2] = ["see you tomorrow at the office", "did you read the message I sent yesterday?"];
    const FR: &str = "tu as vu le message d'hier ?";
    const IT: &str = "ci vediamo domani in ufficio alle otto";

    struct Chat {
        tmp: tempfile::TempDir,
        prefs: Preferences,
        run: Run,
        events: Vec<DemoEvent>,
    }

    fn event(room: &str, n: usize, text: &str) -> DemoEvent {
        let mut e = crate::timeline::test_media(&format!("${n}:x"), matrix_engine::history::MediaKind::File, "File", None);
        (e.media, e.text, e.outgoing) = (None, text.into(), false);
        e.id.scope.room_id = matrix_domain::RoomId::new(room);
        e
    }

    impl Chat {
        fn new(texts: &[&str]) -> Chat {
            let mut chat = Chat { tmp: tempfile::tempdir().unwrap(), prefs: Preferences::default(), run: Run::default(), events: Vec::new() };
            chat.run.configure(&chat.prefs, Some("it"));
            for text in texts { chat.post(text); }
            chat
        }
        fn post(&mut self, text: &str) -> DemoEvent {
            let e = event("!r:x", self.events.len(), text);
            self.events.push(e.clone());
            e
        }
        fn dirs(&self) -> AppDirs {
            let p = self.tmp.path();
            AppDirs { config: p.join("c"), data: p.join("d"), cache: p.join("k") }
        }
        fn room(&self) -> RoomScope { event("!r:x", 0, "").id.scope }
        fn install(&self, ids: &[&str]) {
            for m in MODELS.iter().filter(|m| ids.contains(&m.id)) { std::fs::create_dir_all(models::path(&self.dirs(), m).unwrap()).unwrap(); }
        }
        fn bar(&mut self) -> Option<TopBar> {
            let (dirs, room) = (self.dirs(), self.room());
            self.run.top_bar(&self.prefs, &dirs, &room, self.events.iter())
        }
        fn phase(&mut self) -> Option<Phase> { self.bar().map(|b| b.phase) }
        fn press(&mut self, action: Action) {
            let bar = self.bar().expect("a bar to press");
            let (dirs, room) = (self.dirs(), self.room());
            self.run.press(&mut self.prefs, &dirs, &room, &bar, action);
        }
        /// The timeline draws every message.
        fn draw(&mut self) {
            let mut frame = self.run.frame();
            for e in &self.events { frame.seen(e); }
            self.run.take(frame);
        }
        /// The worker answers every job ordered; how many.
        fn answer(&mut self) -> usize {
            let mut n = 0;
            while let Some(Order::Translate { job, texts, .. }) = self.run.orders.pop() {
                let texts = texts.iter().map(|_| Zeroizing::new("tradotto".to_owned())).collect();
                self.run.on_update(TranslationUpdate::Done { job, texts });
                n += 1;
            }
            n
        }
        fn shown(&self, e: &DemoEvent) -> bool { self.run.frame().shown(e).is_some() }
    }

    fn ids(models: &[&Model]) -> Vec<&'static str> {
        MODELS.iter().filter(|m| models.iter().any(|x| x.id == m.id)).map(|m| m.id).collect()
    }

    #[test]
    fn no_bar_for_the_readers_language_unknown_ones_or_a_single_stray_message() {
        for texts in [&[IT][..], &["ok", "👍"], &["привет как дела у тебя"], &[IT, IT, EN[0]], &[]] {
            assert_eq!(Chat::new(texts).bar(), None, "{texts:?}");
        }
        // Own messages do not count.
        let mut chat = Chat::new(&[EN[0]]);
        chat.events[0].outgoing = true;
        assert_eq!(chat.bar(), None);
        // A reader whose language is not served has no pair.
        let mut chat = Chat::new(&[EN[0]]);
        chat.run.configure(&chat.prefs, None);
        assert_eq!(chat.bar(), None);
    }

    #[test]
    fn the_language_of_most_recent_messages_is_offered() {
        let mut chat = Chat::new(&[FR, EN[0], EN[1]]);
        chat.install(&["opus-mt-en-it"]);
        assert_eq!(chat.bar(), Some(TopBar { from: "en", to: "it", phase: Phase::Offer }));
        // Only the recent ones: twenty Italian messages later there is nothing to offer.
        for _ in 0..20 { chat.post(IT); }
        assert_eq!(chat.bar(), None);
    }

    #[test]
    fn one_tap_translates_also_the_new_messages_and_a_second_shows_the_originals() {
        let mut chat = Chat::new(&EN);
        chat.install(&["opus-mt-en-it"]);
        chat.draw();
        assert_eq!(chat.answer(), 0, "nothing before the tap");
        chat.press(Action::Translate);
        assert!(chat.prefs.translate_rooms.contains("!r:x"));
        chat.draw();
        assert_eq!(chat.phase(), Some(Phase::Translating));
        assert_eq!(chat.answer(), 2);
        assert_eq!(chat.phase(), Some(Phase::Translated));
        let new = chat.post("I will be late for the meeting tonight");
        chat.draw();
        assert_eq!(chat.answer(), 1);
        assert!(chat.shown(&new) && chat.shown(&chat.events[0]));
        chat.press(Action::ShowOriginal);
        assert_eq!(chat.phase(), Some(Phase::Offer));
        assert!(!chat.shown(&new) && !chat.shown(&chat.events[0]) && chat.run.frame().line(&new).is_none());
        chat.draw();
        assert_eq!(chat.answer(), 0);
        // Back on: what was translated is there again, without new work.
        chat.press(Action::Translate);
        chat.draw();
        assert!(chat.shown(&new) && chat.answer() == 0);
    }

    #[test]
    fn a_message_translated_from_its_menu_stays_when_the_room_goes_back_to_originals() {
        let mut chat = Chat::new(&EN);
        chat.install(&["opus-mt-en-it"]);
        chat.run.choose(chat.events[0].clone());
        chat.answer();
        chat.press(Action::Translate);
        chat.press(Action::ShowOriginal);
        assert!(chat.shown(&chat.events[0]));
    }

    #[test]
    fn a_missing_model_is_proposed_with_its_size_and_downloaded_on_the_second_tap() {
        let mut chat = Chat::new(&EN);
        assert_eq!(chat.phase(), Some(Phase::Offer));
        chat.press(Action::Translate);
        let Some(Phase::Missing(models)) = chat.phase() else { panic!("a proposal") };
        assert_eq!((ids(&models), models.iter().map(|m| m.size).sum::<u64>()), (vec!["opus-mt-en-it"], 69_751_025));
        assert!(chat.prefs.translate_rooms.is_empty() && chat.run.orders.is_empty(), "nothing on and nothing fetched yet");
        chat.press(Action::Cancel);
        assert_eq!(chat.phase(), Some(Phase::Offer));
        chat.press(Action::Translate);
        chat.press(Action::Download);
        assert!(chat.prefs.translate_rooms.contains("!r:x"));
        let Some(Order::FetchModels { job, models, cancel }) = chat.run.orders.pop() else { panic!("a download") };
        assert_eq!(ids(&models), ["opus-mt-en-it"]);
        chat.run.on_update(TranslationUpdate::Progress { job, percent: 40 });
        assert_eq!(chat.phase(), Some(Phase::Downloading(40)));
        chat.press(Action::Cancel);
        assert!(cancel.load(std::sync::atomic::Ordering::Acquire));
        chat.run.on_update(TranslationUpdate::Fetched { job, outcome: Err("Cancelled".into()) });
        assert!(matches!(chat.phase(), Some(Phase::Missing(_))));
        chat.press(Action::Download);
        let Some(Order::FetchModels { job, .. }) = chat.run.orders.pop() else { panic!("a second download") };
        chat.install(&["opus-mt-en-it"]);
        chat.run.on_update(TranslationUpdate::Fetched { job, outcome: Ok(()) });
        chat.draw();
        assert_eq!(chat.answer(), 2);
        assert_eq!(chat.phase(), Some(Phase::Translated));
    }

    #[test]
    fn a_pair_through_english_proposes_both_models() {
        let mut chat = Chat::new(&[FR]);
        chat.press(Action::Translate);
        let Some(Phase::Missing(models)) = chat.phase() else { panic!("a proposal") };
        assert_eq!(ids(&models), ["opus-mt-en-it", "opus-mt-fr-en"]);
    }

    #[test]
    fn a_failed_download_or_translation_says_so_and_retry_starts_again() {
        let mut chat = Chat::new(&EN);
        chat.press(Action::Translate);
        chat.press(Action::Download);
        let Some(Order::FetchModels { job, .. }) = chat.run.orders.pop() else { panic!("a download") };
        chat.run.on_update(TranslationUpdate::Fetched { job, outcome: Err("error sending request".into()) });
        assert_eq!(chat.phase(), Some(Phase::Failed));
        chat.press(Action::Retry);
        let Some(Order::FetchModels { job, .. }) = chat.run.orders.pop() else { panic!("again") };
        chat.install(&["opus-mt-en-it"]);
        chat.run.on_update(TranslationUpdate::Fetched { job, outcome: Ok(()) });
        chat.draw();
        let Some(Order::Translate { job, .. }) = chat.run.orders.pop() else { panic!("a job") };
        chat.run.on_update(TranslationUpdate::Failed { job, error: matrix_engine::transcribe::SttError::Engine });
        chat.answer();
        assert_eq!(chat.phase(), Some(Phase::Failed));
        chat.press(Action::Retry);
        chat.draw();
        assert_eq!(chat.answer(), 1);
        assert_eq!(chat.phase(), Some(Phase::Translated));
    }

    #[test]
    fn translate_into_another_language_is_remembered_for_that_room_only() {
        let mut chat = Chat::new(&EN);
        chat.install(&["opus-mt-en-it", "opus-mt-en-fr"]);
        assert_eq!(targets("en").collect::<Vec<_>>(), ["it", "fr", "de", "es"]);
        chat.press(Action::Translate);
        chat.draw();
        chat.answer();
        chat.press(Action::Into("fr"));
        assert!(!chat.shown(&chat.events[0]), "the Italian one is stale");
        chat.draw();
        assert_eq!(chat.answer(), 2);
        assert_eq!(chat.bar(), Some(TopBar { from: "en", to: "fr", phase: Phase::Translated }));
        assert_eq!(chat.prefs.translate_into.get("!r:x").map(String::as_str), Some("fr"));
        let dirs = chat.dirs();
        let other = event("!other:x", 99, EN[0]);
        let bar = chat.run.top_bar(&chat.prefs, &dirs, &other.id.scope, std::iter::once(&other));
        assert_eq!(bar.map(|b| b.to), Some("it"));
    }

    #[test]
    fn never_translate_a_language_holds_in_every_room_but_not_for_the_menu_of_a_message() {
        let mut chat = Chat::new(&EN);
        chat.install(&["opus-mt-en-it", "opus-mt-fr-en"]);
        chat.press(Action::Translate);
        chat.draw();
        chat.answer();
        chat.press(Action::Never);
        assert_eq!(chat.bar(), None);
        assert!(chat.prefs.translate_skip.contains("en") && !chat.shown(&chat.events[0]));
        chat.draw();
        assert_eq!(chat.answer(), 0);
        let dirs = chat.dirs();
        let other = event("!other:x", 99, EN[0]);
        assert_eq!(chat.run.top_bar(&chat.prefs, &dirs, &other.id.scope, std::iter::once(&other)), None);
        chat.run.choose(chat.events[0].clone());
        assert_eq!(chat.answer(), 1);
        assert!(chat.shown(&chat.events[0]));
        // The next language of the room is offered, or translated when the room is on.
        for _ in 0..3 { chat.post(FR); }
        assert_eq!(chat.bar().map(|b| b.from), Some("fr"));
        // Taken off the list, it translates again.
        chat.prefs.translate_skip.clear();
        chat.run.configure(&chat.prefs, Some("it"));
        chat.draw();
        chat.answer();
        assert!(chat.shown(&chat.events[1]));
    }

    #[test]
    fn hide_removes_the_bar_of_that_room_until_the_chat_menu_brings_it_back() {
        let mut chat = Chat::new(&EN);
        chat.install(&["opus-mt-en-it"]);
        chat.press(Action::Translate);
        chat.draw();
        chat.answer();
        chat.press(Action::Hide);
        assert_eq!(chat.bar(), None);
        assert!(chat.prefs.translate_hidden.contains("!r:x") && chat.shown(&chat.events[0]), "hiding changes nothing else");
        let dirs = chat.dirs();
        let room = chat.room();
        chat.run.show_again(&mut chat.prefs, &dirs, &room);
        assert_eq!(chat.phase(), Some(Phase::Translated));
    }

    #[test]
    fn the_choices_of_each_room_survive_a_restart() {
        let mut chat = Chat::new(&EN);
        chat.install(&["opus-mt-en-it", "opus-mt-en-fr"]);
        chat.press(Action::Into("fr"));
        chat.press(Action::Hide);
        let other = event("!other:x", 99, FR);
        let dirs = chat.dirs();
        let bar = chat.run.top_bar(&chat.prefs, &dirs, &other.id.scope, std::iter::once(&other)).unwrap();
        chat.run.press(&mut chat.prefs, &dirs, &other.id.scope, &bar, Action::Never);
        matrix_desktop::flush_writes();
        let saved = Preferences::load(&dirs);
        assert_eq!(saved.translate_rooms.iter().collect::<Vec<_>>(), ["!r:x"]);
        assert_eq!(saved.translate_into.get("!r:x").map(String::as_str), Some("fr"));
        assert_eq!(saved.translate_hidden.iter().collect::<Vec<_>>(), ["!r:x"]);
        assert_eq!(saved.translate_skip.iter().collect::<Vec<_>>(), ["fr"]);
        // A fresh start reads them.
        chat.run = Run::default();
        chat.prefs = saved;
        chat.run.configure(&chat.prefs, Some("it"));
        assert_eq!(chat.bar(), None, "hidden");
        chat.draw();
        assert_eq!(chat.answer(), 2);
        assert!(chat.shown(&chat.events[0]) && chat.run.frame().line(&chat.events[0]) == Some(Line::ShowOriginal));
    }

    #[test]
    fn back_to_originals_nothing_keeps_waiting_for_a_model() {
        let mut chat = Chat::new(&EN);
        chat.prefs.translate_rooms.insert("!r:x".into());
        chat.run.configure(&chat.prefs, Some("it"));
        chat.draw();
        let Some(Order::Translate { job, .. }) = chat.run.orders.pop() else { panic!("a job") };
        let models = MODELS.iter().filter(|m| m.id == "opus-mt-en-it").collect();
        chat.run.on_update(TranslationUpdate::Missing { job, models });
        let (dirs, room) = (chat.dirs(), chat.room());
        assert!(chat.run.bar(&dirs, &room).is_some(), "the composer asks for the model");
        chat.press(Action::Cancel);
        assert_eq!(chat.phase(), Some(Phase::Offer));
        assert_eq!(chat.run.bar(&dirs, &room), None);
        chat.run.orders.clear();
        assert_eq!(chat.answer(), 0);
    }
}
