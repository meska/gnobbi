//! Cryptographic identity reset (SDK `CrossSigningResetHandle`). Backend runtime only, no UI.
//! The password and the new recovery key are never Debug/Display/logged; the key is handed out once.
use crate::{recovery::RecoverySecret, verification::DevicePassword};
use matrix_sdk::{
    encryption::{CrossSigningResetAuthType, CrossSigningResetHandle},
    ruma::api::client::uiaa::{self, AuthData, AuthType, MatrixUserIdentifier, UserIdentifier},
};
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
    /// `cancel` was called. Nothing changed on the server.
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
}

impl IdentityReset {
    pub fn auth(&self) -> &ResetAuth {
        &self.auth
    }

    /// Callable while `confirm` waits (OAuth): `confirm` then returns `Cancelled`.
    pub async fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.handle.cancel().await;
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
        if self.cancelled.load(Ordering::SeqCst) {
            return Err(ResetError::Cancelled);
        }
        done.map_err(|_| ResetError::Deadline)?.map_err(|e| classify(&e))?;
        new_backup_and_key(&self.client).await
    }
}

/// The old backup is encrypted for the old identity: delete it, then enable a fresh one with a new key.
async fn new_backup_and_key(client: &matrix_sdk::Client) -> Result<RecoverySecret, ResetError> {
    let enc = client.encryption();
    tokio::time::timeout(Duration::from_secs(60), async {
        enc.backups().disable_and_delete().await.map_err(|_| ResetError::RecoveryNotCreated)?;
        enc.recovery()
            .enable()
            .wait_for_backups_to_upload()
            .await
            .map(|k| RecoverySecret(zeroize::Zeroizing::new(k)))
            .map_err(|_| ResetError::RecoveryNotCreated)
    })
    .await
    .map_err(|_| ResetError::RecoveryNotCreated)?
}

impl crate::auth::AccountSession {
    /// Replace the cross-signing identity. Nothing is deleted until the server accepted the new keys.
    pub async fn start_identity_reset(&self) -> Result<ResetStart, ResetError> {
        let client = self.client.clone().ok_or(ResetError::LoggedOut)?;
        let handle = tokio::time::timeout(Duration::from_secs(60), client.encryption().reset_cross_signing())
            .await
            .map_err(|_| ResetError::Deadline)?
            .map_err(|e| classify(&e))?;
        match handle {
            None => new_backup_and_key(&client).await.map(ResetStart::Done),
            Some(handle) => {
                let auth = auth_kind(handle.auth_type()).ok_or(ResetError::Unsupported)?;
                Ok(ResetStart::Pending(Box::new(IdentityReset { client, handle, auth, cancelled: AtomicBool::new(false) })))
            }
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
