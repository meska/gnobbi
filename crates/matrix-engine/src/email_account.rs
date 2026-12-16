//! Settings → Email: the confirmed addresses of the account, add one (token by email, then «I confirmed» with the
//! password), resend, remove. `EmailFlow` is the state machine and knows nothing of the network: it talks to a
//! `ThreepidApi`, which the SDK adapter below implements and the tests fake. Never logs or shows tokens, sids or passwords.
use crate::auth::AccountSession;
use matrix_sdk::ruma::{
    ClientSecret, SessionId,
    api::client::{
        uiaa::{AuthData, AuthType, MatrixUserIdentifier, Password, UserIdentifier},
    },
    thirdparty::Medium,
};
use matrix_sdk::ruma::api::error::ErrorKind;

/// Why a step failed. One-line user messages live in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailError {
    /// M_THREEPID_IN_USE: the address belongs to an account already.
    InUse,
    /// M_THREEPID_DENIED: the server refuses this address (domain not allowed).
    Denied,
    /// The server has no email support (M_UNRECOGNIZED): the page goes away.
    Unsupported,
    /// The server cannot send the confirmation email (outgoing mail not configured).
    NotConfigured,
    /// «I confirmed» before the link in the email was opened (M_THREEPID_AUTH_FAILED).
    NotConfirmed,
    WrongPassword,
    RateLimited,
    /// Not an address at all.
    Invalid,
    NoConnection,
    Failed,
}

/// The four requests the flow needs. The adapter owns the UIA dance, so `add` takes the password.
#[allow(async_fn_in_trait)] // used with concrete types only
pub trait ThreepidApi {
    async fn list(&self) -> Result<Vec<String>, EmailError>;
    /// Asks the server to email a link; returns the session id (`send_attempt` grows on every resend).
    async fn request(&self, secret: &str, email: &str, attempt: u32) -> Result<String, EmailError>;
    async fn add(&self, secret: &str, sid: &str, password: &str) -> Result<(), EmailError>;
    async fn remove(&self, email: &str) -> Result<(), EmailError>;
}

/// An address waiting for its link to be opened.
struct Pending {
    email: String,
    secret: String,
    sid: String,
    attempt: u32,
}

/// What the page draws.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmailView {
    pub emails: Vec<String>,
    /// The address waiting for confirmation, if any.
    pub pending: Option<String>,
    pub error: Option<EmailError>,
}

#[derive(Default)]
pub struct EmailFlow {
    emails: Vec<String>,
    pending: Option<Pending>,
    error: Option<EmailError>,
}

impl EmailFlow {
    pub fn view(&self) -> EmailView {
        EmailView { emails: self.emails.clone(), pending: self.pending.as_ref().map(|p| p.email.clone()), error: self.error }
    }

    fn done<T>(&mut self, r: Result<T, EmailError>) -> Option<T> {
        self.error = r.as_ref().err().copied();
        r.ok()
    }

    pub async fn refresh(&mut self, api: &impl ThreepidApi) {
        if let Some(list) = { let r = api.list().await; self.done(r) } {
            self.emails = list;
        }
    }

    /// «Add email»: asks for the link. On failure nothing is pending.
    pub async fn add(&mut self, api: &impl ThreepidApi, email: &str) {
        let email = email.trim();
        if !email.contains('@') || email.starts_with('@') || email.ends_with('@') || email.chars().any(char::is_whitespace) {
            self.error = Some(EmailError::Invalid);
            return;
        }
        let Some(secret) = new_secret() else { return self.error = Some(EmailError::Failed) };
        let r = api.request(&secret, email, 1).await;
        if let Some(sid) = self.done(r) {
            self.pending = Some(Pending { email: email.to_owned(), secret, sid, attempt: 1 });
        }
    }

    /// «Send again»: same secret, next attempt. A failure keeps the address pending.
    pub async fn resend(&mut self, api: &impl ThreepidApi) {
        let Some(p) = self.pending.as_mut() else { return };
        let r = api.request(&p.secret, &p.email, p.attempt + 1).await;
        self.error = r.as_ref().err().copied();
        if let Ok(sid) = r {
            p.attempt += 1;
            p.sid = sid;
        }
    }

    /// «I confirmed»: completes `add_3pid` with the password. Not confirmed yet or a wrong password keep it pending.
    pub async fn confirm(&mut self, api: &impl ThreepidApi, password: &str) {
        let Some(p) = self.pending.as_ref() else { return };
        let r = api.add(&p.secret, &p.sid, password).await;
        if self.done(r).is_some() {
            self.pending = None;
            self.refresh(api).await;
        }
    }

