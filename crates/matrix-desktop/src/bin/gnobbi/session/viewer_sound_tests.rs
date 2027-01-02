//! The sound of the videos: every viewer starts muted and remembers the user's choice; the bubbles always stay muted.
use super::*;
use crate::shared::Tab;
use matrix_desktop::video_backend::{Frame, Playback};
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::operations::{SharedItem, SharedKind};
use std::{cell::Cell, rc::Rc};

/// Reports what the last player was told about its sound; the cell is also how a system controller mutes it.
struct Player(Rc<Cell<Option<bool>>>);

impl Playback for Player {
    fn play(&self) {} fn pause(&self) {} fn mute(&self, m: bool) { self.0.set(Some(m)) } fn muted(&self) -> Option<bool> { self.0.get() }
    fn set_looping(&self, _: bool) {} fn seek(&self, _: f64) {} fn position(&self) -> f64 { 1. } fn duration(&self) -> f64 { 5. }
    fn playing(&self) -> bool { true } fn failed(&self) -> bool { false } fn ended(&self) -> bool { false }
    fn frame(&self) -> Option<Frame> { None }
}

/// Two videos in the room's media grid and a fake player; the cell is what that player was told about its sound.
fn grid_of_videos(s: &mut Session) -> Rc<Cell<Option<bool>>> {
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:t.invalid") };
    s.sidebar.apply_diff(matrix_engine::RoomListDiff::Upsert(Box::new(matrix_engine::RoomSummary { scope: scope.clone(), name: "R".into(), unread: 0, info: Default::default() })));
    assert!(s.sidebar.select(&scope));
    s.draft_scope = Some(scope.clone());
    let muted = Rc::new(Cell::new(None));
    let told = muted.clone();
    s.video = crate::video_ui::VideoUi::with(true, move |bytes| Box::new(move |_, key| {
        bytes.borrow().contains_key(key).then(|| Box::new(Player(told.clone())) as Box<dyn Playback>)
    }));
    let mut grid = crate::shared::State::new(scope, Tab::Videos);
    grid.items = ["$a", "$b"].map(|id| SharedItem { event_id: id.into(), kind: SharedKind::Video, sender: "@a:t.invalid".into(), sender_name: "A".into(), ts: 0, name: String::new(), size: None, duration_ms: None, url: None, thread_root: None }).into();
    grid.more = MoreHits::None;
    s.shared = Some(grid);
    muted
}

struct App { s: Session, ctx: eframe::egui::Context, muted: Rc<Cell<Option<bool>>>, preference: Option<bool> }

