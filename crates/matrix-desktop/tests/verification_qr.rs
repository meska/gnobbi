//! The QR ways of the verification dialog: the model offers them, queues the engine commands and falls back to the emoji.
use matrix_desktop::{DeviceVerification, PopupBody, PopupButton};
use matrix_domain::AccountId;
use matrix_engine::verification::{
    QrMatrix, VerificationAction as Action, VerificationCommand as Command, VerificationError, VerificationEvent as Event, VerificationSnapshot,
    VerificationState as State,
};

const ID: AccountId = AccountId::new(7);

fn snapshot(state: State, qr: Option<QrMatrix>) -> VerificationSnapshot {
    VerificationSnapshot {
        account_id: ID,
        user_id: "@alice:fixture.invalid".into(),
        device_id: "PEER".into(),
        flow_id: "flow-one".into(),
        state,
        device_verified: false,
        sas_emoji: None,
        qr,
        peer_scans: true,
        peer_shows: true,
        target: matrix_engine::verification::VerificationTargetInfo::AnyOf(vec![]),
    }
}

fn ready(camera: bool) -> DeviceVerification {
    let mut panel = DeviceVerification::new(ID);
    panel.set_camera(camera);
    panel.apply(Event::Snapshot(snapshot(State::Requested, None)));
    panel.apply(Event::Snapshot(snapshot(State::Ready, None)));
    panel
}

fn sent(panel: &mut DeviceVerification) -> Option<Command> {
    let (mut sender, mut receiver) = matrix_engine::bounded(std::num::NonZeroUsize::new(1).unwrap());
    panel.flush(&mut sender);
    receiver.try_recv().ok()
}

fn buttons(panel: &DeviceVerification) -> Vec<PopupButton> {
    panel.popup_view().unwrap().buttons
}

#[test]
fn ready_offers_the_code_the_camera_and_the_emoji() {
    use PopupButton::*;
    let panel = ready(true);
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::Choose);
    assert_eq!(buttons(&panel), [Show, Scan, Emoji, Cancel]);
    assert_eq!(buttons(&ready(false)), [Show, Emoji, Cancel], "no camera: nothing to scan with, the flow is not blocked");
}

#[test]
fn show_queues_show_qr_and_then_shows_the_matrix() {
    let mut panel = ready(true);
    assert!(panel.popup_press(PopupButton::Show));
    assert!(matches!(sent(&mut panel), Some(Command::Act { action: Action::ShowQr, .. })));
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::Waiting);
    let qr = QrMatrix { width: 2, dark: vec![true, false, false, true] };
    panel.apply(Event::Snapshot(snapshot(State::Ready, Some(qr.clone()))));
    let view = panel.popup_view().unwrap();
    assert_eq!(view.body, PopupBody::ShowQr(qr));
    assert!(view.buttons.contains(&PopupButton::Scan) && !view.buttons.contains(&PopupButton::Show));
}

#[test]
fn scanning_sends_the_bytes_of_the_code_once() {
    let mut panel = ready(true);
    assert!(!panel.scan_bytes(vec![1]), "not scanning yet");
    assert!(panel.popup_press(PopupButton::Scan));
    assert!(panel.scanning());
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::Scan);
    assert!(panel.scan_bytes(vec![1, 2, 3]));
    assert!(!panel.scanning());
    match sent(&mut panel) {
        Some(Command::ScanQr { bytes, target }) => assert_eq!((bytes, target.flow_id), (vec![1, 2, 3], "flow-one".to_owned())),
        _ => panic!("ScanQr expected"),
    }
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::Waiting);
}

#[test]
fn a_camera_is_needed_to_scan() {
    let mut panel = ready(false);
    assert!(!panel.popup_press(PopupButton::Scan));
    assert!(!panel.scanning());
}

#[test]
fn closing_the_camera_goes_back_to_the_choice() {
    let mut panel = ready(true);
    panel.popup_press(PopupButton::Scan);
    panel.scan_cancelled();
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::Choose);
}

