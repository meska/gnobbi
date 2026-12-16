//! «Reimposta identità»: the steps of the flow and what each engine answer does to them. No UI types.
use crate::{SafeWebUrl, verification::DeviceVerification};
use matrix_engine::{
    identity_reset::{ResetAuth, ResetError},
    recovery::RecoverySecret,
    verification::{DevicePassword, VerificationCommand, VerificationEvent},
};

pub enum Step {
    /// The question that names the consequence.
    Confirm,
    /// Waiting for the server to say which authentication it wants.
    Starting,
    /// UIA: the password; `error` is the last wrong try.
    Password { error: Option<ResetError> },
    /// OAuth: the approval page to open.
    Link(SafeWebUrl),
    /// Password sent, or approval awaited in the browser. `cancel`: only while the approval is awaited; after the
    /// password the server may already have replaced the identity, and the new key must come out.
    Working { cancel: bool },
    /// The new recovery key, shown once; only «Fatto» (after copy/save/«I kept it elsewhere») drops it.
    Key { secret: RecoverySecret, kept: bool },
    Failed(ResetError),
}

pub fn error_text(error: ResetError) -> &'static str {
    use crate::i18n::t;
    match error {
        ResetError::WrongPassword => t("Incorrect password"),
        ResetError::Unsupported => t("The server asks for a confirmation that is not supported here"),
        ResetError::Transport | ResetError::Deadline => t("Server unreachable: try again"),
        ResetError::RecoveryNotCreated => t("Identity reset, recovery key not created: regenerate it in Devices"),
        _ => t("Failed. Try again."),
    }
}

impl DeviceVerification {
    pub fn open_identity_reset(&mut self) {
        self.identity.get_or_insert(Step::Confirm);
    }

    /// A command is still on its way: a password typed now would be taken and lost.
    pub fn identity_busy(&self) -> bool {
        self.pending.is_some()
    }

    fn send_identity(&mut self, step: Step, command: VerificationCommand) -> bool {
        if self.pending.is_some() {
            return false;
        }
        (self.identity, self.pending) = (Some(step), Some(command));
        true
    }

    pub fn start_identity_reset(&mut self) -> bool {
        matches!(self.identity, Some(Step::Confirm)) && self.send_identity(Step::Starting, VerificationCommand::StartIdentityReset { account_id: self.account })
    }

    /// The password lives only in the command.
    pub fn submit_identity_password(&mut self, mut password: zeroize::Zeroizing<String>) -> bool {
        let account_id = self.account;
        !password.is_empty()
            && matches!(self.identity, Some(Step::Password { .. }))
            && self.send_identity(Step::Working { cancel: false }, VerificationCommand::ConfirmIdentityReset { account_id, password: Some(DevicePassword::new(std::mem::take(&mut *password))) })
    }

    /// «Apri link»: the approval page to open; the engine starts waiting for the approval.
    pub fn open_identity_link(&mut self) -> Option<SafeWebUrl> {
        let Some(Step::Link(url)) = &self.identity else { return None };
        let url = url.clone();
        let account_id = self.account;
        self.send_identity(Step::Working { cancel: true }, VerificationCommand::ConfirmIdentityReset { account_id, password: None }).then_some(url)
    }

    /// Closes the flow at any step but the key (that one ends with `confirm_identity_key_saved`).
    pub fn cancel_identity_reset(&mut self) {
        if matches!(self.identity, Some(Step::Key { .. } | Step::Working { cancel: false }) | None) {
            return;
        }
        if !matches!(self.identity, Some(Step::Confirm | Step::Failed(_))) {
            self.pending = Some(VerificationCommand::CancelIdentityReset { account_id: self.account });
        }
        self.identity = None;
    }

    pub fn confirm_identity_key_saved(&mut self) {
        if matches!(self.identity, Some(Step::Key { kept: true, .. })) {
            self.identity = None;
        }
    }

