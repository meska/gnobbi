use matrix_desktop::{DeviceVerification, PopupBody, PopupButton};
use matrix_domain::AccountId;
use matrix_engine::verification::{
    VerificationAction as Action, VerificationEvent as Event, VerificationSnapshot,
    VerificationState as State,
};

fn snapshot(state: State) -> VerificationSnapshot {
    VerificationSnapshot {
        account_id: AccountId::new(7),
        user_id: "@alice:fixture.invalid".into(),
        device_id: "PEER".into(),
        flow_id: "flow-one".into(),
        state,
        device_verified: false,
        sas_emoji: None, qr: None, peer_scans: true, peer_shows: true, target: matrix_engine::verification::VerificationTargetInfo::AnyOf(vec![]),
    }
}

#[test]
fn initiation_availability_tracks_pending_active_and_terminal_flows() {
    let mut panel = DeviceVerification::new(AccountId::new(7));
    assert!(panel.can_begin());
    assert!(panel.refresh());
    assert!(!panel.can_begin());
    let (mut sender, mut receiver) =
        matrix_engine::bounded(std::num::NonZeroUsize::new(1).unwrap());
    panel.flush(&mut sender);
    assert!(receiver.try_recv().is_ok());
    assert!(panel.can_begin());
    for state in [
        State::Waiting,
        State::Requested,
        State::Ready,
        State::Negotiating,
        State::Compare {
            decimals: (1234, 5678, 9012),
        },
        State::Confirmed,
    ] {
        panel.apply(Event::Snapshot(snapshot(state)));
        assert!(!panel.can_begin());
    }
    for state in [
        State::Cancelled,
        State::Mismatched,
        State::Failed,
        State::Verified,
    ] {
        panel.apply(Event::Snapshot(snapshot(state)));
        assert!(!panel.can_begin(), "close the outcome before beginning another flow");
    }
    panel.popup_close();
    panel.flush(&mut sender);
    assert!(matches!(receiver.try_recv(), Ok(matrix_engine::verification::VerificationCommand::Release { .. })));
    panel.flush(&mut sender);
    assert!(matches!(receiver.try_recv(), Ok(matrix_engine::verification::VerificationCommand::List { .. })), "Verified also refreshes the list");
    assert!(panel.can_begin());
}

#[test]
fn device_selection_retries_full_queue_and_ignores_foreign_account() {
    use matrix_engine::verification::{
        VerificationCommand as Command, VerificationDevice, VerificationError,
    };
    let mut panel = DeviceVerification::new(AccountId::new(7));
    panel.apply(Event::Devices {
        account_id: AccountId::new(8),
        devices: vec![VerificationDevice {
            user_id: "@other:fixture.invalid".into(),
            device_id: "WRONG".into(),
            verified: true,
            display_name: None,
            last_seen_ts: None,
            last_seen_ip: None,
        }],
    });
    assert!(panel.devices().is_empty());
    panel.apply(Event::Devices {
        account_id: AccountId::new(7),
        devices: vec![VerificationDevice {
            user_id: "@alice:fixture.invalid".into(),
            device_id: "PEER".into(),
            verified: false,
            display_name: None,
            last_seen_ts: None,
            last_seen_ip: None,
        }],
    });
    assert!(!panel.begin(5));
    assert!(panel.begin(0));
    assert!(!panel.begin(0));
    let (mut sender, mut receiver) =
        matrix_engine::bounded(std::num::NonZeroUsize::new(1).unwrap());
    assert!(
        sender
            .try_send(Command::List {
                account_id: AccountId::new(7)
            })
            .is_ok()
    );
    panel.flush(&mut sender);
    assert!(receiver.try_recv().is_ok());
    panel.flush(&mut sender);
    assert!(
        matches!(receiver.try_recv(), Ok(Command::Begin { account_id, user_id, device_id }) if account_id == AccountId::new(7) && user_id == "@alice:fixture.invalid" && device_id == "PEER")
    );
    let mut foreign = snapshot(State::Verified);
    foreign.account_id = AccountId::new(8);
    foreign.device_verified = true;
    panel.apply(Event::Snapshot(foreign));
    assert!(panel.snapshot().is_none(), "another account's snapshot is ignored");
    panel.apply(Event::Error {
        account_id: AccountId::new(7),
        error: VerificationError::Transport,
    });
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::Outcome("Verification failed"));
    panel.popup_close();
    assert!(panel.begin(0), "explicit retry after closing the error");
}