impl App {
    /// A session started with `preference` as the saved choice, and two videos in the room's media grid.
    fn new(preference: Option<bool>) -> Self {
        let dir = std::env::temp_dir().join(format!("gnobbi-viewer-sound-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        let muted = grid_of_videos(&mut s);
        let mut app = Self { s, ctx: crate::icons::test_context(), muted, preference };
        app.frame();
        app
    }

    /// What the app does every frame: the preference goes in (or the choice comes out), then the players run.
    fn frame(&mut self) {
        self.s.sync_viewer_muted(&mut self.preference);
        self.s.drive_video(&self.ctx);
    }

    fn stock(&mut self) { for id in ["$a", "$b"] { self.s.video.put(id, vec![1u8].into()); } }

    fn from_grid(&mut self) {
        self.stock();
        self.s.open_shared_viewer(EventId::new("$a"), true, "a.mp4".into());
        self.frame();
    }

    fn from_chat(&mut self) {
        self.stock();
        self.s.open_viewer(EventId::new("$a"), true, "a.mp4".into());
        self.frame();
    }

    fn step(&mut self, by: isize) {
        self.stock();
        self.s.step_viewer(by);
        self.frame();
    }

    fn toggle(&mut self) {
        self.s.viewer_toggle_mute();
        self.frame();
    }

    /// Muted according to the view and to the player alike.
    fn muted(&self) -> bool {
        let view = self.s.video.fullscreen().expect("a video plays").1;
        assert_eq!(self.muted.get(), Some(view.muted), "the player follows the view");
        view.muted
    }
}

fn on_each_platform(test: impl Fn()) {
    for touch in [false, true] {
        crate::mobile::FORCE_TOUCH.set(touch);
        test();
        crate::mobile::FORCE_TOUCH.set(false);
    }
}

#[test]
fn every_viewer_starts_muted_and_keeps_the_sound_chosen_across_videos_and_openings() {
    let ways: [fn(&mut App); 2] = [App::from_grid, App::from_chat];
    on_each_platform(|| {
        for (first, again) in [(ways[0], ways[1]), (ways[1], ways[0])] {
            let mut app = App::new(None);
            first(&mut app);
            assert_eq!((app.muted(), app.preference), (true, None), "nothing chosen yet, nothing saved");
            app.toggle();
            assert_eq!((app.muted(), app.preference), (false, Some(false)));
            app.step(1);
            assert!(!app.muted(), "the next video");
            app.step(-1);
            assert!(!app.muted(), "the previous one");
            for open in [first, again] {
                app.s.close_viewer();
                open(&mut app);
                assert!(!app.muted(), "opened again, with the bytes already there");
            }
            app.toggle();
            assert_eq!(app.preference, Some(true), "and the choice can be taken back");
        }
    });
}

#[test]
fn a_saved_choice_applies_after_a_restart() {
    on_each_platform(|| {
        for saved in [false, true] {
            let mut app = App::new(Some(saved));
            app.from_grid();
            assert_eq!(app.muted(), saved);
            app.s.close_viewer();
            app.from_chat();
            assert_eq!(app.muted(), saved);
        }
    });
}

#[test]
fn a_bubble_starts_muted_whatever_is_saved() {
    on_each_platform(|| {
        for saved in [None, Some(false), Some(true)] {
            let mut app = App::new(saved);
            app.stock();
            app.s.video_seen.push("$a".into());
            app.frame();
            assert_eq!(app.muted.get(), Some(true));
            assert_eq!(app.preference, saved);
        }
    });
}

/// The iOS system controller has its own sound button on the same player.
#[test]
fn the_sound_changed_by_the_system_controller_is_kept_too() {
    let mut app = App::new(None);
    app.from_chat();
    let before = app.s.viewer_muted_now();
    app.muted.set(Some(false));
    app.s.video.sync_muted();
    app.s.keep_sound_choice(before);
    app.frame();
    assert_eq!(app.preference, Some(false));
}

#[test]
fn the_sound_button_of_the_viewer_saves_the_choice() {
    let mut app = App::new(None);
    app.from_grid();
    let s = &mut app.s;
    crate::media_cards::probe::press(eframe::egui::vec2(1280., 800.), Some(i18n::t("Unmute")), |ui| s.show_viewer(ui.ctx()));
    app.frame();
    assert_eq!((app.muted(), app.preference), (false, Some(false)));
}

#[test]
fn a_video_that_is_gone_is_not_a_choice() {
    let mut app = App::new(Some(true));
    app.from_grid();
    let before = app.s.viewer_muted_now();
    app.s.video.close_fullscreen();
    app.s.keep_sound_choice(before);
    app.frame();
    assert_eq!(app.preference, Some(true));
}

/// Fit/fill is one choice for every video, from the chat or from the grid, saved like the sound.
#[test]
fn the_fill_button_saves_the_choice_and_every_video_starts_from_it() {
    on_each_platform(|| {
        let mut app = App::new(None);
        let mut saved = false;
        app.from_chat();
        for (label, want) in [("Fill screen", true), ("Fit screen", false), ("Fill screen", true)] {
            let s = &mut app.s;
            crate::media_cards::probe::press(eframe::egui::vec2(1280., 800.), Some(i18n::t(label)), |ui| s.show_viewer(ui.ctx()));
            assert!(app.s.sync_viewer_fill(&mut saved), "{label}: to be saved");
            assert_eq!(saved, want, "{label}");
        }
        // A fresh session with the saved choice: the grid viewer offers the way back at once.
        let mut app = App::new(None);
        app.s.sync_viewer_fill(&mut saved);
        app.from_grid();
        let s = &mut app.s;
        let names = crate::media_cards::probe::bounds(eframe::egui::vec2(1280., 800.), |ui| s.show_viewer(ui.ctx()));
        assert!(names.iter().any(|n| n.1 == i18n::t("Fit screen")), "{names:?}");
    });
}

/// The whole app: a shown account and a parked one, each with the grid of videos; what `logic` does with the saved choice.
struct Accounts { app: crate::App, ctx: eframe::egui::Context, window: eframe::Frame, dirs: AppDirs, _only: std::sync::MutexGuard<'static, ()> }

impl Accounts {
    fn new(name: &str) -> Self {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("gnobbi-viewer-sound-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut app = crate::App::new(Some(&dirs), dir.join("root"), None, None, false);
        let session = Session::start(&dirs, dir.join("other"), None).expect("session");
        app.parked.push(crate::Parked { root: dir.join("other"), session, recorded: false });
        grid_of_videos(app.session.as_mut().unwrap());
        grid_of_videos(&mut app.parked[0].session);
        Self { app, ctx: crate::icons::test_context(), window: eframe::Frame::_new_kittest(), dirs, _only }
    }

    fn frame(&mut self) {
        let mut out = self.ctx.run_ui(Default::default(), |ui| eframe::App::logic(&mut self.app, ui.ctx(), &mut self.window));
        out.textures_delta.clear();
    }

    /// Opens a video from the grid of that account and presses its sound button.
    fn choose(&mut self, parked: bool) {
        self.open(parked);
        let s = if parked { &mut self.app.parked[0].session } else { self.app.session.as_mut().unwrap() };
        s.viewer_toggle_mute();
        self.frame();
    }

    fn open(&mut self, parked: bool) {
        self.frame();
        let s = if parked { &mut self.app.parked[0].session } else { self.app.session.as_mut().unwrap() };
        s.video.put("$a", vec![1u8].into());
        s.open_shared_viewer(EventId::new("$a"), true, "a.mp4".into());
        self.frame();
    }

    fn saved(&self) -> Option<bool> {
        matrix_desktop::flush_writes();
        matrix_desktop::Preferences::load(&self.dirs).video_viewer_muted
    }
}

#[test]
fn the_choice_of_the_shown_account_is_written_to_the_settings() {
    let mut a = Accounts::new("saved");
    a.choose(false);
    assert_eq!(a.saved(), Some(false));
}

#[test]
fn the_fill_choice_of_a_parked_accounts_window_is_saved_and_shared() {
    let mut a = Accounts::new("parked-fill");
    a.frame();
    let s = &mut a.app.parked[0].session;
    (s.viewer_fill, s.viewer_fill_changed) = (true, Some(true));
    a.frame();
    matrix_desktop::flush_writes();
    assert!(matrix_desktop::Preferences::load(&a.dirs).video_viewer_fill);
    assert!(a.app.session.as_ref().unwrap().viewer_fill && a.app.parked[0].session.viewer_fill);
}

#[test]
fn the_window_of_a_parked_account_applies_the_saved_choice() {
    let mut a = Accounts::new("parked-applies");
    a.choose(false);
    a.open(true);
    assert!(!a.app.parked[0].session.video.fullscreen().expect("a video plays").1.muted);
}

#[test]
fn a_choice_made_for_a_parked_account_is_saved_at_once_and_never_written_again() {
    let mut a = Accounts::new("parked-saves");
    a.choose(true);
    assert_eq!(a.saved(), Some(false), "at once");
    a.choose(false);
    assert_eq!(a.saved(), Some(true), "the shown account starts from it");
    a.app.switch_to(0);
    a.frame();
    assert_eq!(a.saved(), Some(true), "nothing old comes back with the account");
}

#[test]
fn the_autoplay_switch_of_a_parked_accounts_window_is_saved_and_shared() {
    let mut a = Accounts::new("parked-autoplay");
    a.frame();
    let s = &mut a.app.parked[0].session;
    (s.autoplay, s.autoplay_changed) = (true, Some(true));
    a.frame();
    matrix_desktop::flush_writes();
    assert!(matrix_desktop::Preferences::load(&a.dirs).video_autoplay);
    assert!(a.app.session.as_ref().unwrap().autoplay && a.app.parked[0].session.autoplay);
}

#[test]
fn the_volume_chosen_is_saved_and_mute_does_not_lose_it() {
    let mut a = Accounts::new("volume");
    a.open(false);
    let s = a.app.session.as_mut().unwrap();
    s.viewer_set_volume(35);
    let view = s.video.fullscreen().unwrap().1;
    assert_eq!((view.muted, view.volume), (false, 35), "raising the volume of a muted video unmutes it");
    s.viewer_toggle_mute();
    s.viewer_toggle_mute();
    assert_eq!(s.video.fullscreen().unwrap().1.volume, 35);
    a.frame();
    matrix_desktop::flush_writes();
    assert_eq!(matrix_desktop::Preferences::load(&a.dirs).video_viewer_volume, 35);
    a.open(true);
    assert_eq!(a.app.parked[0].session.video.fullscreen().unwrap().1.volume, 35, "one choice for every account");
}