    pub fn cancel(&mut self) {
        self.pending = None;
        self.error = None;
    }

    pub async fn remove(&mut self, api: &impl ThreepidApi, email: &str) {
        let r = api.remove(email).await;
        if self.done(r).is_some() {
            self.refresh(api).await;
        }
    }
}

/// 128 random bits as hex: a valid Matrix client secret (8–255 of `[0-9a-zA-Z.=_-]`).
fn new_secret() -> Option<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).ok()?;
    Some(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn map_error(error: &matrix_sdk::Error) -> EmailError {
    match error.client_api_error_kind() {
        Some(ErrorKind::ThreepidInUse) => EmailError::InUse,
        Some(ErrorKind::ThreepidDenied) => EmailError::Denied,
        Some(ErrorKind::ThreepidAuthFailed) => EmailError::NotConfirmed,
        Some(ErrorKind::Unrecognized) => EmailError::Unsupported,
        Some(ErrorKind::LimitExceeded { .. }) => EmailError::RateLimited,
        _ if error.as_client_api_error().is_some() => EmailError::Failed,
        _ => EmailError::NoConnection,
    }
}

/// The token request of a server that cannot send mail: Synapse 400 M_UNKNOWN (reset) or M_THREEPID_MEDIUM_NOT_SUPPORTED (add),
/// Tuwunel 403 M_THREEPID_DENIED with a «not configured» text (shortcut: matched on that text, the errcode alone means «denied»).
pub(crate) fn mail_not_configured(e: &matrix_sdk::Error) -> bool {
    use matrix_sdk::ruma::api::error::ErrorBody;
    match e.client_api_error_kind() {
        Some(ErrorKind::Unknown | ErrorKind::ThreepidMediumNotSupported) => true,
        Some(ErrorKind::ThreepidDenied) => matches!(e.as_client_api_error().map(|x| &x.body), Some(ErrorBody::Standard(b)) if b.message.contains("not configured")),
        _ => false,
    }
}

/// The SDK's `Account` (get_3pids, request_3pid_email_token, add_3pid, delete_3pid), no endpoint written by hand.
pub struct SdkEmail<'a>(&'a matrix_sdk::Client);

impl ThreepidApi for SdkEmail<'_> {
    async fn list(&self) -> Result<Vec<String>, EmailError> {
        let r = self.0.account().get_3pids().await.map_err(|e| map_error(&e))?;
        Ok(r.threepids.into_iter().filter(|t| t.medium == Medium::Email).map(|t| t.address).collect())
    }

    async fn request(&self, secret: &str, email: &str, attempt: u32) -> Result<String, EmailError> {
        let secret = ClientSecret::parse(secret).map_err(|_| EmailError::Failed)?;
        let r = self.0.account().request_3pid_email_token(&secret, email, attempt.into()).await.map_err(|e| if mail_not_configured(&e) { EmailError::NotConfigured } else { map_error(&e) })?;
        Ok(r.sid.to_string())
    }

    async fn add(&self, secret: &str, sid: &str, password: &str) -> Result<(), EmailError> {
        let (secret, sid) = (ClientSecret::parse(secret).map_err(|_| EmailError::Failed)?, SessionId::parse(sid).map_err(|_| EmailError::Failed)?);
        let account = self.0.account();
        let user_id = self.0.user_id().ok_or(EmailError::Failed)?;
        // First try without auth: the server answers with the UIA session (or accepts a recent one).
        let info = match account.add_3pid(&secret, &sid, None).await {
            Ok(_) => return Ok(()),
            Err(e) => match e.as_uiaa_response() {
                Some(info) => info.clone(),
                None => return Err(map_error(&e)),
            },
        };
        if !info.flows.iter().any(|f| f.stages == [AuthType::Password]) {
            return Err(EmailError::Failed);
        }
        let mut auth = Password::new(UserIdentifier::Matrix(MatrixUserIdentifier::new(user_id.to_string())), password.to_owned());
        auth.session = info.session;
        account.add_3pid(&secret, &sid, Some(AuthData::Password(auth))).await.map(|_| ()).map_err(|e| {
            // A wrong password comes back as a repeated UIA challenge.
            if e.as_uiaa_response().is_some() { EmailError::WrongPassword } else { map_error(&e) }
        })
    }

    async fn remove(&self, email: &str) -> Result<(), EmailError> {
        self.0.account().delete_3pid(email, Medium::Email, None).await.map(|_| ()).map_err(|e| map_error(&e))
    }
}

impl AccountSession {
    /// The flow's network side for this account; `None` when signed out.
    pub fn email_api(&self) -> Option<SdkEmail<'_>> {
        self.client.as_ref().map(SdkEmail)
    }
}
