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
fn video_play_is_an_accessible_button() {
    for size in [(1280., 800.), (436., 800.), (320., 640.)] {
        let mut v = Viewer::new(EventId::new("$v"), true, "clip".into());
        let mut actions = Vec::new();
        crate::media_cards::probe::press(vec2(size.0, size.1), Some(i18n::t("Play")), |ui| {
            actions.push(matches!(v.show(ui.ctx(), None, &[], None), Action::Open));
        });
        assert!(actions.into_iter().any(|a| a), "play must be accessible at {size:?}");
    }
}

#[test]
fn keyboard_can_reach_and_activate_video_play() {
    let ctx = crate::icons::test_context();
    let mut v = Viewer::new(EventId::new("$v"), true, "clip".into());
    let size = (1280., 800.);
    run(&mut v, None, &ctx, size, vec![]);
    for _ in 0..12 {
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        run(&mut v, None, &ctx, size, vec![key(egui::Key::Tab)]);
        if matches!(run(&mut v, None, &ctx, size, vec![key(egui::Key::Enter)]), Action::Open) { return; }
    }
    panic!("keyboard could not activate Play");
}

#[test]
fn failed_preview_keeps_open_fallback() {
    let mut v = Viewer::new(EventId::new("$v"), true, "clip".into());
    v.failed = true;
    let mut actions = Vec::new();
    crate::media_cards::probe::press(vec2(436., 800.), Some(i18n::t("Open with system app")), |ui| {
        actions.push(matches!(v.show(ui.ctx(), None, &[], None), Action::Open));
    });
    assert!(actions.into_iter().any(|a| a));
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
    v.set_video(Some((None, matrix_desktop::video_player::FullscreenView { state, muted, volume: 100, position: 2., duration: 10. })));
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
#[cfg(not(any(target_os = "ios", target_os = "macos")))]
fn non_apple_player_keeps_original_controls() {
    for size in [(1280., 800.), (436., 900.)] {
        let mut v = viewer_playing(PlayerState::Paused, false);
        let found = crate::media_cards::probe::bounds(vec2(size.0, size.1), |ui| { v.show(ui.ctx(), None, &[], None); });
        assert!(!found.iter().any(|b| b.1 == i18n::t("Fullscreen")), "non-Apple player must not offer fullscreen: {found:?}");
        let mute = found.iter().find(|b| b.1 == i18n::t("Mute")).unwrap().2;
        assert_eq!(mute.right(), size.0 - 8. - crate::metrics::button() - 16.);
        let ctx = crate::icons::test_context();
        run(&mut v, None, &ctx, size, vec![]);
        assert!(matches!(run(&mut v, None, &ctx, size, click(pos2(size.0 / 2., size.1 / 2.))), Action::None));
        assert_eq!(v.take_controls(), vec![Control::TogglePlay]);
        let area = egui::Rect::from_min_size(pos2(0., 0.), vec2(size.0, size.1));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(area), ..Default::default() }, |ui| {
            let response = ui.interact(area, ui.id().with("area"), egui::Sense::click());
            v.play_disc(ui, area, &response, &mut Action::None);
        });
        out.textures_delta.clear();
        assert!(!out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Circle(c) if c.radius >= 27. && c.center == area.center())), "paused non-Apple player must not paint the central disc");
        let ctx = crate::icons::test_context();
        let fill = found.iter().find(|b| b.1 == i18n::t("Fill screen")).unwrap().2;
        let at = pos2(fill.left() - 15., mute.center().y);
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for (step, events) in [vec![], vec![], vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)]].into_iter().enumerate() {
            let raw = egui::RawInput { screen_rect: Some(area), time: Some(step as f64 * 0.1), events, ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), None, &[], None); });
            out.textures_delta.clear();
        }
        let controls = v.take_controls();
        assert!(controls.iter().any(|c| matches!(c, Control::Seek(s) if *s > 9.)), "the old end of the seek bar must remain clickable: {controls:?}");
    }
}

#[test]
fn fullscreen_button_toggles_without_reopening_the_player() {
    for size in [(1280., 800.), (436., 900.)] {
        let mut v = viewer_playing(PlayerState::Playing, false);
        v.apple_controls = true;
        assert!(pressed(&mut v, size, i18n::t("Fullscreen")).is_empty());
        let found = crate::media_cards::probe::bounds(vec2(size.0, size.1), |ui| { v.show(ui.ctx(), None, &[], None); });
        assert!(found.iter().any(|b| b.0 && b.1 == i18n::t("Exit fullscreen")), "{size:?}: {found:?}");
        assert_eq!(v.playing.as_ref().unwrap().1.position, 2.);
        assert!(pressed(&mut v, size, i18n::t("Exit fullscreen")).is_empty());
        let found = crate::media_cards::probe::bounds(vec2(size.0, size.1), |ui| { v.show(ui.ctx(), None, &[], None); });
        assert!(found.iter().any(|b| b.0 && b.1 == i18n::t("Fullscreen")), "{size:?}: {found:?}");
    }
}

