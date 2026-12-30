//! SDK SAS verification. Backend runtime only; never log snapshots or SAS values.
use matrix_domain::AccountId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationError {
    InvalidTarget,
    LoggedOut,
    UnknownDevice,
    Transport,
    InvalidState,
    UnknownFlow,
    WrongScope,
    Busy,
    InvalidName,
    /// Scanned bytes that are not a verification QR code, or not for this flow.
    InvalidQr,
}

/// What «Modifica profilo» does with the picture; the path is read once by the engine and never logged.
#[derive(Debug, Clone, PartialEq)]
pub enum ProfileAvatar {
    Keep,
    Remove,
    Set(std::path::PathBuf),
}

/// Why a remote device could not be signed out. One-line user messages live in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceDeleteError {
    /// This session: use logout instead.
    CurrentDevice,
    InvalidTarget,
    LoggedOut,
    /// Server offers no m.login.password flow (SSO/OIDC): "Non disponibile con questo account".
    Unavailable,
    WrongPassword,
    Rejected,
    Transport,
}

/// Why the account password could not be changed. One-line user messages live in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordChangeError {
    LoggedOut,
    /// Server offers no m.login.password flow (SSO/OIDC).
    Unavailable,
    WrongPassword,
    /// The server refuses the new password (too weak, policy): trying again with the same input does not help.
    Rejected,
    /// 429: wait a moment.
    RateLimited,
    /// No answer from the server.
    NoConnection,
    Failed,
}

/// What the Email page asks of the flow.
#[cfg(feature = "sdk")]
#[derive(Debug)]
pub enum EmailCommand {
    Refresh,
    Add(String),
    Resend,
    /// «I confirmed», with the account password (UIA).
    Confirm(DevicePassword),
    Cancel,
    Remove(String),
}

