//! Settings → Notifications → «Email notifications»: one switch per confirmed address, backed by an email pusher
//! (`kind: email`, `app_id: m.email`, `pushkey` = address). `EmailPushFlow` is the state machine over an `EmailPushApi`
//! (the SDK adapter below, a fake in the tests). Never logs addresses' owners' secrets: nothing but addresses passes through.
use crate::auth::AccountSession;
use matrix_sdk::ruma::{
    api::client::push::{EmailPusherData, Pusher, PusherIds, PusherInit, PusherKind, get_pushers},
    api::error::ErrorKind,
    thirdparty::Medium,
};

const APP_ID: &str = "m.email";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailPushError {
    /// M_UNRECOGNIZED / M_THREEPID_*: this server has no email pushers.
    Unsupported,
    Failed,
}

#[allow(async_fn_in_trait)] // used with concrete types only
pub trait EmailPushApi {
    /// Confirmed email addresses of the account (`get_3pids`).
    async fn addresses(&self) -> Result<Vec<String>, EmailPushError>;
    /// Pushkeys of the existing `m.email` pushers (`get_pushers`).
    async fn pushed(&self) -> Result<Vec<String>, EmailPushError>;
    async fn set(&self, address: &str, on: bool) -> Result<(), EmailPushError>;
}

/// What the Notifications section draws: nothing when `rows` is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmailPushView {
    pub rows: Vec<(String, bool)>,
}

#[derive(Debug)]
pub enum EmailPushCommand {
    Refresh,
    Set(String, bool),
}

#[derive(Default)]
pub struct EmailPushFlow {
    rows: Vec<(String, bool)>,
    /// The server (or the capability probe) said no: the section stays hidden for this session.
    unsupported: bool,
}

impl EmailPushFlow {
    pub fn view(&self) -> EmailPushView {
        EmailPushView { rows: if self.unsupported { Vec::new() } else { self.rows.clone() } }
    }

    /// `supported` comes from `EmailCapabilities`: manage 3pids and email pusher.
    pub async fn refresh(&mut self, api: &impl EmailPushApi, supported: bool) {
        self.unsupported = !supported;
        if self.unsupported {
            return;
        }
        match (api.addresses().await, api.pushed().await) {
            (Ok(addresses), Ok(pushed)) => self.rows = addresses.into_iter().map(|a| { let on = pushed.contains(&a); (a, on) }).collect(),
            (Err(EmailPushError::Unsupported), _) | (_, Err(EmailPushError::Unsupported)) => self.unsupported = true,
            // A failed read keeps what was shown.
            _ => (),
        }
    }

    /// Switch flipped. A failure leaves the row as the server has it (re-read), so the switch springs back.
    pub async fn set(&mut self, api: &impl EmailPushApi, address: &str, on: bool) {
        if !self.rows.iter().any(|(a, _)| a == address) {
            return;
        }
        match api.set(address, on).await {
            Ok(()) => self.rows.iter_mut().filter(|(a, _)| a == address).for_each(|r| r.1 = on),
            Err(EmailPushError::Unsupported) => self.unsupported = true,
            Err(EmailPushError::Failed) => self.refresh(api, true).await,
        }
    }
}

fn map_error(error: &matrix_sdk::Error) -> EmailPushError {
    match error.client_api_error_kind() {
        Some(ErrorKind::Unrecognized) => EmailPushError::Unsupported,
        Some(kind) if kind.errcode().as_str().starts_with("M_THREEPID_") => EmailPushError::Unsupported,
        _ => EmailPushError::Failed,
    }
}

fn pusher(address: &str) -> Pusher {
    PusherInit {
        ids: PusherIds::new(address.to_owned(), APP_ID.to_owned()),
        kind: PusherKind::Email(EmailPusherData::new()),
        app_display_name: "Gnobbi".to_owned(),
        device_display_name: address.to_owned(),
        profile_tag: None,
        lang: "en".to_owned(),
    }
    .into()
}

pub struct SdkEmailPush<'a>(&'a matrix_sdk::Client);

