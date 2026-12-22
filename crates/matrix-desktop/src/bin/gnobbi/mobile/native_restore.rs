//! RED plan: after the native fullscreen player closes (plain dismiss, or Picture in Picture stopped/dismissed in either order),
//! the first frame must see the same safe area and size as before it opened, and a repaint must be asked.
//! Pure on the CT: `Insets::apply_with_ratio` (cache + scaling) and `NativeFullscreenState::apply` (close ordering), no UIKit.
//! Hypothesis under test (cause still under investigation): the first frame after the close carries what UIKit reported while
//! AVKit was on screen: the size of the video fitted in the screen and zero insets.
use super::*;
use matrix_engine::native_fullscreen::{Event, NativeFullscreenState as State};

const SCREEN: (f32, f32) = (440., 956.);
const SAFE: (f32, f32, f32, f32) = (62., 3., 34., 4.); // top, left, bottom, right

fn raw(size: (f32, f32), safe: Option<(f32, f32, f32, f32)>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1))),
        safe_area_insets: safe.map(|(top, left, bottom, right)| egui::SafeAreaInsets(egui::epaint::MarginF32 { top, left, bottom, right })),
        ..Default::default()
    }
}

/// The video (w, h) fitted in the screen: what the presented controller reports as its view.
fn fitted((w, h): (f32, f32)) -> (f32, f32) {
    let k = (SCREEN.0 / w).min(SCREEN.1 / h);
    (w * k, h * k)
}

/// (screen_rect size, insets) the frame hands to the layout, with the ratio the app computes from the view width.
fn frame(insets: &mut Insets, size: (f32, f32), view_width: f64, safe: Option<(f32, f32, f32, f32)>) -> (egui::Vec2, egui::epaint::MarginF32) {
    frame_with(insets, size, view_width, safe, None)
}

/// `window`: what UIKit's window reports (size, insets) in the frames after a native close.
fn frame_with(insets: &mut Insets, size: (f32, f32), view_width: f64, safe: Option<(f32, f32, f32, f32)>, window: Option<((f32, f32), (f32, f32, f32, f32))>) -> (egui::Vec2, egui::epaint::MarginF32) {
    let mut raw = raw(size, safe);
    if let Some((size, (top, left, bottom, right))) = window { insets.restore(&mut raw, size, [top, left, bottom, right]); }
    insets.apply_with_ratio(&mut raw, uikit_ratio(size.0, view_width));
    (raw.screen_rect.unwrap().size(), raw.safe_area_insets.unwrap().0)
}

/// Opens (pre-open frame), closes with `events`, returns (before, first frame after, repaint asked).
fn close_with(video: (f32, f32), events: Vec<Event>) -> ((egui::Vec2, egui::epaint::MarginF32), (egui::Vec2, egui::epaint::MarginF32), bool) {
    let _one = KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    set_keyboard(0.);
    let mut insets = Insets::default();
    let before = frame(&mut insets, SCREEN, SCREEN.0 as f64, Some(SAFE));
    let (_, _) = State::Closed.transition(Event::OpenRequested);
    let (state, back) = State::Playing.apply(events, || 12.);
    let fit = fitted(video);
    let after = frame_with(&mut insets, fit, fit.0 as f64, Some((0., 0., 0., 0.)), Some((SCREEN, SAFE)));
    (before, after, back.is_some() && state == State::Closed)
}

fn assert_restored(video: (f32, f32), events: Vec<Event>) {
    let (before, after, repaint) = close_with(video, events);
    assert!(repaint, "closing must end Closed with a position to go back to, so drive_native repaints");
    assert_eq!(after.1, before.1, "safe area after the close must equal the one before opening");
    assert_eq!(after.0, before.0, "window size after the close must equal the one before opening");
}

const VERTICAL: (f32, f32) = (1080., 1920.);
const HORIZONTAL: (f32, f32) = (1920., 1080.);
const EXTREME_TALL: (f32, f32) = (100., 1000.);
const EXTREME_WIDE: (f32, f32) = (1000., 100.);

#[test] fn dismiss_vertical_video_restores_safe_area_and_size() { assert_restored(VERTICAL, vec![Event::Dismissed(0.)]); }
#[test] fn dismiss_horizontal_video_restores_safe_area_and_size() { assert_restored(HORIZONTAL, vec![Event::Dismissed(0.)]); }
#[test] fn dismiss_extreme_tall_video_restores_safe_area_and_size() { assert_restored(EXTREME_TALL, vec![Event::Dismissed(0.)]); }
#[test] fn dismiss_extreme_wide_video_restores_safe_area_and_size() { assert_restored(EXTREME_WIDE, vec![Event::Dismissed(0.)]); }

fn from_pip(order: [Event; 2]) -> Vec<Event> {
    let mut all = vec![Event::PipStarted];
    all.extend(order);
    all
}
#[test] fn pip_stopped_then_dismissed_restores() { assert_restored(HORIZONTAL, from_pip([Event::PipStopped(0.), Event::Dismissed(0.)])); }
#[test] fn pip_dismissed_then_stopped_restores() { assert_restored(HORIZONTAL, from_pip([Event::Dismissed(0.), Event::PipStopped(0.)])); }
#[test] fn pip_stopped_then_dismissed_restores_extreme_tall() { assert_restored(EXTREME_TALL, from_pip([Event::PipStopped(0.), Event::Dismissed(0.)])); }
#[test] fn pip_dismissed_then_stopped_restores_vertical() { assert_restored(VERTICAL, from_pip([Event::Dismissed(0.), Event::PipStopped(0.)])); }

/// Control, already green: the order of the two PiP events never changes the state machine's answer (one seek, Closed).
#[test]
fn pip_event_order_gives_one_seek_either_way() {
    for order in [[Event::PipStopped(0.), Event::Dismissed(0.)], [Event::Dismissed(0.), Event::PipStopped(0.)]] {
        let (state, back) = State::Playing.apply(from_pip(order), || 7.5);
        assert_eq!((state, back), (State::Closed, Some(7.5)));
    }
}

/// Control, already green: when UIKit does report the real facts again, the cache hands the same values back.
#[test]
fn real_facts_after_the_close_give_the_same_values() {
    let _one = KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    set_keyboard(0.);
    let mut insets = Insets::default();
    let before = frame(&mut insets, SCREEN, SCREEN.0 as f64, Some(SAFE));
    assert_eq!(frame(&mut insets, SCREEN, SCREEN.0 as f64, Some(SAFE)), before);
}