#[test]
fn refresh_and_closed_backend_are_visible_without_fabricated_trust() {
    let mut panel = DeviceVerification::new(AccountId::new(7));
    assert!(panel.refresh());
    assert!(!panel.refresh());
    let (mut sender, receiver) = matrix_engine::bounded(std::num::NonZeroUsize::new(1).unwrap());
    drop(receiver);
    panel.flush(&mut sender);
    assert!(panel.popup_view().is_none(), "a failed list refresh opens no popup");
    assert!(panel.snapshot().is_none());
    assert!(!panel.can_act(Action::Confirm));
}

#[test]
fn active_flow_cannot_be_replaced_or_confirmed_after_transport_error() {
    use matrix_engine::verification::{VerificationDevice, VerificationError};
    let mut panel = DeviceVerification::new(AccountId::new(7));
    panel.apply(Event::Devices {
        account_id: AccountId::new(7),
        devices: vec![VerificationDevice {
            user_id: "@alice:fixture.invalid".into(),
            device_id: "PEER".into(),
            verified: false,
            display_name: None,
            last_seen_ts: None,
            last_seen_ip: None,
        }],
    });
    panel.apply(Event::Snapshot(snapshot(State::Compare {
        decimals: (1111, 2222, 3333),
    })));
    assert!(
        !panel.begin(0),
        "an active SAS must be cancelled, not hidden by another request"
    );
    panel.apply(Event::Error {
        account_id: AccountId::new(7),
        error: VerificationError::Transport,
    });
    assert!(!panel.can_act(Action::Confirm));
}

#[test]
fn comparison_requires_explicit_confirmation_and_preserves_exact_target() {
    let mut panel = DeviceVerification::new(AccountId::new(7));
    assert!(!panel.act(Action::Confirm));
    panel.apply(Event::Snapshot(snapshot(State::Compare {
        decimals: (1234, 5678, 9012),
    })));
    assert!(panel.act(Action::Confirm));
    assert!(!panel.act(Action::Confirm), "one pending decision only");
    let (mut sender, mut receiver) =
        matrix_engine::bounded(std::num::NonZeroUsize::new(1).unwrap());
    panel.flush(&mut sender);
    match receiver
        .try_recv()
        .unwrap_or_else(|_| panic!("explicit decision missing"))
    {
        matrix_engine::verification::VerificationCommand::Act { target, action } => {
            assert_eq!(target.account_id, AccountId::new(7));
            assert_eq!(target.user_id, "@alice:fixture.invalid");
            assert_eq!(target.flow_id, "flow-one");
            assert_eq!(action, Action::Confirm);
        }
        _ => panic!("wrong command"),
    }
    assert!(panel.popup_view().is_none(), "enqueue is not SDK trust: nothing shows «Verificato»");
}

#[test]
fn terminal_states_are_distinct_untrusted_and_the_comparison_is_removed() {
    for (state, label) in [
        (State::Cancelled, "Verification cancelled"),
        (State::Mismatched, "The emoji don't match"),
        (State::Failed, "Verification failed"),
    ] {
        let mut panel = compare_popup(true);
        assert!(panel.act(Action::Cancel));
        panel.apply(Event::Snapshot(snapshot(state)));
        let view = panel.popup_view().unwrap();
        assert_eq!(view.body, PopupBody::Outcome(label));
        assert_eq!(view.buttons, vec![PopupButton::Ok]);
        assert!(!panel.act(Action::Confirm));
    }
}

const EMOJI: [(&str, &str); 7] = [
    ("💡", "Light Bulb"),
    ("🐱", "Cat"),
    ("🦋", "Butterfly"),
    ("🎅", "Santa"),
    ("🎧", "Headphone"),
    ("✏️", "Pencil"),
    ("✂️", "Scissors"),
];

fn compare_snapshot(emoji: bool) -> VerificationSnapshot {
    let mut s = snapshot(State::Compare { decimals: (1234, 5678, 9012) });
    s.sas_emoji = emoji.then(|| EMOJI.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect());
    s
}

/// A popup opened by a request from the other side, already comparing.
fn compare_popup(emoji: bool) -> DeviceVerification {
    let mut panel = DeviceVerification::new(AccountId::new(7));
    panel.apply(Event::Snapshot(snapshot(State::Requested)));
    panel.apply(Event::Snapshot(compare_snapshot(emoji)));
    panel
}

