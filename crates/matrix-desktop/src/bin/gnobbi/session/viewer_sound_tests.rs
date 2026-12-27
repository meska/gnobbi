//! The sound of the videos: the viewer opened from the media grid remembers the user's choice, the bubbles always start muted
//! and never change it, and the viewer opened from the chat keeps each platform's default.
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

struct App { s: Session, ctx: eframe::egui::Context, muted: Rc<Cell<Option<bool>>>, preference: Option<bool> }

impl App {
    /// A session started with `preference` as the saved choice, and two videos in the room's media grid.
    fn new(preference: Option<bool>) -> Self {
        let dir = std::env::temp_dir().join(format!("gnobbi-viewer-sound-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:t.invalid") };
        s.draft_scope = Some(scope.clone());
        let muted = Rc::new(Cell::new(None));
        let told = muted.clone();
        s.video = crate::video_ui::VideoUi::with(true, move |bytes| Box::new(move |key| {
            bytes.borrow().contains_key(key).then(|| Box::new(Player(told.clone())) as Box<dyn Playback>)
        }));
        let mut grid = crate::shared::State::new(scope, Tab::Videos);
        grid.items = ["$a", "$b"].map(|id| SharedItem { event_id: id.into(), kind: SharedKind::Video, sender: "@a:t.invalid".into(), sender_name: "A".into(), ts: 0, name: String::new(), size: None, duration_ms: None, url: None, thread_root: None }).into();
        grid.more = MoreHits::None;
        s.shared = Some(grid);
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

fn on_each_platform(test: impl Fn(bool)) {
    for touch in [false, true] {
        crate::mobile::FORCE_TOUCH.set(touch);
        // The default of today: muted on phones, with sound on desktop.
        test(touch);
        crate::mobile::FORCE_TOUCH.set(false);
    }
}

#[test]
fn the_grid_viewer_keeps_the_sound_chosen_across_videos_and_openings() {
    on_each_platform(|default| {
        let mut app = App::new(None);
        app.from_grid();
        assert_eq!((app.muted(), app.preference), (default, None), "nothing chosen yet, nothing saved");
        app.toggle();
        assert_eq!((app.muted(), app.preference), (!default, Some(!default)));
        app.step(1);
        assert_eq!(app.muted(), !default, "the next video");
        app.step(-1);
        assert_eq!(app.muted(), !default, "the previous one");
        app.s.close_viewer();
        app.from_grid();
        assert_eq!(app.muted(), !default, "opened again, with the bytes already there");
        app.toggle();
        assert_eq!(app.preference, Some(default), "and the choice can be taken back");
    });
}

#[test]
fn a_saved_choice_applies_after_a_restart() {
    on_each_platform(|default| {
        let mut app = App::new(Some(!default));
        app.from_grid();
        assert_eq!(app.muted(), !default);
    });
}

#[test]
fn a_bubble_starts_muted_and_the_chat_viewer_keeps_the_default_without_touching_the_choice() {
    on_each_platform(|default| {
        for saved in [None, Some(false), Some(true)] {
            let mut app = App::new(saved);
            app.stock();
            app.s.video_seen.push("$a".into());
            app.frame();
            assert_eq!(app.muted.get(), Some(true), "the bubble, whatever is saved");
            assert_eq!(app.preference, saved);
            app.from_chat();
            assert_eq!(app.muted(), default);
            app.toggle();
            assert_eq!(app.preference, saved);
            app.s.close_viewer();
            app.from_chat();
            assert_eq!(app.muted(), default);
        }
    });
}

/// The iOS system controller has its own sound button on the same player.
#[test]
fn the_sound_changed_by_the_system_controller_is_kept_too() {
    let mut app = App::new(None);
    app.from_grid();
    let before = app.s.viewer_muted_now();
    app.muted.set(Some(true));
    app.s.video.sync_muted();
    app.s.keep_sound_choice(before);
    app.frame();
    assert_eq!(app.preference, Some(true));
}
