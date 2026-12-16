// email_account: the state machine against a fake `ThreepidApi`, and the SDK adapter against a scripted homeserver.
use crate::email_account::{EmailError, EmailFlow, ThreepidApi};
use std::cell::RefCell;

/// Scripted answers; records the calls (never the password) so the tests can read what the flow sent.
#[derive(Default)]
struct Fake {
    list: RefCell<Vec<String>>,
    request: RefCell<Vec<Result<String, EmailError>>>,
    add: RefCell<Vec<Result<(), EmailError>>>,
    calls: RefCell<Vec<String>>,
}

impl ThreepidApi for Fake {
    async fn list(&self) -> Result<Vec<String>, EmailError> {
        Ok(self.list.borrow().clone())
    }
    async fn request(&self, secret: &str, email: &str, attempt: u32) -> Result<String, EmailError> {
        self.calls.borrow_mut().push(format!("request {secret} {email} {attempt}"));
        self.request.borrow_mut().remove(0)
    }
    async fn add(&self, secret: &str, sid: &str, password: &str) -> Result<(), EmailError> {
        assert_eq!(password, "pw");
        self.calls.borrow_mut().push(format!("add {secret} {sid}"));
        let r = self.add.borrow_mut().remove(0);
        if r.is_ok() {
            self.list.borrow_mut().push("a@x.test".into());
        }
        r
    }
    async fn remove(&self, email: &str) -> Result<(), EmailError> {
        self.list.borrow_mut().retain(|e| e != email);
        Ok(())
    }
}

fn run<T>(f: impl std::future::Future<Output = T>) -> T {
    runtime().block_on(f)
}

#[test]
fn email_requested_then_confirmed_then_added() {
    let api = Fake::default();
    api.request.borrow_mut().extend([Ok("sid1".into()), Ok("sid2".into())]);
    api.add.borrow_mut().extend([Err(EmailError::NotConfirmed), Err(EmailError::WrongPassword), Ok(())]);
    let mut flow = EmailFlow::default();
    run(async {
        flow.add(&api, " a@x.test ").await;
        assert_eq!(flow.view().pending.as_deref(), Some("a@x.test"));
        flow.resend(&api).await;
        flow.confirm(&api, "pw").await;
        assert_eq!((flow.view().error, flow.view().pending.is_some()), (Some(EmailError::NotConfirmed), true), "link not opened yet: still pending");
        flow.confirm(&api, "pw").await;
        assert_eq!((flow.view().error, flow.view().pending.is_some()), (Some(EmailError::WrongPassword), true));
        flow.confirm(&api, "pw").await;
    });
    let v = flow.view();
    assert_eq!((v.emails, v.pending, v.error), (vec!["a@x.test".to_owned()], None, None));
    let calls = api.calls.borrow();
    let secret = calls[0].split(' ').nth(1).unwrap();
    assert!(calls[0].ends_with("a@x.test 1") && calls[1].ends_with("a@x.test 2"), "{calls:?}");
    assert!(calls[1].starts_with(&format!("request {secret} ")) && calls[2] == format!("add {secret} sid2"), "same secret, latest sid: {calls:?}");
}

#[test]
fn server_refusals_leave_nothing_pending() {
    for e in [EmailError::InUse, EmailError::Denied, EmailError::NotConfigured, EmailError::Unsupported] {
        let api = Fake::default();
        api.request.borrow_mut().push(Err(e));
        let mut flow = EmailFlow::default();
        run(flow.add(&api, "a@x.test"));
        assert_eq!((flow.view().error, flow.view().pending), (Some(e), None));
    }
    let mut flow = EmailFlow::default();
    run(flow.add(&Fake::default(), "not an address"));
    assert_eq!(flow.view().error, Some(EmailError::Invalid));
}

#[test]
fn remove_drops_the_address_and_cancel_forgets_the_pending_one() {
    let api = Fake::default();
    *api.list.borrow_mut() = vec!["a@x.test".into(), "b@x.test".into()];
    api.request.borrow_mut().push(Ok("s".into()));
    let mut flow = EmailFlow::default();
    run(async {
        flow.refresh(&api).await;
        flow.remove(&api, "a@x.test").await;
        flow.add(&api, "c@x.test").await;
    });
    assert_eq!(flow.view().emails, vec!["b@x.test".to_owned()]);
    flow.cancel();
    assert_eq!(flow.view().pending, None);
}

/// The SDK adapter end to end over HTTP: list keeps emails only, in-use and no-mail map to their lines, UIA password then add.
#[test]
fn sdk_adapter_maps_the_homeserver_answers() {
    let list = routed(vec![("/3pid", 200, r#"{"threepids":[{"medium":"email","address":"a@x.test","validated_at":1,"added_at":1},{"medium":"msisdn","address":"1","validated_at":1,"added_at":1}]}"#)]);
    let in_use = routed(vec![("requestToken", 400, r#"{"errcode":"M_THREEPID_IN_USE","error":"x"}"#)]);
    let no_mail = routed(vec![("requestToken", 400, r#"{"errcode":"M_UNKNOWN","error":"x"}"#)]);
    let synapse_no_mail = routed(vec![("requestToken", 400, r#"{"errcode":"M_THREEPID_MEDIUM_NOT_SUPPORTED","error":"Adding an email to your account is disabled on this server"}"#)]);
    let tuwunel_no_mail = routed(vec![("requestToken", 403, r#"{"errcode":"M_THREEPID_DENIED","error":"Email verification is not configured"}"#)]);
    let uia = routed(vec![("/3pid/add", 401, r#"{"flows":[{"stages":["m.login.password"]}],"params":{},"session":"S"}"#)]);
    run(async {
        let (url, mut flow) = (list.await, EmailFlow::default());
        let s = session(&url).await;
        flow.refresh(&s.email_api().unwrap()).await;
        assert_eq!(flow.view().emails, vec!["a@x.test".to_owned()]);
        for (url, want) in [(in_use.await, EmailError::InUse), (no_mail.await, EmailError::NotConfigured), (synapse_no_mail.await, EmailError::NotConfigured), (tuwunel_no_mail.await, EmailError::NotConfigured)] {
            let (s, mut flow) = (session(&url).await, EmailFlow::default());
            flow.add(&s.email_api().unwrap(), "a@x.test").await;
            assert_eq!(flow.view().error, Some(want));
        }
        // The server asks for the password again after ours: wrong password.
        let s = session(&uia.await).await;
        assert_eq!(s.email_api().unwrap().add("abcdefgh12345678", "sid", "pw").await, Err(EmailError::WrongPassword));
    });
}
