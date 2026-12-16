//! Login → «Forgot password?»: email → link by mail → «I opened the link» → new password ×2 → back to the login.
//! `PasswordReset` is the state machine and knows neither the network nor the UI: it hands out `ResetCommand`s, `run`
//! executes one against a `ResetApi` (the SDK adapter below, a fake in tests) and the answer comes back as a `ResetEvent`.
//! Never logs or shows tokens, sids or passwords; the server's other devices are signed out by the server (spec default).
use crate::{auth::http_builder_for, discovery::{Discovery, HomeserverUrl}};
use matrix_sdk::ruma::{
    ClientSecret, SessionId,
    api::{
        client::{
            account::request_password_change_token_via_email,
            uiaa::{AuthData, AuthType, ThirdpartyIdCredentials},
        },
        error::ErrorKind,
    },
};
use zeroize::Zeroizing;

/// Why a step failed. One-line user messages live in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetError {
    /// Not an address at all.
    InvalidEmail,
    EmptyPassword,
    Mismatch,
    /// M_THREEPID_NOT_FOUND: no account has this address.
    NotFound,
    /// M_THREEPID_DENIED.
    Denied,
    /// The server has no email reset (M_UNRECOGNIZED, or no `m.login.email.identity` stage).
    Unsupported,
    /// The server cannot send the email (outgoing mail not configured).
    NotConfigured,
    /// «I opened the link» before the link was opened.
    NotConfirmed,
    /// M_PASSWORD_*: the server's policy refuses the new password.
    WeakPassword,
    RateLimited,
    NoConnection,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Email,
    /// The mail was sent: waiting for «I opened the link».
    Link,
    Passwords,
    Done,
}

/// Work for the network side; no Debug: it carries a password.
pub enum ResetCommand {
    RequestToken { email: String, secret: String, attempt: u32 },
    Reset { password: Zeroizing<String>, sid: String, secret: String },
}

pub enum ResetEvent {
    TokenSent(String),
    Done,
    Failed(ResetError),
}

pub struct PasswordReset {
    step: Step,
    busy: bool,
    error: Option<ResetError>,
    secret: String,
    sid: Option<String>,
    attempt: u32,
}

impl Default for PasswordReset {
    fn default() -> Self {
        Self::new()
    }
}

impl PasswordReset {
    pub fn new() -> Self {
        // 128 random bits as hex: a valid Matrix client secret (8–255 of `[0-9a-zA-Z.=_-]`).
        let mut b = [0u8; 16];
        let _ = getrandom::fill(&mut b);
        Self { step: Step::Email, busy: false, error: None, secret: b.iter().map(|x| format!("{x:02x}")).collect(), sid: None, attempt: 0 }
    }

    pub fn step(&self) -> Step {
        self.step
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    pub fn error(&self) -> Option<ResetError> {
        self.error
    }

    /// Asks for the mail (also «send again», from the Email or Link step).
    pub fn submit_email(&mut self, email: &str) -> Option<ResetCommand> {
        if self.busy || !matches!(self.step, Step::Email | Step::Link) {
            return None;
        }
        let email = email.trim();
        // shortcut: only «x@y» is checked here, the server is the judge of the rest.
        if !email.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty()) {
            self.error = Some(ResetError::InvalidEmail);
            return None;
        }
        self.error = None;
        self.busy = true;
        self.attempt += 1;
        Some(ResetCommand::RequestToken { email: email.to_owned(), secret: self.secret.clone(), attempt: self.attempt })
    }

    /// «I opened the link»: no network, the server checks it when the password is sent.
    pub fn link_opened(&mut self) {
        if !self.busy && self.step == Step::Link {
            self.error = None;
            self.step = Step::Passwords;
        }
    }

    /// Back to the address (wrong address, mail never arrived).
    pub fn back(&mut self) {
        if !self.busy && matches!(self.step, Step::Link | Step::Passwords) {
            self.error = None;
            self.step = Step::Email;
        }
    }

    pub fn submit_passwords(&mut self, new: &str, again: &str) -> Option<ResetCommand> {
        if self.busy || self.step != Step::Passwords {
            return None;
        }
        let (Some(sid), false) = (self.sid.clone(), new.is_empty()) else {
            self.error = Some(ResetError::EmptyPassword);
            return None;
        };
        if new != again {
            self.error = Some(ResetError::Mismatch);
            return None;
        }
        self.error = None;
        self.busy = true;
        Some(ResetCommand::Reset { password: Zeroizing::new(new.to_owned()), sid, secret: self.secret.clone() })
    }

    pub fn apply(&mut self, event: ResetEvent) {
        if !self.busy {
            return;
        }
        self.busy = false;
        match (self.step, event) {
            (_, ResetEvent::TokenSent(sid)) => {
                self.sid = Some(sid);
                self.step = Step::Link;
            }
            (_, ResetEvent::Done) => self.step = Step::Done,
            (Step::Passwords, ResetEvent::Failed(ResetError::NotConfirmed)) => {
                self.error = Some(ResetError::NotConfirmed);
                self.step = Step::Link;
            }
            (_, ResetEvent::Failed(e)) => self.error = Some(e),
        }
    }
}

/// The two requests the flow needs.
#[allow(async_fn_in_trait)] // used with concrete types only
pub trait ResetApi {
    /// Asks the server to email a link; returns the session id (`attempt` grows on every resend).
    async fn request(&self, secret: &str, email: &str, attempt: u32) -> Result<String, ResetError>;
    /// Sets the new password, proving the address with `m.login.email.identity`.
    async fn reset(&self, secret: &str, sid: &str, password: &str) -> Result<(), ResetError>;
}

