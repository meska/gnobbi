use matrix_engine::native_fullscreen::{Event, NativeFullscreenState, Outcome};

#[test]
fn opens_and_starts() {
    let (state, outcome) = NativeFullscreenState::Closed.transition(Event::OpenRequested);
    assert_eq!((state, outcome), (NativeFullscreenState::Opening, Outcome::None));
    let (state, outcome) = state.transition(Event::Started);
    assert_eq!((state, outcome), (NativeFullscreenState::Playing, Outcome::None));
}

#[test]
fn dismiss_returns_position_once() {
    let (state, outcome) = NativeFullscreenState::Playing.transition(Event::Dismissed(42.5));
    assert_eq!((state, outcome), (NativeFullscreenState::Closed, Outcome::Seek(42.5)));
    assert_eq!(state.transition(Event::Dismissed(55.0)), (state, Outcome::None));
}

#[test]
fn pip_dismiss_and_restore_keep_position() {
    let (pip, _) = NativeFullscreenState::Playing.transition(Event::PipStarted);
    assert_eq!(pip, NativeFullscreenState::PictureInPicture);
    assert_eq!(pip.transition(Event::Dismissed(3.0)), (NativeFullscreenState::Closed, Outcome::Seek(3.0)));
    let (restored, _) = pip.transition(Event::RestoreFromPip);
    assert_eq!(restored, NativeFullscreenState::Playing);
    assert_eq!(restored.transition(Event::Dismissed(4.0)), (NativeFullscreenState::Closed, Outcome::Seek(4.0)));
}

#[test]
fn failed_start_or_timeout_falls_back_once() {
    let (state, result) = NativeFullscreenState::Opening.transition(Event::Failed);
    assert_eq!((state, result), (NativeFullscreenState::Closed, Outcome::Fallback));
    assert_eq!(state.transition(Event::Failed), (state, Outcome::None));
}

#[test]
fn duplicate_open_is_ignored_in_every_active_state() {
    for state in [NativeFullscreenState::Opening, NativeFullscreenState::Playing, NativeFullscreenState::PictureInPicture] {
        assert_eq!(state.transition(Event::OpenRequested), (state, Outcome::None));
    }
}

#[test]
fn invalid_times_are_zero() {
    for time in [f64::NAN, -1.0, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(NativeFullscreenState::Playing.transition(Event::Dismissed(time)), (NativeFullscreenState::Closed, Outcome::Seek(0.0)));
    }
}

use NativeFullscreenState::{Closed, PictureInPicture, Playing};

fn frame(state: NativeFullscreenState, events: &[Event]) -> (NativeFullscreenState, Option<f64>) {
    state.apply(events.iter().copied(), || 9.0)
}

#[test]
fn restore_then_pip_stopped_in_one_frame_stays_open() {
    assert_eq!(frame(PictureInPicture, &[Event::RestoreFromPip, Event::PipStopped(0.0)]), (Playing, None));
    assert_eq!(frame(Playing, &[Event::PipStarted, Event::RestoreFromPip, Event::PipStopped(0.0)]), (Playing, None));
}

#[test]
fn pip_started_and_stopped_in_one_frame_closes_with_position() {
    assert_eq!(frame(Playing, &[Event::PipStarted, Event::PipStopped(0.0)]), (Closed, Some(9.0)));
    assert_eq!(frame(Playing, &[Event::PipStopped(0.0)]), (Playing, None));
}

#[test]
fn return_position_is_read_when_closing_not_before() {
    let reads = std::cell::Cell::new(0);
    let read = || { reads.set(reads.get() + 1); 77.0 };
    assert_eq!(Playing.apply([Event::PipStarted, Event::RestoreFromPip], &read), (Playing, None));
    assert_eq!(reads.get(), 0);
    assert_eq!(Playing.apply([Event::Dismissed(1.0)], &read), (Closed, Some(77.0)));
}