impl EmailPushApi for SdkEmailPush<'_> {
    async fn addresses(&self) -> Result<Vec<String>, EmailPushError> {
        let r = self.0.account().get_3pids().await.map_err(|e| map_error(&e))?;
        Ok(r.threepids.into_iter().filter(|t| t.medium == Medium::Email).map(|t| t.address).collect())
    }

    async fn pushed(&self) -> Result<Vec<String>, EmailPushError> {
        let r = self.0.send(get_pushers::v3::Request::new()).await.map_err(|e| map_error(&e.into()))?;
        Ok(r.pushers.into_iter().filter(|p| p.ids.app_id == APP_ID && matches!(p.kind, PusherKind::Email(_))).map(|p| p.ids.pushkey).collect())
    }

    async fn set(&self, address: &str, on: bool) -> Result<(), EmailPushError> {
        let pusher_api = self.0.pusher();
        if on {
            pusher_api.set(pusher(address), false).await
        } else {
            pusher_api.delete(PusherIds::new(address.to_owned(), APP_ID.to_owned())).await
        }
        .map_err(|e| map_error(&e))
    }
}

impl AccountSession {
    /// The flow's network side; `None` when signed out.
    pub fn email_push_api(&self) -> Option<SdkEmailPush<'_>> {
        self.client.as_ref().map(SdkEmailPush)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        addresses: Vec<String>,
        pushers: RefCell<Vec<String>>,
        fail: RefCell<Option<EmailPushError>>,
    }

    impl EmailPushApi for Fake {
        async fn addresses(&self) -> Result<Vec<String>, EmailPushError> {
            Ok(self.addresses.clone())
        }
        async fn pushed(&self) -> Result<Vec<String>, EmailPushError> {
            Ok(self.pushers.borrow().clone())
        }
        async fn set(&self, address: &str, on: bool) -> Result<(), EmailPushError> {
            if let Some(e) = self.fail.borrow_mut().take() {
                return Err(e);
            }
            let mut p = self.pushers.borrow_mut();
            p.retain(|a| a != address);
            if on {
                p.push(address.to_owned());
            }
            Ok(())
        }
    }

    fn run<T>(f: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
    }

    fn fake() -> Fake {
        Fake { addresses: vec!["a@x.test".into(), "b@x.test".into()], pushers: RefCell::new(vec!["b@x.test".into()]), ..Default::default() }
    }

    #[test]
    fn initial_state_comes_from_existing_pushers_and_switch_creates_then_removes() {
        let api = fake();
        let mut flow = EmailPushFlow::default();
        run(async {
            flow.refresh(&api, true).await;
            assert_eq!(flow.view().rows, [("a@x.test".to_owned(), false), ("b@x.test".to_owned(), true)]);
            flow.set(&api, "a@x.test", true).await;
            assert_eq!(*api.pushers.borrow(), ["b@x.test", "a@x.test"], "pusher created");
            flow.set(&api, "b@x.test", false).await;
            assert_eq!(*api.pushers.borrow(), ["a@x.test"], "pusher removed");
        });
        assert_eq!(flow.view().rows, [("a@x.test".to_owned(), true), ("b@x.test".to_owned(), false)]);
    }

    #[test]
    fn hidden_without_confirmed_email_or_server_support_and_failure_springs_back() {
        let mut flow = EmailPushFlow::default();
        run(async {
            flow.refresh(&Fake::default(), true).await;
            assert!(flow.view().rows.is_empty(), "no confirmed email");
            let api = fake();
            flow.refresh(&api, false).await;
            assert!(flow.view().rows.is_empty(), "server without support");
            flow.refresh(&api, true).await;
            *api.fail.borrow_mut() = Some(EmailPushError::Failed);
            flow.set(&api, "a@x.test", true).await;
            assert_eq!(flow.view().rows[0], ("a@x.test".to_owned(), false), "switch back");
            *api.fail.borrow_mut() = Some(EmailPushError::Unsupported);
            flow.set(&api, "a@x.test", true).await;
            assert!(flow.view().rows.is_empty(), "M_UNRECOGNIZED hides the section");
        });
    }

    #[test]
    fn pusher_body_is_what_synapse_expects() {
        assert_eq!(
            serde_json::to_value(pusher("a@x.test")).unwrap(),
            serde_json::json!({"pushkey": "a@x.test", "app_id": "m.email", "app_display_name": "Gnobbi", "kind": "email",
                "device_display_name": "a@x.test", "lang": "en", "data": {}})
        );
    }
}