fn drain(panel: &mut DeviceVerification) -> Option<matrix_engine::verification::VerificationCommand> {
    let (mut sender, mut receiver) = matrix_engine::bounded(std::num::NonZeroUsize::new(1).unwrap());
    panel.flush(&mut sender);
    receiver.try_recv().ok()
}

#[test]
fn every_start_opens_the_popup_waiting_with_only_a_cancel() {
    let mut panel = DeviceVerification::new(AccountId::new(7));
    assert!(panel.popup_view().is_none());
    assert!(panel.begin_user("@bob:fixture.invalid".into()));
    let view = panel.popup_view().expect("«Verifica utente» opens the popup at once");
    assert_eq!((view.body, view.buttons), (PopupBody::Waiting, vec![PopupButton::Cancel]));
    assert_eq!(panel.popup_focused(), Some(PopupButton::Cancel), "first button focused");
    // Device «Verifica» does the same.
    let mut panel = DeviceVerification::new(AccountId::new(7));
    panel.apply(Event::Devices {
        account_id: AccountId::new(7),
        devices: vec![matrix_engine::verification::VerificationDevice {
            user_id: "@alice:fixture.invalid".into(),
            device_id: "PEER".into(),
            verified: false,
            display_name: None,
            last_seen_ts: None,
            last_seen_ip: None,
        }],
    });
    assert!(panel.begin(0));
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::Waiting);
}

#[test]
fn received_request_opens_the_popup_and_accept_or_refuse_go_through_the_sdk_actions() {
    let mut panel = DeviceVerification::new(AccountId::new(7));
    panel.apply(Event::Snapshot(snapshot(State::Requested)));
    let view = panel.popup_view().expect("a request from outside opens the popup");
    assert_eq!(view.title, "Verification request");
    assert_eq!(view.body, PopupBody::Request("@alice:fixture.invalid · PEER".into()));
    assert_eq!(view.buttons, vec![PopupButton::Accept, PopupButton::Decline]);
    assert!(panel.popup_press(PopupButton::Accept));
    assert!(matches!(drain(&mut panel), Some(matrix_engine::verification::VerificationCommand::Act { action: Action::Accept, .. })));
    // Refuse = Cancel through the SDK, and the popup is gone.
    let mut panel = DeviceVerification::new(AccountId::new(7));
    panel.apply(Event::Snapshot(snapshot(State::Requested)));
    assert!(panel.popup_press(PopupButton::Decline));
    assert!(!panel.popup_open());
    assert!(matches!(drain(&mut panel), Some(matrix_engine::verification::VerificationCommand::Act { action: Action::Cancel, .. })));
}

#[test]
fn comparison_shows_seven_emoji_with_sdk_names_or_the_numbers() {
    let panel = compare_popup(true);
    let view = panel.popup_view().unwrap();
    assert_eq!(view.buttons, vec![PopupButton::Match, PopupButton::NoMatch]);
    let PopupBody::Emoji(emoji) = view.body else { panic!("emoji expected") };
    assert_eq!(emoji.len(), 7);
    assert_eq!(emoji.iter().map(|(s, n)| (s.as_str(), n.as_str())).collect::<Vec<_>>(), EMOJI);
    assert_eq!(panel.popup_focused(), Some(PopupButton::Match));
    // The peer negotiated decimals only, or sent nothing usable: the three numbers.
    assert_eq!(compare_popup(false).popup_view().unwrap().body, PopupBody::Decimals((1234, 5678, 9012)));
    let mut empty = compare_snapshot(true);
    empty.sas_emoji = Some(vec![]);
    let mut panel = DeviceVerification::new(AccountId::new(7));
    panel.apply(Event::Snapshot(snapshot(State::Requested)));
    panel.apply(Event::Snapshot(empty));
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::Decimals((1234, 5678, 9012)));
}