#[test]
fn fullscreen_respects_safe_area_and_zoom_in_both_orientations() {
    for (width, height, touch) in [(436., 900., true), (900., 436., true), (1280., 800., false)] {
        for zoom in [1., 1.2, 1.25, 1.5] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let ctx = crate::icons::test_context();
            ctx.enable_accesskit();
            ctx.set_zoom_factor(zoom);
            let screen = egui::Rect::from_min_size(pos2(0., 0.), vec2(width, height) / zoom);
            let safe = egui::SafeAreaInsets(egui::epaint::MarginF32 { left: 18. / zoom, right: 18. / zoom, top: 24. / zoom, bottom: 20. / zoom });
            let mut v = viewer_playing(PlayerState::Playing, false);
            v.apple_controls = true;
            for want_full in [true, false] {
                let mut at = None;
                for step in 0..7 {
                    let pos = at.unwrap_or_default();
                    let events = match step {
                        4 => vec![Event::PointerMoved(pos)],
                        5 | 6 => vec![Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: step == 5, modifiers: Default::default() }],
                        _ => vec![],
                    };
                    let raw = egui::RawInput { screen_rect: Some(screen), safe_area_insets: Some(safe), time: Some((step as f64 + if want_full { 0. } else { 10. }) * 0.1), events, ..Default::default() };
                    let mut content = screen;
                    let mut out = ctx.run_ui(raw, |ui| { content = ui.ctx().content_rect(); assert!(matches!(v.show(ui.ctx(), None, &[], None), Action::None)); });
                    out.textures_delta.clear();
                    if step == 3 {
                        let label = i18n::t(if want_full { "Fullscreen" } else { "Exit fullscreen" });
                        let nodes: Vec<_> = out.platform_output.accesskit_update.unwrap().nodes;
                        let node = nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::Button && n.label() == Some(label)).expect("fullscreen accessible button");
                        let b = node.bounds().unwrap();
                        let rect = egui::Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
                        assert!(content.contains_rect(rect), "{width}x{height} zoom {zoom}: {rect:?}, safe {content:?}");
                        for other in ["Pause", "Mute"] {
                            let b = nodes.iter().map(|(_, n)| n).find(|n| n.role() == egui::accesskit::Role::Button && n.label() == Some(i18n::t(other))).expect(other).bounds().unwrap();
                            let other_rect = egui::Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32));
                            assert!(content.contains_rect(other_rect) && !rect.intersects(other_rect), "{other}: {other_rect:?}");
                        }
                        assert!(rect.width() >= crate::mobile::target(44.) && rect.height() >= crate::mobile::target(44.));
                        at = Some(rect.center());
                    }
                }
                assert_eq!(v.fullscreen, want_full, "{width}x{height} zoom {zoom}");
                assert_eq!(v.playing.as_ref().unwrap().1.position, 2.);
                assert!(v.take_controls().is_empty());
            }
        }
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

