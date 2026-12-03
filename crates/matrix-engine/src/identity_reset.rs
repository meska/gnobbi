//! Cryptographic identity reset (SDK `CrossSigningResetHandle`). Backend runtime only, no UI.
//! The password and the new recovery key are never Debug/Display/logged; the key is handed out once.
use crate::{recovery::RecoverySecret, verification::DevicePassword};
use matrix_sdk::{
    encryption::{CrossSigningResetAuthType, CrossSigningResetHandle},
    ruma::api::client::uiaa::{self, AuthData, AuthType, MatrixUserIdentifier, UserIdentifier},
};
use matrix_sdk_crypto::types::{MasterPubkey, SecretsBundle};
use std::{sync::atomic::{AtomicBool, Ordering}, time::Duration};

/// What the user must do next. Shown by the UI between `start_identity_reset` and `confirm`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResetAuth {
    /// Homeserver with user-interactive auth: `confirm(Some(password))`.
    Password,
    /// OAuth/MAS: open `approval_url` in the browser, then `confirm(None)` (it waits up to 2 min).
    OAuth { approval_url: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetError {
    LoggedOut,
    /// The server rejected the password; the reset is still pending, `confirm` can be retried.
    WrongPassword,
    /// `confirm(None)` on a password flow or `confirm(Some)` on an OAuth one.
    WrongCredential,
    /// `cancel` was called and the server never accepted the reset: the old identity is back.
    Cancelled,
    /// The server offers no flow this client can complete (or no cross-signing API).
    Unsupported,
    Transport,
    Deadline,
    Failed,
    /// Identity WAS replaced, but the new backup / recovery key could not be created: run
    /// `reset_recovery_key` to get the key. Never retry the whole reset for this.
    RecoveryNotCreated,
}

fn classify(e: &matrix_sdk::Error) -> ResetError {
    if matches!(e, matrix_sdk::Error::Timeout) {
        ResetError::Deadline
    } else if e.as_uiaa_response().is_some_and(|u| u.auth_error.is_some()) {
        ResetError::WrongPassword
    } else if e.as_uiaa_response().is_some()
        || matches!(e.client_api_error_kind(), Some(matrix_sdk::ruma::api::error::ErrorKind::Unrecognized))
    {
        ResetError::Unsupported
    } else if matches!(e, matrix_sdk::Error::Http(_)) {
        ResetError::Transport
    } else {
        ResetError::Failed
    }
}

pub(crate) fn auth_kind(t: &CrossSigningResetAuthType) -> Option<ResetAuth> {
    match t {
        CrossSigningResetAuthType::OAuth(o) => Some(ResetAuth::OAuth { approval_url: o.approval_url.to_string() }),
        CrossSigningResetAuthType::Uiaa(i) if i.flows.iter().any(|f| f.stages == [AuthType::Password]) => Some(ResetAuth::Password),
        CrossSigningResetAuthType::Uiaa(_) => None,
    }
}

pub enum ResetStart {
    /// The server asked for nothing: identity, backup and key are already done.
    Done(RecoverySecret),
    Pending(Box<IdentityReset>),
}

pub struct IdentityReset {
    client: matrix_sdk::Client,
    handle: CrossSigningResetHandle,
    auth: ResetAuth,
    cancelled: AtomicBool,
    /// The server's master key before the reset: the fact that tells «accepted» from «not accepted».
    before: Option<MasterPubkey>,
    /// This device's secrets before `reset_cross_signing` replaced them locally; put back unless the server accepts.
    saved: std::sync::Mutex<Option<SecretsBundle>>,
}

/// The master key the server holds for us now (`/keys/query`).
async fn server_master(client: &matrix_sdk::Client) -> Result<Option<MasterPubkey>, ResetError> {
    let user = client.user_id().ok_or(ResetError::LoggedOut)?;
    let identity = client.encryption().request_user_identity(user).await.map_err(|e| classify(&e))?;
    Ok(identity.map(|i| i.master_key().clone()))
}

/// The private keys are saved the moment `reset_cross_signing` runs, before the server agreed: a reset that
/// does not go through must give the old ones back. `None`: this device had no cross-signing keys to lose.
async fn save_secrets(client: &matrix_sdk::Client) -> Result<Option<SecretsBundle>, ResetError> {
    use matrix_sdk_crypto::store::SecretsBundleExportError::Store;
    match client.encryption().export_secrets_bundle().await {
        Ok(bundle) => Ok(Some(bundle)),
        Err(Store(_)) => Err(ResetError::Failed),
        Err(_) => Ok(None),
    }
}

async fn restore_secrets(client: &matrix_sdk::Client, bundle: SecretsBundle) {
    if client.encryption().import_secrets_bundle(&bundle).await.is_err() {
        tracing::warn!("identity_reset: old secrets not restored");
    }
}

impl IdentityReset {
    pub fn auth(&self) -> &ResetAuth {
        &self.auth
    }

    /// Callable while `confirm` waits (OAuth): `confirm` then returns `Cancelled` (or finishes, if the server had
    /// already accepted the reset) and puts the old secrets back itself.
    pub async fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.handle.cancel().await;
    }

    /// Give up while no `confirm` runs: cancel and put the old secrets back.
    pub async fn abandon(&self) {
        self.cancel().await;
        self.restore().await;
    }

    async fn restore(&self) {
        let saved = self.saved.lock().ok().and_then(|mut s| s.take());
        if let Some(bundle) = saved {
            restore_secrets(&self.client, bundle).await;
        }
    }

    /// Finish the reset, then make a new backup and recovery key. `ResetError::WrongPassword` leaves the
    /// reset pending for a retry.
    pub async fn confirm(&self, password: Option<DevicePassword>) -> Result<RecoverySecret, ResetError> {
        let data = match (&self.handle.auth_type(), password) {
            (CrossSigningResetAuthType::Uiaa(info), Some(p)) => {
                let user = self.client.user_id().ok_or(ResetError::LoggedOut)?;
                let mut pw = uiaa::Password::new(UserIdentifier::Matrix(MatrixUserIdentifier::new(user.to_string())), p.0.to_string());
                pw.session = info.session.clone();
                Some(AuthData::Password(pw))
            }
            (CrossSigningResetAuthType::OAuth(o), None) => {
                let mut oauth = uiaa::OAuth::new();
                oauth.session = o.session.clone();
                Some(AuthData::OAuth(oauth))
            }
            _ => return Err(ResetError::WrongCredential),
        };
        // The SDK polls for at most 2 minutes; this is only a backstop.
        let done = tokio::time::timeout(Duration::from_secs(130), self.handle.auth(data)).await;
        let done = done.map_err(|_| ResetError::Deadline).and_then(|r| r.map_err(|e| classify(&e)));
        if done == Err(ResetError::WrongPassword) {
            return Err(ResetError::WrongPassword);
        }
        // `auth` returns Ok both for «cancelled» and for «the PUT went through», and an error can come after the
        // PUT: whether the identity changed is read from the server, not from the flag or the error.
        let cancelled = self.cancelled.load(Ordering::SeqCst);
        if (done.is_ok() && !cancelled) || server_master(&self.client).await.is_ok_and(|m| m != self.before) {
            drop(self.saved.lock().ok().and_then(|mut s| s.take()));
            return new_backup_and_key(&self.client).await;
        }
        // shortcut: if `server_master` fails after `auth()` we restore without knowing whether the server accepted the reset; upgrade by retrying the read before restoring.
        self.restore().await;
        Err(if cancelled { ResetError::Cancelled } else { done.err().unwrap_or(ResetError::Failed) })
    }
}