#[test]
fn a_wrong_code_offers_the_emoji_and_keeps_the_flow() {
    let mut panel = ready(true);
    panel.popup_press(PopupButton::Scan);
    panel.scan_bytes(vec![9]);
    sent(&mut panel);
    panel.apply(Event::Error { account_id: ID, error: VerificationError::InvalidQr });
    let view = panel.popup_view().unwrap();
    assert_eq!((view.body, view.buttons), (PopupBody::InvalidQr, vec![PopupButton::Emoji, PopupButton::Ok]));
    // «OK» goes back to the choice; the flow is alive.
    assert!(panel.popup_press(PopupButton::Ok));
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::Choose);
    // A picture without a code is the same.
    panel.popup_press(PopupButton::Scan);
    panel.scan_failed();
    assert_eq!(panel.popup_view().unwrap().body, PopupBody::InvalidQr);
    // «Confronta emoji» starts the SAS.
    assert!(panel.popup_press(PopupButton::Emoji));
    assert!(matches!(sent(&mut panel), Some(Command::Act { action: Action::StartSas, .. })));
}

#[test]
fn the_other_device_scanning_asks_for_a_confirmation() {
    let mut panel = ready(true);
    panel.apply(Event::Snapshot(snapshot(State::QrScanned, None)));
    let view = panel.popup_view().unwrap();
    assert_eq!((view.body, view.buttons), (PopupBody::Scanned, vec![PopupButton::Yes, PopupButton::No]));
    assert!(panel.popup_press(PopupButton::Yes));
    assert!(matches!(sent(&mut panel), Some(Command::Act { action: Action::ConfirmQrScan, .. })));
}

#[test]
fn no_cancels_the_flow_behind_a_scanned_code() {
    let mut panel = ready(true);
    panel.apply(Event::Snapshot(snapshot(State::QrScanned, None)));
    assert!(panel.popup_press(PopupButton::No));
    assert!(!panel.popup_open());
    assert!(matches!(sent(&mut panel), Some(Command::Act { action: Action::Cancel, .. })));
}

/// A pair without cross-signing keys cannot make a code (the engine answers `InvalidState`): back to the choice, the emoji still offered.
#[test]
fn a_code_that_cannot_be_made_keeps_the_flow_and_the_emoji() {
    let mut panel = ready(true);
    assert!(panel.popup_press(PopupButton::Show));
    assert!(matches!(sent(&mut panel), Some(Command::Act { action: Action::ShowQr, .. })));
    panel.apply(Event::Error { account_id: ID, error: VerificationError::InvalidState });
    let view = panel.popup_view().unwrap();
    assert_ne!(view.body, PopupBody::Outcome("Verification failed".into()), "the flow is still usable");
    assert!(view.buttons.contains(&PopupButton::Emoji));
}

fn ready_with(peer_scans: bool, peer_shows: bool, camera: bool) -> DeviceVerification {
    let mut panel = DeviceVerification::new(ID);
    panel.set_camera(camera);
    for state in [State::Requested, State::Ready] {
        let mut s = snapshot(state, None);
        (s.peer_scans, s.peer_shows) = (peer_scans, peer_shows);
        panel.apply(Event::Snapshot(s));
    }
    panel
}

#[test]
fn a_peer_that_cannot_read_a_code_is_not_offered_to_show_one() {
    let panel = ready_with(false, true, true);
    assert_eq!(buttons(&panel), vec![PopupButton::Scan, PopupButton::Emoji, PopupButton::Cancel]);
}

#[test]
fn a_peer_that_cannot_show_a_code_is_not_offered_the_camera() {
    let panel = ready_with(true, false, true);
    assert_eq!(buttons(&panel), vec![PopupButton::Show, PopupButton::Emoji, PopupButton::Cancel]);
}