#[test]
fn match_and_mismatch_are_explicit_and_send_exact_sdk_actions() {
    for (button, action) in [(PopupButton::Match, Action::Confirm), (PopupButton::NoMatch, Action::Mismatch)] {
        let mut panel = compare_popup(true);
        assert!(panel.popup_press(button));
        assert!(matches!(drain(&mut panel), Some(matrix_engine::verification::VerificationCommand::Act { action: a, target }) if a == action && target.flow_id == "flow-one"));
        // Until the SDK answers the popup waits; the buttons are gone, a second press does nothing.
        assert_eq!(panel.popup_view().unwrap().body, PopupBody::Waiting);
        assert!(!panel.popup_press(button));
    }
    // A button that is not on screen cannot be pressed.
    let mut panel = compare_popup(true);
    assert!(!panel.popup_press(PopupButton::Ok));
    assert!(!panel.popup_press(PopupButton::Accept));
}

#[test]
fn leaving_a_comparison_asks_first_and_other_states_leave_at_once() {
    // Esc / X / click outside: confirmation inside the same box, No goes back, Yes cancels through the SDK.
    for _ in 0..2 {
        let mut panel = compare_popup(true);
        assert!(panel.popup_press(PopupButton::Close));
        let ask = panel.popup_view().unwrap();
        assert_eq!((ask.title, ask.body, ask.buttons.clone()), ("Cancel the verification?", PopupBody::Empty, vec![PopupButton::Yes, PopupButton::No]));
        assert!(drain(&mut panel).is_none(), "asking cancels nothing");
        panel.popup_close(); // Esc again = back to the comparison
        assert_eq!(panel.popup_view().unwrap().buttons, vec![PopupButton::Match, PopupButton::NoMatch]);
        panel.popup_close();
        assert!(panel.popup_press(PopupButton::No));
        assert_eq!(panel.popup_view().unwrap().buttons, vec![PopupButton::Match, PopupButton::NoMatch]);
        panel.popup_close();
        assert!(panel.popup_press(PopupButton::Yes));
        assert!(!panel.popup_open());
        assert!(matches!(drain(&mut panel), Some(matrix_engine::verification::VerificationCommand::Act { action: Action::Cancel, .. })), "the SDK flow is cancelled, not left running");
    }
    // Waiting: no question, cancel and close.
    let mut panel = DeviceVerification::new(AccountId::new(7));
    panel.apply(Event::Snapshot(snapshot(State::Requested)));
    panel.apply(Event::Snapshot(snapshot(State::Ready)));
    panel.popup_close();
    assert!(!panel.popup_open());
    assert!(matches!(drain(&mut panel), Some(matrix_engine::verification::VerificationCommand::Act { action: Action::Cancel, .. })));
    // An outcome: leaving cancels nothing.
    let mut panel = compare_popup(true);
    panel.apply(Event::Snapshot(snapshot(State::Verified)));
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::Outcome("Verified"));
    panel.popup_close();
    assert!(!panel.popup_open());
    assert!(matches!(drain(&mut panel), Some(matrix_engine::verification::VerificationCommand::Release { target }) if target.flow_id == "flow-one"));
    assert!(matches!(drain(&mut panel), Some(matrix_engine::verification::VerificationCommand::List { .. })), "after the release, the device list is refreshed");
}

#[test]
fn closing_before_the_sdk_answers_cancels_the_flow_as_soon_as_it_exists() {
    let mut panel = DeviceVerification::new(AccountId::new(7));
    assert!(panel.begin_user("@bob:fixture.invalid".into()));
    assert!(drain(&mut panel).is_some()); // BeginUser sent, no snapshot yet
    panel.popup_close();
    assert!(!panel.popup_open());
    assert!(drain(&mut panel).is_none(), "no flow to cancel yet");
    panel.apply(Event::Snapshot(snapshot(State::Waiting)));
    assert!(matches!(drain(&mut panel), Some(matrix_engine::verification::VerificationCommand::Act { action: Action::Cancel, .. })));
    assert!(!panel.popup_open(), "the late snapshot does not reopen it");
}

#[test]
fn a_closed_request_stays_closed_but_a_new_one_opens() {
    let mut panel = DeviceVerification::new(AccountId::new(7));
    panel.apply(Event::Snapshot(snapshot(State::Requested)));
    panel.popup_close();
    panel.apply(Event::Snapshot(snapshot(State::Requested)));
    assert!(!panel.popup_open(), "same flow, closed by the user");
    let mut other = snapshot(State::Requested);
    other.flow_id = "flow-two".into();
    panel.apply(Event::Snapshot(other));
    assert!(panel.popup_open());
}