impl Drop for IdentityReset {
    /// The flow was dropped (service closed, a new start) without an outcome: the old secrets go back.
    fn drop(&mut self) {
        // shortcut: a process killed with the flow open restores nothing (the old secrets live only in RAM, on purpose).
        if let (Some(bundle), Ok(handle)) = (self.saved.get_mut().ok().and_then(Option::take), tokio::runtime::Handle::try_current()) {
            let client = self.client.clone();
            handle.spawn(async move { restore_secrets(&client, bundle).await });
        }
    }
}

/// The old backup is encrypted for the old identity: delete it, then enable a fresh one with a new key.
async fn new_backup_and_key(client: &matrix_sdk::Client) -> Result<RecoverySecret, ResetError> {
    let enc = client.encryption();
    tokio::time::timeout(Duration::from_secs(60), async {
        enc.backups().disable_and_delete().await.map_err(|_| ResetError::RecoveryNotCreated)?;
        // No `wait_for_backups_to_upload`: the key is the same without it, and on a big account the wait outlasts the timeout and loses it.
        enc.recovery()
            .enable()
            .await
            .map(|k| RecoverySecret(zeroize::Zeroizing::new(k)))
            .map_err(|_| ResetError::RecoveryNotCreated)
    })
    .await
    .map_err(|_| ResetError::RecoveryNotCreated)?
}