#[test]
fn play_disc_appears_only_when_paused_while_player_exists() {
    for (state, expected) in [(PlayerState::Loading, false), (PlayerState::Playing, false), (PlayerState::Paused, true)] {
        let ctx = crate::icons::test_context();
        let mut v = viewer_playing(state, false);
        v.apple_controls = true;
        let area = egui::Rect::from_min_size(pos2(0., 0.), vec2(436., 800.));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(area), ..Default::default() }, |ui| {
            let response = ui.interact(area, ui.id().with("area"), egui::Sense::click());
            v.play_disc(ui, area, &response, &mut Action::None);
        });
        out.textures_delta.clear();
        let disc = out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Circle(c) if c.radius >= 27. && c.center == area.center()));
        assert_eq!(disc, expected, "{state:?}");
    }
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
fn a_video_without_sound_has_no_speaker_button() {
    for size in [(1280., 800.), (436., 900.)] {
        for muted in [false, true] {
            let mut v = viewer_playing(PlayerState::Paused, muted);
            v.no_sound = true;
            crate::mobile::FORCE_TOUCH.set(size.0 < 600.);
            let found = crate::media_cards::probe::bounds(vec2(size.0, size.1), |ui| { v.show(ui.ctx(), None, &[], None); });
            crate::mobile::FORCE_TOUCH.set(false);
            let names: Vec<_> = found.iter().map(|b| b.1.as_str()).collect();
            assert!(names.contains(&i18n::t("Play")) && !names.contains(&i18n::t("Mute")) && !names.contains(&i18n::t("Unmute")), "{names:?}");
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

/// One colour edge to edge: the safe-area bands of a phone take the viewer's own background, loading, failed or with a picture.
#[test]
fn background_covers_the_safe_area_bands_in_every_state() {
    let ctx = crate::icons::test_context();
    let picture = ctx.load_texture("p", egui::ColorImage::filled([4, 4], egui::Color32::RED), Default::default());
    for theme in [matrix_desktop::Theme::Dark, matrix_desktop::Theme::Day] {
        ctx.set_visuals(crate::visuals(&theme.tokens_with(matrix_desktop::Accent::Blue), theme.is_dark()));
        let fill = ctx.global_style().visuals.panel_fill;
        for (size, insets) in [(vec2(436., 900.), (59., 0., 34., 0.)), (vec2(900., 436.), (0., 59., 21., 59.))] {
            for (failed, thumbnail) in [(false, None), (true, None), (false, Some(&picture))] {
                let screen = egui::Rect::from_min_size(pos2(0., 0.), size);
                let (top, left, bottom, right) = insets;
                let safe = egui::SafeAreaInsets(egui::epaint::MarginF32 { top, left, bottom, right });
                let mut v = Viewer::new(EventId::new("$a"), false, "a.png".into());
                v.failed = failed;
                let mut shapes = vec![];
                // Two frames: a new area only measures on the first.
                for time in [0., 1.] {
                    let raw = egui::RawInput { screen_rect: Some(screen), safe_area_insets: Some(safe), time: Some(time), ..Default::default() };
                    let mut out = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), thumbnail, &[], None); });
                    out.textures_delta.clear();
                    shapes = out.shapes;
                }
                assert!(shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == fill && r.rect.contains_rect(screen) && s.clip_rect.contains_rect(screen))), "{theme:?} {size:?} failed={failed} picture={}", thumbnail.is_some());
            }
        }
    }
}

#[test]
fn a_video_heard_but_not_shown_is_never_an_empty_screen() {
    for size in [(1280., 800.), (436., 900.)] {
        let ctx = crate::icons::test_context();
        let mut v = Viewer::new(EventId::new("$v"), true, "clip".into());
        v.blind = true;
        // Playing, no poster, controls put away: the line is all there is to see.
        v.set_video(Some((None, matrix_desktop::video_player::FullscreenView { state: PlayerState::Playing, muted: false, volume: 100, position: 0., duration: 1. })));
        v.bare = true;
        let mut said = false;
        for k in 0..3 {
            let raw = egui::RawInput { time: Some(k as f64 / 60.), screen_rect: Some(egui::Rect::from_min_size(pos2(0., 0.), vec2(size.0, size.1))), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), None, &[], None); });
            out.textures_delta.clear();
            said = out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == i18n::t("Video not supported")));
        }
        assert!(said, "{size:?}");
    }
}

/// A desktop viewer over a playing video at 80%, muted or not, wired to the real player logic: the speaker's rect goes to
/// `batches`, each batch is one pass. Returns what was asked, where the slider is and the sound left (muted, volume).
fn sound_controls(muted: bool, touch: bool, batches: impl FnOnce(egui::Rect) -> Vec<Vec<Event>>) -> (Vec<Control>, Option<egui::Rect>, (bool, u8)) {
    use matrix_desktop::video_player::{Players, Surface};
    crate::mobile::FORCE_TOUCH.set(touch);
    let ctx = crate::icons::test_context();
    let tex = ctx.load_texture("volume-fixture", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default());
    let mut players = Players::new();
    players.set_start_muted(muted);
    players.set_start_volume(80);
    players.open_fullscreen("$v");
    players.loaded(Surface::Fullscreen, "$v");
    let mut v = Viewer::new(EventId::new("$v"), true, "clip".into());
    // One clock for the whole gesture: egui refuses time going backwards in the middle of a drag.
    let mut time = 0.;
    let mut frame = |v: &mut Viewer, players: &mut Players, events: Vec<Event>| {
        v.set_video(Some((Some(tex.clone()), players.fullscreen_view().expect("open"))));
        time += 1. / 60.;
        let raw = egui::RawInput { time: Some(time), screen_rect: Some(egui::Rect::from_min_size(pos2(0., 0.), vec2(1280., 800.))), events, ..Default::default() };
        ctx.run_ui(raw, |ui| { v.show(ui.ctx(), None, &[], None); }).textures_delta.clear();
        let asked = v.take_controls();
        for control in &asked {
            match control {
                Control::ToggleMute => { players.fullscreen_toggle_mute(); }
                Control::Volume(percent) => { players.fullscreen_set_volume(*percent); }
                other => panic!("the picture took the gesture: {other:?}"),
            }
        }
        asked
    };
    for _ in 0..3 { frame(&mut v, &mut players, vec![]); }
    let speaker = ctx.read_response(egui::Id::new("viewer-speaker")).expect("a speaker button").rect;
    let mut asked = Vec::new();
    for events in batches(speaker) {
        for events in [events, vec![], vec![]] { asked.extend(frame(&mut v, &mut players, events)); }
    }
    let slider = ctx.read_response(egui::Id::new("viewer-volume")).map(|r| r.rect);
    crate::mobile::FORCE_TOUCH.set(false);
    let view = players.fullscreen_view().expect("open");
    (asked, slider, (view.muted, view.volume))
}