    pub(crate) fn apply_identity(&mut self, event: VerificationEvent) {
        // A new key is never dropped, even after «Annulla»: the identity was replaced and this is the only time it is shown.
        if let VerificationEvent::IdentityResetDone { result: Ok(secret), .. } = event {
            self.identity = Some(Step::Key { secret, kept: false });
            return;
        }
        // After a cancel the other late answers of the engine find no flow and are dropped.
        let Some(step) = &mut self.identity else { return };
        match event {
            VerificationEvent::IdentityResetAuth { auth: ResetAuth::Password, .. } => *step = Step::Password { error: None },
            VerificationEvent::IdentityResetAuth { auth: ResetAuth::OAuth { approval_url }, .. } => {
                // Only https: the page asks for the account's approval.
                *step = SafeWebUrl::parse(&approval_url).filter(|u| u.as_str().starts_with("https://")).map_or(Step::Failed(ResetError::Unsupported), Step::Link);
            }
            VerificationEvent::IdentityResetDone { result: Err(ResetError::Cancelled), .. } => self.identity = None,
            VerificationEvent::IdentityResetDone { result: Err(ResetError::WrongPassword), .. } => *step = Step::Password { error: Some(ResetError::WrongPassword) },
            VerificationEvent::IdentityResetDone { result: Err(error), .. } => *step = Step::Failed(error),
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::AccountId;

    fn auth(a: AccountId, auth: ResetAuth) -> VerificationEvent {
        VerificationEvent::IdentityResetAuth { account_id: a, auth }
    }
    fn done(a: AccountId, result: Result<RecoverySecret, ResetError>) -> VerificationEvent {
        VerificationEvent::IdentityResetDone { account_id: a, result }
    }

    #[test]
    fn password_flow_retries_after_a_wrong_password_and_shows_the_key_once() {
        let a = AccountId::new(1);
        let mut v = DeviceVerification::new(a);
        v.open_identity_reset();
        assert!(v.pending.is_none(), "the question alone sends nothing");
        assert!(v.start_identity_reset());
        assert!(matches!(v.pending.take(), Some(VerificationCommand::StartIdentityReset { .. })));
        v.apply(auth(a, ResetAuth::Password));
        assert!(!v.submit_identity_password(String::new().into()));
        assert!(v.submit_identity_password("pw".to_owned().into()));
        assert!(matches!(v.pending.take(), Some(VerificationCommand::ConfirmIdentityReset { password: Some(_), .. })));
        v.apply(done(a, Err(ResetError::WrongPassword)));
        assert!(matches!(v.identity, Some(Step::Password { error: Some(_) })));
        assert!(v.submit_identity_password("pw2".to_owned().into()));
        v.pending = None;
        v.apply(done(a, Ok(RecoverySecret::fixture("EsTx abcd"))));
        v.confirm_identity_key_saved();
        assert!(v.identity.is_some(), "not before the key is kept");
        if let Some(Step::Key { kept, .. }) = &mut v.identity {
            *kept = true;
        }
        v.confirm_identity_key_saved();
        assert!(v.identity.is_none());
    }

    #[test]
    fn oauth_opens_the_link_then_waits_and_a_bad_link_is_refused() {
        let a = AccountId::new(1);
        let mut v = DeviceVerification::new(a);
        v.open_identity_reset();
        v.start_identity_reset();
        v.pending = None;
        v.apply(auth(a, ResetAuth::OAuth { approval_url: "https://mas.example/reset".into() }));
        assert!(v.open_identity_link().is_some());
        assert!(matches!(v.pending.take(), Some(VerificationCommand::ConfirmIdentityReset { password: None, .. })));
        v.cancel_identity_reset();
        assert!(v.identity.is_none() && matches!(v.pending, Some(VerificationCommand::CancelIdentityReset { .. })));
        v.apply(done(a, Err(ResetError::Cancelled)));
        assert!(v.identity.is_none(), "a late answer does not reopen the flow");

        v.pending = None;
        v.open_identity_reset();
        v.start_identity_reset();
        v.apply(auth(a, ResetAuth::OAuth { approval_url: "javascript:alert(1)".into() }));
        assert!(matches!(v.identity, Some(Step::Failed(ResetError::Unsupported))));
    }

    #[test]
    fn a_new_key_is_shown_even_after_cancel_and_the_password_cannot_be_cancelled() {
        let a = AccountId::new(1);
        let mut v = DeviceVerification::new(a);
        v.open_identity_reset();
        v.start_identity_reset();
        v.cancel_identity_reset();
        assert!(v.identity.is_none() && matches!(v.pending.take(), Some(VerificationCommand::CancelIdentityReset { .. })), "«Annulla» while starting");

        v.open_identity_reset();
        v.start_identity_reset();
        v.pending = None;
        v.apply(auth(a, ResetAuth::Password));
        assert!(v.submit_identity_password("pw".to_owned().into()));
        v.pending = None;
        v.cancel_identity_reset();
        assert!(matches!(v.identity, Some(Step::Working { cancel: false })) && v.pending.is_none(), "no way out after the password");

        v.apply(done(a, Err(ResetError::Failed)));
        v.cancel_identity_reset();
        v.open_identity_reset();
        v.start_identity_reset();
        v.pending = None;
        v.apply(auth(a, ResetAuth::OAuth { approval_url: "https://mas.example/reset".into() }));
        assert!(v.open_identity_link().is_some());
        v.cancel_identity_reset();
        assert!(v.identity.is_none());
        v.apply(done(a, Ok(RecoverySecret::fixture("EsTx abcd"))));
        assert!(matches!(v.identity, Some(Step::Key { kept: false, .. })), "the server had already accepted: the key is shown");
    }

    #[test]
    fn declining_the_question_sends_nothing_and_a_failure_can_be_closed_and_reopened() {
        let a = AccountId::new(1);
        let mut v = DeviceVerification::new(a);
        v.open_identity_reset();
        v.cancel_identity_reset();
        assert!(v.identity.is_none() && v.pending.is_none(), "«Cancel» on the question: no command, no flow");
        v.open_identity_reset();
        v.start_identity_reset();
        v.pending = None;
        v.apply(done(a, Err(ResetError::Transport)));
        assert!(matches!(v.identity, Some(Step::Failed(ResetError::Transport))));
        v.cancel_identity_reset();
        assert!(v.identity.is_none() && v.pending.is_none(), "«Close» after a failure sends no cancel");
        v.open_identity_reset();
        assert!(v.start_identity_reset(), "a new attempt starts from the question");
    }

    #[test]
    fn an_approval_page_must_be_https() {
        let a = AccountId::new(1);
        let mut v = DeviceVerification::new(a);
        v.open_identity_reset();
        v.start_identity_reset();
        v.apply(auth(a, ResetAuth::OAuth { approval_url: "http://mas.example/reset".into() }));
        assert!(matches!(v.identity, Some(Step::Failed(ResetError::Unsupported))));
    }
}