pub async fn run(api: &impl ResetApi, command: ResetCommand) -> ResetEvent {
    let result = match command {
        ResetCommand::RequestToken { email, secret, attempt } => api.request(&secret, &email, attempt).await.map(ResetEvent::TokenSent),
        ResetCommand::Reset { password, sid, secret } => api.reset(&secret, &sid, &password).await.map(|()| ResetEvent::Done),
    };
    result.unwrap_or_else(ResetEvent::Failed)
}

fn map_error(error: &matrix_sdk::Error) -> ResetError {
    match error.client_api_error_kind() {
        Some(ErrorKind::ThreepidNotFound) => ResetError::NotFound,
        Some(ErrorKind::ThreepidDenied) => ResetError::Denied,
        Some(ErrorKind::ThreepidAuthFailed) => ResetError::NotConfirmed,
        Some(ErrorKind::Unrecognized) => ResetError::Unsupported,
        Some(ErrorKind::LimitExceeded { .. }) => ResetError::RateLimited,
        Some(kind) if kind.errcode().as_str().starts_with("M_PASSWORD_") || matches!(kind, ErrorKind::WeakPassword) => ResetError::WeakPassword,
        _ if error.as_client_api_error().is_some() => ResetError::Failed,
        _ => ResetError::NoConnection,
    }
}

/// The server's endpoints through a client with no session: the token request by hand (the SDK has only the 3pid
/// management one), the password change through `Account::change_password`.
pub struct SdkReset(matrix_sdk::Client);

impl SdkReset {
    /// Resolves the typed server (name with .well-known, or https URL) and opens a client with no session.
    pub async fn connect(server: &str, trust: Option<&[u8]>) -> Result<Self, ResetError> {
        let typed = crate::signin::normalize_homeserver(server);
        let bare = !typed.contains("://");
        let url = HomeserverUrl::parse(&if bare { format!("https://{typed}") } else { typed }).map_err(|_| ResetError::Failed)?;
        let found = Discovery::for_homeserver(&url, trust).map_err(|_| ResetError::Failed)?.resolve(url, bare).await.map_err(|_| ResetError::NoConnection)?;
        Self::for_url(&found.homeserver, trust).await
    }

    /// `trust`: the PEM the sign-in was given for a private homeserver, added to the platform roots (hostname and expiry still checked).
    pub(crate) async fn for_url(url: &HomeserverUrl, trust: Option<&[u8]>) -> Result<Self, ResetError> {
        let mut http = http_builder_for(url);
        if let Some(pem) = trust {
            let certs = reqwest::Certificate::from_pem_bundle(pem).ok().filter(|c| !c.is_empty() && pem.len() <= 1 << 20).ok_or(ResetError::Failed)?;
            http = crate::auth::with_trust_roots(http, certs);
        }
        let http = http.build().map_err(|_| ResetError::Failed)?;
        let client = matrix_sdk::Client::builder()
            .homeserver_url(url.as_str())
            .disable_well_known_lookup(true)
            .http_client(http)
            .request_config(matrix_sdk::config::RequestConfig::new().retry_limit(0).timeout(std::time::Duration::from_secs(15)))
            .build()
            .await
            .map_err(|_| ResetError::NoConnection)?;
        Ok(Self(client))
    }

    /// Whether the server offers password accounts at all (the reset only makes sense then).
    pub async fn can_reset_password(&self) -> bool {
        crate::email_capabilities::read(&self.0).await.can_reset_password
    }
}

impl ResetApi for SdkReset {
    async fn request(&self, secret: &str, email: &str, attempt: u32) -> Result<String, ResetError> {
        let secret = ClientSecret::parse(secret).map_err(|_| ResetError::Failed)?;
        let request = request_password_change_token_via_email::v3::Request::new(secret, email.to_owned(), attempt.into());
        let response = self.0.send(request).await.map_err(matrix_sdk::Error::from).map_err(|e| if crate::email_account::mail_not_configured(&e) { ResetError::NotConfigured } else { map_error(&e) })?;
        Ok(response.sid.to_string())
    }

    async fn reset(&self, secret: &str, sid: &str, password: &str) -> Result<(), ResetError> {
        let creds = ThirdpartyIdCredentials::new(
            SessionId::parse(sid).map_err(|_| ResetError::Failed)?,
            ClientSecret::parse(secret).map_err(|_| ResetError::Failed)?,
        );
        let account = self.0.account();
        // First try without auth: Synapse answers with the UIA session, Tuwunel (401 M_MISSING_TOKEN, no session) wants the stage at once.
        let session = match account.change_password(password, None).await {
            Ok(_) => return Ok(()),
            Err(e) => match e.as_uiaa_response() {
                Some(info) if info.flows.iter().any(|f| f.stages == [AuthType::EmailIdentity]) => info.session.clone(),
                Some(_) => return Err(ResetError::Unsupported),
                None if matches!(e.client_api_error_kind(), Some(ErrorKind::MissingToken)) => None,
                None => return Err(map_error(&e)),
            },
        };
        // ruma has no constructor for the (non-exhaustive) EmailIdentity: `AuthData::new` builds it from the credentials.
        let data = serde_json::json!({ "threepid_creds": creds }).as_object().cloned().ok_or(ResetError::Failed)?;
        let auth = AuthData::new("m.login.email.identity", session, data).map_err(|_| ResetError::Failed)?;
        account.change_password(password, Some(auth)).await.map(|_| ()).map_err(|e| {
            // A link not opened yet: a repeated UIA challenge (Synapse) or 403 M_FORBIDDEN of the stage (Tuwunel).
            if e.as_uiaa_response().is_some() || matches!(e.client_api_error_kind(), Some(ErrorKind::Forbidden { .. })) { ResetError::NotConfirmed } else { map_error(&e) }
        })
    }
}