fn button(at: egui::Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
}

#[test]
fn the_volume_slider_opens_over_the_speaker_under_the_mouse_and_never_on_touch() {
    let hover = |r: egui::Rect| vec![vec![Event::PointerMoved(r.center())]];
    let slider = sound_controls(false, false, hover).1.expect("desktop hover shows it");
    assert!(slider.height() >= 100. && slider.bottom() <= 800., "{slider:?}");
    assert_eq!(sound_controls(false, false, |_| vec![]).1, None, "away from the speaker there is none");
    assert_eq!(sound_controls(false, true, hover).1, None, "a phone has its keys");
}

#[test]
fn a_click_on_the_speaker_still_mutes_and_a_press_on_the_slider_sets_the_volume_only() {
    let (asked, _, sound) = sound_controls(false, false, |r| vec![click(r.center())]);
    assert_eq!((asked, sound), (vec![Control::ToggleMute], (true, 80)));
    let (asked, _, sound) = sound_controls(true, false, |r| vec![click(r.center())]);
    assert_eq!((asked, sound), (vec![Control::ToggleMute], (false, 80)), "unmuting brings the level back");
    // Halfway up the slider, which stands right over the speaker.
    let (asked, _, sound) = sound_controls(false, false, |r| vec![vec![Event::PointerMoved(r.center())], click(pos2(r.center().x, r.top() - 60.))]);
    assert!(matches!(asked[..], [Control::Volume(v)] if (40..=60).contains(&v)), "{asked:?}");
    assert!(!sound.0 && (40..=60).contains(&sound.1), "{sound:?}");
}

#[test]
fn a_drag_to_the_bottom_mutes_and_leaves_the_level_it_started_from() {
    let (asked, _, sound) = sound_controls(false, false, |r| {
        let x = r.center().x;
        let (mid, under) = (pos2(x, r.top() - 60.), pos2(x, r.bottom()));
        vec![vec![Event::PointerMoved(r.center())], vec![Event::PointerMoved(mid), button(mid, true)], vec![Event::PointerMoved(pos2(x, r.top() - 20.))], vec![Event::PointerMoved(under)], vec![button(under, false)]]
    });
    assert_eq!(sound, (true, 80), "{asked:?}");
}

#[test]
fn the_keyboard_reaches_the_slider_and_the_arrows_move_the_volume() {
    use matrix_desktop::video_player::FullscreenView;
    let ctx = crate::icons::test_context();
    let mut v = Viewer::new(EventId::new("$v"), true, "clip".into());
    v.set_video(Some((None, FullscreenView { state: PlayerState::Playing, muted: false, volume: 80, position: 1., duration: 5. })));
    let size = (1280., 800.);
    let key = |key| vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }];
    run(&mut v, None, &ctx, size, vec![]);
    let on_slider = (0..16).any(|_| {
        run(&mut v, None, &ctx, size, key(egui::Key::Tab));
        ctx.memory(|m| m.has_focus(egui::Id::new("viewer-volume")))
    });
    assert!(on_slider, "Tab never reached the slider");
    v.take_controls();
    for (arrow, volume) in [(egui::Key::ArrowDown, 75), (egui::Key::ArrowUp, 85)] {
        run(&mut v, None, &ctx, size, key(arrow));
        assert_eq!(v.take_controls(), vec![Control::Volume(volume)]);
        assert!(ctx.memory(|m| m.has_focus(egui::Id::new("viewer-volume"))), "the arrow stays on the slider");
    }
}