impl crate::auth::AccountSession {
    /// Replace the cross-signing identity. The SDK replaces the private keys on this device at once; the old ones
    /// are saved first and come back unless the server accepts the new ones.
    pub async fn start_identity_reset(&self) -> Result<ResetStart, ResetError> {
        let client = self.client.clone().ok_or(ResetError::LoggedOut)?;
        let before = server_master(&client).await?;
        let saved = save_secrets(&client).await?;
        let started = tokio::time::timeout(Duration::from_secs(60), client.encryption().reset_cross_signing())
            .await
            .map_err(|_| ResetError::Deadline)
            .and_then(|r| r.map_err(|e| classify(&e)));
        let restore = |client: matrix_sdk::Client, saved: Option<SecretsBundle>| async move {
            if let Some(bundle) = saved {
                restore_secrets(&client, bundle).await;
            }
        };
        match started {
            Err(e) => {
                restore(client, saved).await;
                Err(e)
            }
            Ok(None) => new_backup_and_key(&client).await.map(ResetStart::Done),
            Ok(Some(handle)) => match auth_kind(handle.auth_type()) {
                None => {
                    restore(client, saved).await;
                    Err(ResetError::Unsupported)
                }
                Some(auth) => Ok(ResetStart::Pending(Box::new(IdentityReset {
                    client,
                    handle,
                    auth,
                    cancelled: AtomicBool::new(false),
                    before,
                    saved: std::sync::Mutex::new(saved),
                }))),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::{encryption::OAuthCrossSigningResetInfo, ruma::api::client::uiaa::{AuthFlow, UiaaInfo}};

    fn uiaa(stages: Vec<AuthType>) -> CrossSigningResetAuthType {
        let mut i = UiaaInfo::new(vec![AuthFlow::new(stages)]);
        i.session = Some("s".into());
        CrossSigningResetAuthType::Uiaa(i)
    }

    #[test]
    fn password_flow_asks_for_password() {
        assert_eq!(auth_kind(&uiaa(vec![AuthType::Password])), Some(ResetAuth::Password));
    }

    #[test]
    fn flow_without_password_is_unsupported() {
        assert_eq!(auth_kind(&uiaa(vec![AuthType::Sso])), None);
    }

    #[test]
    fn oauth_flow_exposes_approval_url() {
        let o: OAuthCrossSigningResetInfo =
            serde_json::from_str(r#"{"approval_url":"https://mas.example/reset","session":"s"}"#).unwrap();
        assert_eq!(
            auth_kind(&CrossSigningResetAuthType::OAuth(o)),
            Some(ResetAuth::OAuth { approval_url: "https://mas.example/reset".into() })
        );
    }

    #[test]
    fn timeout_and_non_http_errors_are_classified() {
        assert_eq!(classify(&matrix_sdk::Error::Timeout), ResetError::Deadline);
        assert_eq!(classify(&matrix_sdk::Error::NoOlmMachine), ResetError::Failed);
    }
}
