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

#[test]
fn closing_positions_zero_end_and_garbage() {
    // 0 = closed at the very start; the end of a clip comes through unchanged; NaN/negative/infinite read at the close become 0.
    for (read, want) in [(0.0, 0.0), (125.0, 125.0), (f64::NAN, 0.0), (-3.0, 0.0), (f64::INFINITY, 0.0)] {
        assert_eq!(Playing.apply([Event::Dismissed(0.0)], || read), (Closed, Some(want)));
        assert_eq!(PictureInPicture.apply([Event::PipStopped(0.0)], || read), (Closed, Some(want)));
    }
}

#[test]
fn close_during_pip_ignores_later_events_and_reads_position_once() {
    let reads = std::cell::Cell::new(0);
    let read = || { reads.set(reads.get() + 1); 5.0 };
    // Closed by the PiP window, then a stray Dismissed/PipStopped/Restore in the same frame: nothing more happens.
    assert_eq!(PictureInPicture.apply([Event::PipStopped(0.0), Event::Dismissed(0.0), Event::PipStopped(0.0)], &read), (Closed, Some(5.0)));
    assert_eq!(reads.get(), 1);
}

#[test]
fn events_after_closed_or_while_opening_do_nothing() {
    // apply() reads the position for any closing event, even an ignored one: harmless, the result is None.
    let never = || 1.0;
    assert_eq!(Closed.apply([Event::Dismissed(0.0), Event::PipStopped(0.0), Event::RestoreFromPip, Event::PipStarted], never), (Closed, None));
    assert_eq!(NativeFullscreenState::Opening.apply([Event::PipStopped(0.0), Event::PipStarted, Event::RestoreFromPip], never), (NativeFullscreenState::Opening, None));
}

#[test]
fn player_that_cannot_start_falls_back_and_stays_closed() {
    let (state, outcome) = Closed.transition(Event::OpenRequested);
    assert_eq!((state, outcome), (NativeFullscreenState::Opening, Outcome::None));
    assert_eq!(state.transition(Event::Failed), (Closed, Outcome::Fallback));
    // Failed while playing is not a fallback: the controller is already up.
    assert_eq!(Playing.transition(Event::Failed), (Playing, Outcome::None));
}

#[test]
fn dismissed_while_opening_returns_to_viewer() {
    assert_eq!(NativeFullscreenState::Opening.apply([Event::Dismissed(0.0)], || 0.0), (Closed, Some(0.0)));
}

use matrix_engine::native_fullscreen::{resume_position, viewer_drives_player, ALLOWS_PIP};

#[test]
fn one_player_at_a_time_the_viewer_commands_only_when_native_is_closed() {
    assert!(viewer_drives_player(Closed));
    for state in [NativeFullscreenState::Opening, Playing, PictureInPicture] {
        assert!(!viewer_drives_player(state));
    }
}

#[test]
fn picture_in_picture_is_hidden() {
    assert!(!ALLOWS_PIP);
}

#[test]
fn a_pip_that_was_already_active_closes_to_the_in_app_viewer_once() {
    // Native closed from PiP: one seek, then the viewer drives again and nothing reopens by itself.
    let (state, back) = frame(PictureInPicture, &[Event::PipStopped(0.0), Event::PipStopped(0.0), Event::Dismissed(0.0)]);
    assert_eq!((state, back), (Closed, Some(9.0)));
    assert!(viewer_drives_player(state));
}

#[test]
fn the_viewer_resumes_where_the_native_player_stopped_and_restarts_after_the_end() {
    assert_eq!(resume_position(42.5, 100.0), 42.5);
    assert_eq!(resume_position(0.0, 100.0), 0.0);
    // Closed on the last frame: the next Play starts over, it does not sit at the end.
    assert_eq!(resume_position(100.0, 100.0), 0.0);
    assert_eq!(resume_position(99.9, 100.0), 0.0);
    assert_eq!(resume_position(5.0, 0.0), 5.0);
}

// QA edge cases of the iOS fullscreen hand-over (open/close cycles, positions, one player).
mod fullscreen_edges {
    use super::*;
    use matrix_engine::native_fullscreen::{resume_position, viewer_drives_player};

    /// One open from the viewer's Fullscreen icon, then a close at `at`; returns where the viewer resumes.
    fn cycle(duration: f64, at: f64) -> f64 {
        let (s, _) = Closed.transition(Event::OpenRequested);
        let (s, _) = s.transition(Event::Started);
        assert!(!viewer_drives_player(s), "viewer must not command the player while AVKit is up");
        let (s, back) = s.apply([Event::Dismissed(0.)], || at);
        assert!(viewer_drives_player(s));
        resume_position(back.expect("a close always goes back"), duration)
    }

    #[test]
    fn repeated_open_close_never_drifts_or_sticks() {
        for _ in 0..1000 { assert_eq!(cycle(100., 12.5), 12.5); }
    }

    #[test]
    fn position_zero_paused_start_and_end() {
        assert_eq!(cycle(100., 0.), 0.);
        assert_eq!(cycle(100., 100.), 0.);
        assert_eq!(cycle(100., 99.8), 0.);
        assert_eq!(cycle(100., 99.0), 99.0);
    }

    #[test]
    fn unknown_duration_while_buffering_keeps_position() {
        for d in [0., -1., f64::NAN] { assert_eq!(cycle(d, 7.), 7.); }
    }

    #[test]
    fn garbage_player_position_resumes_at_zero() {
        for at in [f64::NAN, f64::INFINITY, -3.] { assert_eq!(cycle(100., at), 0.); }
    }

    #[test]
    fn a_second_open_request_while_native_is_up_is_ignored() {
        let (s, _) = Closed.transition(Event::OpenRequested);
        let (s, _) = s.transition(Event::Started);
        assert_eq!(s.transition(Event::OpenRequested), (s, Outcome::None));
    }

    #[test]
    fn pip_events_that_cannot_arrive_still_end_closed_and_driving() {
        let (s, back) = frame(Closed, &[Event::PipStarted, Event::PipStopped(0.), Event::RestoreFromPip]);
        assert_eq!((s, back), (Closed, None));
        assert!(viewer_drives_player(s));
    }
}
