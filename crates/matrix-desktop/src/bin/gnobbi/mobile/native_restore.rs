//! After the native fullscreen player closes (plain dismiss, or Picture in Picture stopped/dismissed in either order) the first frame and the
//! next ones must see the same safe area and size as before it opened, and a repaint must be asked.
//! Pure on the CT: `Insets::apply_window` (the seam `apply` goes through, window insets and width as arguments) and
//! `NativeFullscreenState::apply` (close ordering), no UIKit. Not proven here: that UIKit's window reports the real insets after the close (iPhone only).
use super::*;
use matrix_engine::native_fullscreen::{Event, NativeFullscreenState as State};

const SCREEN: (f32, f32) = (440., 956.);
const SAFE: [f32; 4] = [62., 3., 34., 4.]; // top, left, bottom, right

fn raw(size: (f32, f32), safe: Option<[f32; 4]>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size.0, size.1))),
        safe_area_insets: safe.map(|[top, left, bottom, right]| egui::SafeAreaInsets(egui::epaint::MarginF32 { top, left, bottom, right })),
        ..Default::default()
    }
}

/// What an event carries while the controller shows the video (w, h) fitted in the screen: the letterbox bars as insets, not the window's.
fn fitted((w, h): (f32, f32)) -> [f32; 4] {
    let k = (SCREEN.0 / w).min(SCREEN.1 / h);
    [(SCREEN.1 - h * k) / 2., (SCREEN.0 - w * k) / 2., (SCREEN.1 - h * k) / 2., (SCREEN.0 - w * k) / 2.]
}

/// One frame as `apply` hands it to the layout: (screen_rect size, insets). `event` = insets of a window event, `window` = UIKit's window now.
fn frame(insets: &mut Insets, size: (f32, f32), event: Option<[f32; 4]>, window: [f32; 4]) -> (egui::Vec2, egui::epaint::MarginF32) {
    let mut raw = raw(size, event);
    insets.apply_window(&mut raw, Some(window), Some(size.0 as f64));
    (raw.screen_rect.unwrap().size(), raw.safe_area_insets.unwrap().0)
}

/// Opens, closes with `events`; returns (before, 10 frames after, repaint asked). After the close the frames carry what a view under the
/// controller would report (letterbox bars as insets) while the window is the real one: the view is not the window.
fn close_with(video: (f32, f32), events: Vec<Event>) -> ((egui::Vec2, egui::epaint::MarginF32), Vec<(egui::Vec2, egui::epaint::MarginF32)>, bool) {
    let _one = KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    set_keyboard(0.);
    let mut insets = Insets::default();
    let before = frame(&mut insets, SCREEN, Some(SAFE), SAFE);
    let (state, back) = State::Playing.apply(events, || 12.);
    let after = (0..10).map(|_| frame(&mut insets, SCREEN, Some(fitted(video)), SAFE)).collect();
    (before, after, back.is_some() && state == State::Closed)
}

fn assert_restored(video: (f32, f32), events: Vec<Event>) {
    let (before, after, repaint) = close_with(video, events);
    assert!(repaint, "closing must end Closed with a position to go back to, so drive_native repaints");
    for (n, f) in after.iter().enumerate() {
        assert_eq!(f.1, before.1, "frame {n}: safe area after the close must equal the one before opening");
        assert_eq!(f.0, before.0, "frame {n}: window size after the close must equal the one before opening");
    }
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

/// A rotation: the window reports the landscape insets (sides, no top), as before the open.
#[test]
fn live_window_insets_follow_a_rotation() {
    let _one = KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    set_keyboard(0.);
    let mut insets = Insets::default();
    let landscape = frame(&mut insets, (SCREEN.1, SCREEN.0), None, [0., 62., 21., 62.]);
    assert_eq!((landscape.1.top, landscape.1.left, landscape.1.right, landscape.1.bottom), (0., 62., 62., 21.));
}
