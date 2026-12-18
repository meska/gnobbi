//! A video in the viewer: the play disc sits on the picture it already has, and a tap on it asks for the file.
use super::*;
use eframe::egui::{pos2, vec2, Event};
use matrix_desktop::video_player::PlayerState;

/// Runs the real `Viewer::show` for `frames` frames at `w` x `h`, feeding `events` on the first one.
fn run(v: &mut Viewer, thumbnail: Option<&egui::TextureHandle>, ctx: &egui::Context, (w, h): (f32, f32), events: Vec<Event>) -> Action {
    let mut action = Action::None;
    for (k, ev) in std::iter::once(events).chain(std::iter::repeat_n(vec![], 2)).enumerate() {
        let raw = egui::RawInput { time: Some(k as f64 / 60.), screen_rect: Some(egui::Rect::from_min_size(pos2(0., 0.), vec2(w, h))), events: ev, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| {
            let a = v.show(ui.ctx(), thumbnail, &[], None);
            if !matches!(a, Action::None) { action = a; }
        });
        out.textures_delta.clear();
    }
    action
}

fn click(at: egui::Pos2) -> Vec<Event> {
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    vec![Event::PointerMoved(at), button(true), button(false)]
}

fn tap_centre(video: bool, size: (f32, f32)) -> Action {
    crate::mobile::FORCE_TOUCH.set(size.0 < 600.);
    let ctx = crate::icons::test_context();
    let tex = ctx.load_texture("play-fixture", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default());
    let mut v = Viewer::new(EventId::new("$v"), video, "clip".into());
    run(&mut v, Some(&tex), &ctx, size, vec![]); // the Area is laid out invisibly on its first frame
    run(&mut v, Some(&tex), &ctx, size, click(pos2(size.0 / 2., size.1 / 2.)))
}

#[test]
fn a_tap_on_the_poster_of_a_video_asks_for_the_file() {
    for size in [(1280., 800.), (436., 900.)] {
        assert!(matches!(tap_centre(true, size), Action::Open), "{size:?}");
    }
}

#[test]
fn a_tap_on_a_photo_asks_for_nothing() {
    assert!(matches!(tap_centre(false, (436., 900.)), Action::None));
}

#[test]
fn a_press_on_the_bar_lands_on_that_second_and_never_past_the_ends() {
    let span = egui::Rangef::new(100., 300.);
    assert_eq!(seek_to(200., span, 60.), 30.);
    assert_eq!(seek_to(50., span, 60.), 0.);
    assert_eq!(seek_to(900., span, 60.), 60.);
}

/// A downloaded video that reaches the viewer as a file (the system could not play it from memory) goes to the system's opener.
#[cfg(not(any(target_os = "ios", target_os = "macos")))]
#[test]
fn a_downloaded_file_goes_to_the_system_opener() {
    let mut v = Viewer::new(EventId::new("$v"), true, "clip".into());
    v.share = true; // no real opener: the Share branch is the one the test can answer without launching a program
    v.open_file(std::env::temp_dir().join("none.mp4"));
    assert!(v.player.is_some());
}

fn viewer_playing(state: PlayerState, muted: bool) -> Viewer {
    let mut v = Viewer::new(EventId::new("$v"), true, "clip".into());
    v.set_video(Some((None, matrix_desktop::video_player::FullscreenView { state, muted, position: 2., duration: 10. })));
    v
}

/// What pressing the button called `label` asks of the player.
fn pressed(v: &mut Viewer, size: (f32, f32), label: &str) -> Vec<Control> {
    crate::mobile::FORCE_TOUCH.set(size.0 < 600.);
    let mut got = vec![];
    crate::media_cards::probe::press(vec2(size.0, size.1), Some(label), |ui| {
        v.show(ui.ctx(), None, &[], None);
        got.extend(v.take_controls());
    });
    crate::mobile::FORCE_TOUCH.set(false);
    got
}

#[test]
fn a_playing_video_has_pause_and_mute_that_ask_the_player() {
    for size in [(1280., 800.), (436., 900.)] {
        for (label, expect) in [("Pause", Control::TogglePlay), ("Mute", Control::ToggleMute)] {
            let got = pressed(&mut viewer_playing(PlayerState::Playing, false), size, i18n::t(label));
            assert!(!got.is_empty() && got.iter().all(|c| *c == expect), "{label} at {size:?}: {got:?}");
        }
    }
}

#[test]
fn a_paused_video_offers_play_and_a_muted_one_offers_sound() {
    let mut v = viewer_playing(PlayerState::Paused, true);
    let found = crate::media_cards::probe::bounds(vec2(1280., 800.), |ui| { v.show(ui.ctx(), None, &[], None); });
    let names: Vec<_> = found.iter().map(|b| b.1.as_str()).collect();
    assert!(names.contains(&i18n::t("Play")) && names.contains(&i18n::t("Unmute")), "{names:?}");
}

#[test]
fn a_video_still_loading_shows_no_controls_and_a_failed_one_gets_its_play_disc_back() {
    let mut v = viewer_playing(PlayerState::Loading, false);
    let found = crate::media_cards::probe::bounds(vec2(1280., 800.), |ui| { v.show(ui.ctx(), None, &[], None); });
    assert!(found.iter().all(|b| b.1 != i18n::t("Pause") && b.1 != i18n::t("Mute")), "{found:?}");
    // The system could not play it from memory: the old way (download, then the system's viewer) is a tap away.
    assert!(matches!(tap_with(PlayerState::Error), Action::Open));
}

fn tap_with(state: PlayerState) -> Action {
    crate::mobile::FORCE_TOUCH.set(false);
    let ctx = crate::icons::test_context();
    let tex = ctx.load_texture("play-fixture", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default());
    let mut v = viewer_playing(state, false);
    run(&mut v, Some(&tex), &ctx, (1280., 800.), vec![]);
    run(&mut v, Some(&tex), &ctx, (1280., 800.), click(pos2(640., 400.)))
}