#[test]
fn tab_cycles_inside_the_popup_and_enter_style_press_follows_the_focus() {
    let mut panel = compare_popup(true);
    let seen: Vec<_> = (0..4).map(|_| { let f = panel.popup_focused(); panel.popup_tab(false); f }).collect();
    assert_eq!(seen, [Some(PopupButton::Match), Some(PopupButton::NoMatch), Some(PopupButton::Close), Some(PopupButton::Match)]);
    panel.popup_tab(true);
    panel.popup_tab(true);
    assert_eq!(panel.popup_focused(), Some(PopupButton::Close), "Shift+Tab wraps backwards");
    // A state change puts the focus back on the first button.
    panel.apply(Event::Snapshot(snapshot(State::Verified)));
    assert_eq!(panel.popup_focused(), Some(PopupButton::Ok));
    // Closed: nothing to focus.
    panel.popup_close();
    assert_eq!(panel.popup_focused(), None);
}

fn devices(list: &[(&str, Option<&str>)]) -> Vec<matrix_engine::verification::TargetDevice> {
    list.iter().map(|(id, name)| matrix_engine::verification::TargetDevice::new(id, *name)).collect()
}

#[test]
fn waiting_line_names_the_device_or_falls_back_to_its_id() {
    use matrix_engine::verification::{DevicePlatform, VerificationTargetInfo as Info};
    let one = |name| Info::Device(devices(&[("ABCD", name)]).remove(0));
    let (text, detail, platform) = matrix_desktop::waiting_status(&one(Some("Gnobbi (iPhone)")), "ABCD");
    assert_eq!((text.as_str(), detail.as_deref(), platform), ("Waiting for Gnobbi (iPhone)", Some("ABCD"), DevicePlatform::Ios));
    // No name: the ID is the label and is not repeated as detail.
    let (text, detail, _) = matrix_desktop::waiting_status(&one(None), "ABCD");
    assert_eq!((text.as_str(), detail), ("Waiting for ABCD", None));
    // Several devices: the names when few, else a generic line.
    let two = Info::AnyOf(devices(&[("A", Some("Phone")), ("B", None)]));
    assert_eq!(matrix_desktop::waiting_status(&two, "").0, "Waiting for Phone, B");
    let many = Info::AnyOf(devices(&[("A", None), ("B", None), ("C", None), ("D", None)]));
    assert_eq!(matrix_desktop::waiting_status(&many, "").0, "Waiting for another of your devices");
    assert_eq!(matrix_desktop::waiting_status(&Info::AnyOf(vec![]), "").0, "Waiting for another of your devices");
}

static NOW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1_000_000);

#[test]
fn recovery_key_action_appears_only_after_the_timeout_and_only_with_something_to_recover() {
    use std::sync::atomic::Ordering::Relaxed;
    let account_id = AccountId::new(7);
    let mut panel = DeviceVerification::new(account_id);
    panel.set_clock(|| NOW.load(Relaxed));
    panel.apply(Event::RecoveryDisabled { account_id, disabled: false });
    panel.apply(Event::KeysComplete { account_id, complete: false });
    own_profile(&mut panel);
    assert!(panel.begin_user("@alice:fixture.invalid".into()));
    let mut waiting = snapshot(State::Waiting);
    waiting.target = matrix_engine::verification::VerificationTargetInfo::Device(devices(&[("PEER", Some("Gnobbi (iPhone)"))]).remove(0));
    panel.apply(Event::Snapshot(waiting));
    assert!(matches!(panel.popup_view().unwrap().body, PopupBody::WaitingFor { .. }));
    NOW.fetch_add(matrix_desktop::WAIT_FALLBACK_SECS * 1000 - 1, Relaxed);
    assert_eq!(panel.popup_view().unwrap().buttons, vec![PopupButton::Cancel], "not before the timeout");
    NOW.fetch_add(1, Relaxed);
    assert_eq!(panel.popup_view().unwrap().buttons, vec![PopupButton::Cancel, PopupButton::UseRecoveryKey]);
    // Nothing to recover on the server: the action never shows.
    let mut fresh = DeviceVerification::new(account_id);
    fresh.set_clock(|| NOW.load(Relaxed));
    fresh.apply(Event::RecoveryDisabled { account_id, disabled: true });
    assert!(fresh.begin_user("@alice:fixture.invalid".into()));
    NOW.fetch_add(60_000, Relaxed);
    assert_eq!(fresh.popup_view().unwrap().buttons, vec![PopupButton::Cancel]);
    // Pressing it closes the dialog and opens the recovery one, even with «Non chiedere più».
    assert!(panel.popup_press(PopupButton::UseRecoveryKey));
    assert!(panel.popup_view().is_none());
    assert_eq!(panel.recovery_offer(true), Some(matrix_desktop::key_export::OfferKind::Enter));
    assert_eq!(panel.recovery_offer(false), Some(matrix_desktop::key_export::OfferKind::Enter));
    panel.decline_offer();
    assert_eq!(panel.recovery_offer(true), None, "the preference holds once the dialog is answered");
}

