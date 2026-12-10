//! What the homeserver can do with email, for the 3pid, reset-password and email-pusher screens.
//! Read from `GET /login`, `GET /register` (UIA flows) and `GET /capabilities`; a first real call that
//! answers M_UNRECOGNIZED or M_THREEPID_* is remembered by `learn` (one value per session).
//! Never holds tokens, sids or passwords.
use crate::auth::AccountSession;
use matrix_sdk::ruma::api::client::{account::register, session::get_login_types::v3::LoginType};
use matrix_sdk::ruma::api::error::ErrorKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmailFeature {
    Manage3pid,
    ResetPassword,
    EmailPusher,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmailCapabilities {
    pub can_manage_3pid: bool,
    pub can_reset_password: bool,
    pub can_email_pusher: bool,
    /// Registration offers `m.login.email.identity` (the server has outgoing email configured).
    pub registration_email: bool,
}

impl EmailCapabilities {
    /// A server that told us nothing (e.g. unreachable): optimistic, the first real call decides.
    pub const UNKNOWN: Self =
        Self { can_manage_3pid: true, can_reset_password: true, can_email_pusher: true, registration_email: false };

    /// Pure rule over what the three requests said (`None` = the request failed or was not answered).
    pub fn from_server(password_login: Option<bool>, registration_email: bool, threepid_changes: Option<bool>) -> Self {
        Self {
            can_manage_3pid: threepid_changes.unwrap_or(true),
            can_reset_password: password_login.unwrap_or(true),
            can_email_pusher: true,
            registration_email,
        }
    }

    /// The email-notification switches need the pusher and the address list.
    pub fn can_email_pusher_page(&self) -> bool {
        self.can_email_pusher && self.can_manage_3pid
    }

    /// Mark a feature unsupported when its first real call failed with M_UNRECOGNIZED or M_THREEPID_*.
    /// Returns true when the error was of that kind.
    pub fn learn(&mut self, feature: EmailFeature, error: &matrix_sdk::Error) -> bool {
        let unsupported = match error.client_api_error_kind() {
            Some(ErrorKind::Unrecognized) => true,
            Some(kind) => kind.errcode().as_str().starts_with("M_THREEPID_"),
            None => false,
        };
        if unsupported {
            match feature {
                EmailFeature::Manage3pid => self.can_manage_3pid = false,
                EmailFeature::ResetPassword => self.can_reset_password = false,
                EmailFeature::EmailPusher => self.can_email_pusher = false,
            }
        }
        unsupported
    }
}

impl AccountSession {
    /// Reads the flows once; call again only on a new session.
    pub async fn email_capabilities(&self) -> EmailCapabilities {
        match self.client.as_ref() {
            Some(client) => read(client).await,
            None => EmailCapabilities::UNKNOWN,
        }
    }
}

/// The three reads on any client (a session-less one too: the login screen asks before signing in).
pub(crate) async fn read(client: &matrix_sdk::Client) -> EmailCapabilities {
    let password_login = client
        .matrix_auth()
        .get_login_types()
        .await
        .ok()
        .map(|r| r.flows.iter().any(|f| matches!(f, LoginType::Password(_))));
    // An empty register request only opens the UIA: the server answers 401 with its flows, nothing is created.
    let registration_email = match client.send(register::v3::Request::new()).await {
        Err(e) => e.as_uiaa_response().is_some_and(|info| {
            info.flows.iter().any(|f| f.stages.iter().any(|s| s.as_str() == "m.login.email.identity"))
        }),
        Ok(_) => false,
    };
    let threepid = client.homeserver_capabilities().can_change_thirdparty_ids().await.ok();
    EmailCapabilities::from_server(password_login, registration_email, threepid)
}