/// Password typed by the user for one call. Wiped on drop; Debug never prints it.
// The inner value is read only by the SDK adapter.
#[cfg_attr(not(feature = "sdk"), allow(dead_code))]
pub struct DevicePassword(pub(crate) zeroize::Zeroizing<String>);
impl DevicePassword {
    pub fn new(password: String) -> Self {
        Self(zeroize::Zeroizing::new(password))
    }
}
impl std::fmt::Debug for DevicePassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DevicePassword(..)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationAction {
    Accept,
    StartSas,
    /// Ready only: build the QR code the other device scans (`m.qr_code.show.v1`).
    ShowQr,
    /// The other device scanned our code: the user confirms it was them (`m.reciprocate.v1`).
    ConfirmQrScan,
    AcceptSas,
    Confirm,
    Cancel,
    Mismatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationState {
    Waiting,
    Requested,
    Ready,
    Negotiating,
    /// Our QR code was scanned by the other device; waiting for `ConfirmQrScan`.
    QrScanned,
    Compare { decimals: (u16, u16, u16) },
    Confirmed,
    Verified,
    Cancelled,
    Mismatched,
    Failed,
    /// The device we asked is no longer known (signed out or deleted): nobody will answer.
    TargetGone,
}

impl VerificationState {
    pub fn is_final(self) -> bool {
        matches!(self, Self::Verified | Self::Cancelled | Self::Mismatched | Self::Failed | Self::TargetGone)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevicePlatform {
    Ios,
    Android,
    Web,
    Desktop,
    Unknown,
}

/// Best-effort guess from the free-text device name, only to pick an icon.
pub fn platform_from_name(name: &str) -> DevicePlatform {
    let n = name.to_lowercase();
    let has = |keys: &[&str]| keys.iter().any(|k| n.contains(k));
    if has(&["iphone", "ipad", "ios"]) {
        DevicePlatform::Ios
    } else if has(&["android"]) {
        DevicePlatform::Android
    } else if has(&["firefox", "chrome", "safari", "edge", "web", "browser"]) {
        DevicePlatform::Web
    } else if has(&["macos", "mac", "windows", "linux", "desktop", "ubuntu"]) {
        DevicePlatform::Desktop
    } else {
        DevicePlatform::Unknown
    }
}

/// Display name, or the device ID when the name is absent or blank.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetDevice {
    pub label: String,
    pub platform: DevicePlatform,
}

impl TargetDevice {
    pub fn new(device_id: &str, name: Option<&str>) -> Self {
        match name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => Self { label: n.to_owned(), platform: platform_from_name(n) },
            None => Self { label: device_id.to_owned(), platform: DevicePlatform::Unknown },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerificationTargetInfo {
    /// A specific device: «In attesa di <label>».
    Device(TargetDevice),
    /// Request to the whole identity: any of these (possibly empty → «un altro tuo dispositivo»).
    AnyOf(Vec<TargetDevice>),
    /// The requested device is no longer in the SDK's device list.
    Gone,
}

/// `known` is (device_id, display_name) of the user's devices without this session.
pub fn target_info(device_id: Option<&str>, known: &[(String, Option<String>)]) -> VerificationTargetInfo {
    let dev = |(id, name): &(String, Option<String>)| TargetDevice::new(id, name.as_deref());
    match device_id {
        Some(id) => known
            .iter()
            .find(|(k, _)| k == id)
            .map_or(VerificationTargetInfo::Gone, |d| VerificationTargetInfo::Device(dev(d))),
        None => VerificationTargetInfo::AnyOf(known.iter().map(dev).collect()),
    }
}

/// Identifiers and comparison values are private UI data, not diagnostics.
#[derive(Clone, PartialEq, Eq)]
pub struct VerificationSnapshot {
    pub account_id: AccountId,
    pub user_id: String,
    pub device_id: String,
    pub flow_id: String,
    pub state: VerificationState,
    /// SDK device trust, distinct from completion of this particular flow.
    pub device_verified: bool,
    /// Seven (symbol, SDK description) pairs while comparing; `None` if the peer negotiated only
    /// decimals. Kept out of `VerificationState` so that stays `Copy`.
    pub sas_emoji: Option<Vec<(String, String)>>,
    /// The QR code to show once `ShowQr` ran, until the flow ends.
    pub qr: Option<QrMatrix>,
    /// The peer can read a code (`m.qr_code.scan.v1`): «Show the code» makes sense.
    pub peer_scans: bool,
    /// The peer can show a code (`m.qr_code.show.v1`): «Scan the code» makes sense.
    pub peer_shows: bool,
    /// Who the request is waiting for (name/ID, platform hint), for «In attesa di …».
    pub target: VerificationTargetInfo,
}

/// Dark modules of a QR code, row by row (`width * width` entries); the UI adds the quiet zone.
#[derive(Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub width: usize,
    pub dark: Vec<bool>,
}

/// The modules are the verification secret: only the size is ever printed.
impl std::fmt::Debug for QrMatrix {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "QrMatrix({}x{})", self.width, self.width)
    }
}

#[cfg(feature = "sdk")]
#[path = "verification_sdk.rs"]
mod sdk;
#[cfg(feature = "sdk")]
pub use sdk::{VerificationFlow, read_qr};

#[derive(Clone, PartialEq, Eq)]
pub struct VerificationTarget {
    pub account_id: AccountId,
    pub user_id: String,
    pub flow_id: String,
}
impl VerificationSnapshot {
    pub fn target(&self) -> VerificationTarget {
        VerificationTarget {
            account_id: self.account_id,
            user_id: self.user_id.clone(),
            flow_id: self.flow_id.clone(),
        }
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct VerificationDevice {
    pub user_id: String,
    pub device_id: String,
    pub verified: bool,
    pub display_name: Option<String>,
    /// Milliseconds since the Unix epoch; `None` if the server does not report it.
    pub last_seen_ts: Option<u64>,
    pub last_seen_ip: Option<String>,
}
/// Most recently active first; devices without a timestamp last; ties by id.
pub fn sort_devices(devices: &mut [VerificationDevice]) {
    devices.sort_by(|a, b| {
        b.last_seen_ts
            .cmp(&a.last_seen_ts)
            .then_with(|| a.device_id.cmp(&b.device_id))
    });
}
pub enum VerificationCommand {
    List {
        account_id: AccountId,
    },
    Begin {
        account_id: AccountId,
        user_id: String,
        device_id: String,
    },
    /// «Verifica utente»: request verification of the whole user (their identity), not a device.
    BeginUser {
        account_id: AccountId,
        user_id: String,
    },
    Act {
        target: VerificationTarget,
        action: VerificationAction,
    },
    /// Bytes read from the other device's QR code (`m.qr_code.scan.v1`); needs state `Ready`.
    ScanQr {
        target: VerificationTarget,
        bytes: Vec<u8>,
    },
    /// Release the flow once its popup is closed.
    Release { target: VerificationTarget },
    /// Rename the session's own device (`Client::rename_device`, PUT /devices/{id}).
    RenameOwnDevice {
        account_id: AccountId,
        display_name: String,
    },
    /// «Modifica profilo»: `name` None = unchanged. The answer is `ProfileSaved`, after a fresh `Profile`.
    SaveProfile {
        account_id: AccountId,
        name: Option<String>,
        avatar: ProfileAvatar,
    },
    /// «Recupera chiavi» after sign-in: the recovery key is consumed by this one call. The answer is
    /// `KeysRecovery` events (same states and failures as the sign-in step).
    #[cfg(feature = "sdk")]
    RecoverKeys {
        account_id: AccountId,
        /// The account the page showed when the command was made: the worker refuses if its client is another one.
        user_id: String,
        key: crate::signin::Secret,
    },
    /// «Esporta chiavi…»: Element key file at `dest` (0600). The answer is `KeysExported`. `phrase` is
    /// the local unlock phrase, required only on legacy (non-vault) profiles.
    #[cfg(feature = "sdk")]
    ExportRoomKeys {
        account_id: AccountId,
        /// The account the page showed when the command was made: the worker refuses if its client is another one.
        user_id: String,
        dest: std::path::PathBuf,
        passphrase: crate::signin::Secret,
        phrase: Option<crate::signin::Secret>,
    },
    /// «Rigenera chiave di recupero…»: the answer is `RecoveryKeyReset`.
    #[cfg(feature = "sdk")]
    ResetRecoveryKey {
        account_id: AccountId,
        /// The account the page showed when the command was made: the worker refuses if its client is another one.
        user_id: String,
        phrase: Option<crate::signin::Secret>,
    },
    /// Change the account password (UIA with the current one). The answer is `PasswordChanged` or `PasswordChangeFailed`.
    ChangePassword {
        account_id: AccountId,
        current: DevicePassword,
        new: DevicePassword,
    },
    /// «Reimposta identità»: asks the server what it needs. The answer is `IdentityResetAuth` (or `IdentityResetDone`).
    #[cfg(feature = "sdk")]
    StartIdentityReset { account_id: AccountId },
    /// Completes the pending reset: the password (UIA) or `None` (OAuth, after the link). The answer is `IdentityResetDone`.
    #[cfg(feature = "sdk")]
    ConfirmIdentityReset { account_id: AccountId, password: Option<DevicePassword> },
    /// Drops the pending reset; also ends a `ConfirmIdentityReset` that is waiting for the OAuth approval.
    #[cfg(feature = "sdk")]
    CancelIdentityReset { account_id: AccountId },
    /// Settings → Email. The answer is always an `Email` event with the whole view.
    #[cfg(feature = "sdk")]
    Email {
        account_id: AccountId,
        command: EmailCommand,
    },
    /// Settings → Notifications → email switches. The answer is always an `EmailPush` event with the whole view.
    #[cfg(feature = "sdk")]
    EmailPush {
        account_id: AccountId,
        command: crate::email_push::EmailPushCommand,
    },
    /// Sign out other devices in one request (UIA password). On success a fresh `Devices` event follows.
    DeleteDevice {
        account_id: AccountId,
        device_ids: Vec<String>,
        password: DevicePassword,
    },
}
pub enum VerificationEvent {
    /// Own identity as the SDK reports it (display name is the account's profile name, if set).
    Profile {
        account_id: AccountId,
        user_id: String,
        display_name: Option<String>,
        /// This session's own device (excluded from `Devices`), from `client.device_id()`.
        device_id: Option<String>,
        /// `mxc` of the profile picture, if the server has one.
        avatar: Option<String>,
    },
    Devices {
        account_id: AccountId,
        devices: Vec<VerificationDevice>,
    },
    /// This session's device (never in `Devices`): name, state and last activity.
    OwnDevice {
        account_id: AccountId,
        device: VerificationDevice,
    },
    Snapshot(VerificationSnapshot),
    /// Progress of a `RecoverKeys` command.
    #[cfg(feature = "sdk")]
    KeysRecovery {
        account_id: AccountId,
        state: crate::signin::RecoveryState,
    },
    /// A `RecoverKeys` that succeeded: how many room keys it brought (0 = the backup had nothing new).
    KeysRecovered {
        account_id: AccountId,
        count: usize,
    },
    /// Answer to `ExportRoomKeys`: how many keys were written.
    #[cfg(feature = "sdk")]
    KeysExported {
        account_id: AccountId,
        result: Result<usize, crate::key_export::KeyExportError>,
    },
    /// Answer to `ResetRecoveryKey`: the new key, shown once by the UI and wiped on drop.
    #[cfg(feature = "sdk")]
    RecoveryKeyReset {
        account_id: AccountId,
        result: Result<crate::recovery::RecoverySecret, crate::recovery::RecoveryError>,
    },
    /// What the pending identity reset needs from the user.
    #[cfg(feature = "sdk")]
    IdentityResetAuth { account_id: AccountId, auth: crate::identity_reset::ResetAuth },
    /// End of the identity reset: the new recovery key, shown once by the UI and wiped on drop.
    #[cfg(feature = "sdk")]
    IdentityResetDone {
        account_id: AccountId,
        result: Result<crate::recovery::RecoverySecret, crate::identity_reset::ResetError>,
    },
    /// Whether key recovery is complete (see `recovery::keys_recovered`); sent at start, on change and after a recovery.
    KeysComplete {
        account_id: AccountId,
        complete: bool,
    },
    /// The account has no recovery key (`true`) or has one (`false`); sent on change, never while unknown.
    RecoveryDisabled {
        account_id: AccountId,
        disabled: bool,
    },
    Error {
        account_id: AccountId,
        error: VerificationError,
    },
    DeviceDeleteFailed {
        account_id: AccountId,
        device_ids: Vec<String>,
        error: DeviceDeleteError,
    },
    /// Whether the server lets this account change its name / picture (`m.set_displayname`,
    /// `m.set_avatar_url`; absent or unreadable = allowed). Sent right after each `Profile`.
    ProfileCapabilities {
        account_id: AccountId,
        name: bool,
        avatar: bool,
    },
    /// Propose a gnome avatar now: sent at most once per account, after the first `Profile` (see `avatar_offer`).
    AvatarOffer {
        account_id: AccountId,
    },
    /// Answer to `SaveProfile` (the new `Profile` event came first on success).
    ProfileSaved {
        account_id: AccountId,
        result: Result<(), crate::operations::OperationError>,
        /// One Italian line for the UI when `result` is an error.
        message: Option<&'static str>,
    },
    PasswordChanged {
        account_id: AccountId,
    },
    /// Whether the server lets this account manage its email addresses (the settings row is hidden otherwise).
    #[cfg(feature = "sdk")]
    EmailAvailable {
        account_id: AccountId,
        available: bool,
    },
    #[cfg(feature = "sdk")]
    Email {
        account_id: AccountId,
        view: crate::email_account::EmailView,
    },
    #[cfg(feature = "sdk")]
    EmailPush {
        account_id: AccountId,
        view: crate::email_push::EmailPushView,
    },
    PasswordChangeFailed {
        account_id: AccountId,
        error: PasswordChangeError,
    },
    /// Sign-out succeeded but the list could not be re-read: the UI drops the row itself.
    DeviceDeleted {
        account_id: AccountId,
        device_ids: Vec<String>,
    },
}
#[cfg(feature = "sdk")]
pub(crate) use sdk::run_service;

/// Called from the service thread with every changed snapshot of a flow with one of the account's own devices
/// (to-device requests: no pusher forwards them). The app uses it for a local notification while it is in the
/// background but alive; nothing runs when the process is gone.
static OWN_FLOW_HOOK: std::sync::OnceLock<fn(&VerificationSnapshot)> = std::sync::OnceLock::new();

pub fn set_own_flow_hook(hook: fn(&VerificationSnapshot)) {
    let _ = OWN_FLOW_HOOK.set(hook);
}

/// A flow with another user (DM, covered by the room push) never reaches the hook.
pub(crate) fn notify_own_flow(own: Option<&str>, snapshot: &VerificationSnapshot) {
    if own == Some(snapshot.user_id.as_str()) && let Some(hook) = OWN_FLOW_HOOK.get() {
        hook(snapshot);
    }
}

#[cfg(test)]
mod sort_tests {
    use super::*;
    fn d(id: &str, ts: Option<u64>) -> VerificationDevice {
        VerificationDevice {
            user_id: "@a:x".into(),
            device_id: id.into(),
            verified: false,
            display_name: None,
            last_seen_ts: ts,
            last_seen_ip: None,
        }
    }
    #[test]
    fn newest_first_missing_last_ties_by_id() {
        let mut v = vec![d("Z", None), d("B", Some(5)), d("A", None), d("C", Some(9)), d("A2", Some(5))];
        sort_devices(&mut v);
        let ids: Vec<_> = v.iter().map(|x| x.device_id.as_str()).collect();
        assert_eq!(ids, ["C", "A2", "B", "A", "Z"]);
    }
}

#[cfg(test)]
mod own_flow_hook_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static CALLS: AtomicUsize = AtomicUsize::new(0);

    fn snap(user: &str) -> VerificationSnapshot {
        VerificationSnapshot {
            account_id: AccountId::new(1), user_id: user.into(), device_id: "D".into(), flow_id: "f".into(),
            state: VerificationState::Requested, device_verified: false, sas_emoji: None, qr: None,
            peer_scans: false, peer_shows: false, target: VerificationTargetInfo::AnyOf(vec![]),
        }
    }

    // One test: the hook is process-wide and set once.
    #[test]
    fn only_flows_with_the_accounts_own_devices_reach_the_hook() {
        set_own_flow_hook(|s| { assert_eq!(s.state, VerificationState::Requested); CALLS.fetch_add(1, Ordering::SeqCst); });
        notify_own_flow(Some("@me:x"), &snap("@me:x"));
        notify_own_flow(Some("@me:x"), &snap("@other:x"));
        notify_own_flow(None, &snap("@me:x"));
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
    }
}