fn own_profile(panel: &mut DeviceVerification) {
    let account_id = AccountId::new(7);
    panel.apply(Event::Profile { account_id, user_id: "@alice:fixture.invalid".into(), display_name: None, device_id: Some("OWN".into()), avatar: None });
}

fn incomplete_keys(panel: &mut DeviceVerification, complete: bool) {
    let account_id = AccountId::new(7);
    own_profile(panel);
    panel.apply(Event::RecoveryDisabled { account_id, disabled: false });
    panel.apply(Event::KeysComplete { account_id, complete });
}

static LATE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1_000_000);

#[test]
fn recovery_key_action_never_shows_once_the_other_side_answered_or_for_a_received_request() {
    use std::sync::atomic::Ordering::Relaxed;
    let (mut tx, _rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(8).unwrap());
    let buttons = |p: &DeviceVerification| p.popup_view().unwrap().buttons;
    // Request we received: Ready long after, still no action.
    let mut p = DeviceVerification::new(AccountId::new(7));
    p.set_clock(|| LATE.load(Relaxed));
    incomplete_keys(&mut p, false);
    p.apply(Event::Snapshot(snapshot(State::Requested)));
    assert!(p.popup_press(PopupButton::Accept));
    p.flush(&mut tx);
    p.apply(Event::Snapshot(snapshot(State::Ready)));
    assert!(!buttons(&p).contains(&PopupButton::UseRecoveryKey));
    assert_eq!(p.fallback_in_ms(), None);
    LATE.fetch_add(60_000, Relaxed);
    assert!(!buttons(&p).contains(&PopupButton::UseRecoveryKey));
    // Request we sent: it appears while unanswered, then goes away for every later state.
    let mut p = DeviceVerification::new(AccountId::new(7));
    p.set_clock(|| LATE.load(Relaxed));
    incomplete_keys(&mut p, false);
    assert!(p.begin_user("@alice:fixture.invalid".into()));
    p.flush(&mut tx);
    LATE.fetch_add(20_000, Relaxed);
    assert_eq!(buttons(&p), vec![PopupButton::Cancel, PopupButton::UseRecoveryKey], "no snapshot yet");
    for state in [State::Ready, State::Negotiating, State::Compare { decimals: (1, 2, 3) }] {
        p.apply(Event::Snapshot(snapshot(state)));
        assert!(!buttons(&p).contains(&PopupButton::UseRecoveryKey), "{state:?}");
    }
    // After «Corrispondono» (deciding), and once Confirmed.
    assert!(p.popup_press(PopupButton::Match));
    assert!(!buttons(&p).contains(&PopupButton::UseRecoveryKey));
    p.apply(Event::Snapshot(snapshot(State::Confirmed)));
    assert!(!buttons(&p).contains(&PopupButton::UseRecoveryKey));
}

#[test]
fn recovery_key_action_never_shows_when_the_keys_are_complete() {
    use std::sync::atomic::Ordering::Relaxed;
    static T: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(5);
    let mut p = DeviceVerification::new(AccountId::new(7));
    p.set_clock(|| T.load(Relaxed));
    incomplete_keys(&mut p, true);
    assert!(p.begin_user("@alice:fixture.invalid".into()));
    T.fetch_add(60_000, Relaxed);
    assert_eq!(p.popup_view().unwrap().buttons, vec![PopupButton::Cancel]);
}

#[test]
fn verifying_another_user_names_them_and_offers_no_recovery_key() {
    use std::sync::atomic::Ordering::Relaxed;
    static T: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(5);
    let mut p = DeviceVerification::new(AccountId::new(7));
    p.set_clock(|| T.load(Relaxed));
    incomplete_keys(&mut p, false);
    assert!(p.begin_user("@bob:fixture.invalid".into()));
    T.fetch_add(60_000, Relaxed);
    assert_eq!(p.popup_view().unwrap().buttons, vec![PopupButton::Cancel], "no snapshot yet");
    let mut s = snapshot(State::Waiting);
    s.user_id = "@bob:fixture.invalid".into();
    p.apply(Event::Snapshot(s));
    let view = p.popup_view().unwrap();
    assert_eq!(view.buttons, vec![PopupButton::Cancel]);
    assert!(matches!(view.body, PopupBody::WaitingFor { ref text, detail: None, .. } if text == "Waiting for @bob:fixture.invalid"), "{:?}", view.body);
}

#[test]
fn a_target_that_is_gone_shows_one_line_and_does_not_wait() {
    let mut panel = DeviceVerification::new(AccountId::new(7));
    assert!(panel.begin_user("@alice:fixture.invalid".into()));
    panel.apply(Event::Snapshot(snapshot(State::TargetGone)));
    let view = panel.popup_view().unwrap();
    assert_eq!((view.body, view.buttons), (PopupBody::Outcome("The device is no longer available"), vec![PopupButton::Ok]));
}

#[test]
fn forced_recovery_offer_does_not_outlive_the_enter_offer() {
    use matrix_desktop::key_export::OfferKind;
    let account_id = AccountId::new(7);
    static T: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(5);
    let mut p = DeviceVerification::new(account_id);
    p.set_clock(|| T.load(std::sync::atomic::Ordering::Relaxed));
    incomplete_keys(&mut p, false);
    assert!(p.begin_user("@alice:fixture.invalid".into()));
    T.fetch_add(60_000, std::sync::atomic::Ordering::Relaxed);
    assert!(p.popup_press(PopupButton::UseRecoveryKey));
    assert_eq!(p.recovery_offer(true), Some(OfferKind::Enter));
    // The dialog went away by itself (key entered and restored), then recovery was switched off.
    p.apply(Event::KeysComplete { account_id, complete: true });
    p.apply(Event::RecoveryDisabled { account_id, disabled: true });
    assert_eq!(p.recovery_offer(true), None, "«Non chiedere più» holds");
}

#[test]
fn recovery_key_action_never_shows_in_the_qr_steps() {
    let mut p = DeviceVerification::new(AccountId::new(7));
    p.set_clock(|| 1_000_000 + 60_000);
    p.set_camera(true);
    incomplete_keys(&mut p, false);
    assert!(p.begin_user("@alice:fixture.invalid".into()));
    let no_key = |p: &DeviceVerification, what: &str| assert!(!p.popup_view().unwrap().buttons.contains(&PopupButton::UseRecoveryKey), "{what}");
    p.apply(Event::Snapshot(snapshot(State::Ready)));
    no_key(&p, "choice");
    let mut shown = snapshot(State::Ready);
    shown.qr = Some(matrix_engine::verification::QrMatrix { width: 1, dark: vec![true] });
    p.apply(Event::Snapshot(shown));
    no_key(&p, "show");
    p.apply(Event::Snapshot(snapshot(State::Ready)));
    assert!(p.popup_press(PopupButton::Scan));
    no_key(&p, "scan");
    p.apply(Event::Snapshot(snapshot(State::QrScanned)));
    no_key(&p, "scanned");
}

// Android freezes the frame loop in the background: a request from another own device (to-device, never pushed) waits in the
// event route and is applied by the first frame after the app is back. The dialog must then be open, with nothing else to do.
#[test]
fn request_waiting_while_in_the_background_opens_the_dialog_on_the_first_frame_back() {
    let mut panel = DeviceVerification::new(AccountId::new(7));
    assert!(panel.popup_view().is_none());
    panel.apply(Event::Snapshot(snapshot(State::Requested)));
    let view = panel.popup_view().expect("the dialog opens without any tap");
    assert!(matches!(view.body, PopupBody::Request(_)));
    assert_eq!(view.buttons, vec![PopupButton::Accept, PopupButton::Decline]);
    // The same request seen again (next sync) does not reopen a dialog the user closed.
    panel.popup_close();
    panel.apply(Event::Snapshot(snapshot(State::Requested)));
    assert!(panel.popup_view().is_none());
}
