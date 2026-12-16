// password_reset: the state machine against a fake `ResetApi`, the SDK adapter against a local HTTP server. Included by auth_tests.
use crate::password_reset::{PasswordReset, ResetApi, ResetCommand, ResetError, SdkReset, Step, run as reset_run};

/// Answers the scripted results and remembers what it was asked (never printed).
struct FakeApi {
    request: Mutex<Vec<Result<String, ResetError>>>,
    reset: Mutex<Vec<Result<(), ResetError>>>,
    seen: Mutex<Vec<String>>,
}
impl FakeApi {
    fn new(request: Vec<Result<String, ResetError>>, reset: Vec<Result<(), ResetError>>) -> Self {
        Self { request: Mutex::new(request), reset: Mutex::new(reset), seen: Mutex::new(vec![]) }
    }
}
impl ResetApi for FakeApi {
    async fn request(&self, secret: &str, email: &str, attempt: u32) -> Result<String, ResetError> {
        self.seen.lock().unwrap().push(format!("request {secret} {email} {attempt}"));
        self.request.lock().unwrap().remove(0)
    }
    async fn reset(&self, secret: &str, sid: &str, password: &str) -> Result<(), ResetError> {
        self.seen.lock().unwrap().push(format!("reset {secret} {sid} {password}"));
        self.reset.lock().unwrap().remove(0)
    }
}

fn drive(api: &FakeApi, machine: &mut PasswordReset, command: Option<ResetCommand>) {
    let event = runtime().block_on(reset_run(api, command.expect("a command")));
    machine.apply(event);
}

#[test]
fn reset_request_then_link_opened_then_done() {
    let api = FakeApi::new(vec![Ok("sid1".into())], vec![Ok(())]);
    let mut m = PasswordReset::new();
    assert_eq!(m.step(), Step::Email);
    let c = m.submit_email(" a@b.org ");
    assert!(m.busy());
    drive(&api, &mut m, c);
    assert_eq!((m.step(), m.busy(), m.error()), (Step::Link, false, None));
    m.link_opened();
    assert_eq!(m.step(), Step::Passwords);
    let c = m.submit_passwords("new-pass", "new-pass");
    drive(&api, &mut m, c);
    assert_eq!((m.step(), m.error()), (Step::Done, None));
    let seen = api.seen.lock().unwrap().clone();
    let secret = seen[0].split(' ').nth(1).unwrap().to_owned();
    assert_eq!(seen[0], format!("request {secret} a@b.org 1"));
    assert_eq!(seen[1], format!("reset {secret} sid1 new-pass"), "same secret, the sid the server gave, the typed password");
}

#[test]
fn local_checks_send_nothing() {
    let mut m = PasswordReset::new();
    assert!(m.submit_email("nobody").is_none());
    assert_eq!(m.error(), Some(ResetError::InvalidEmail));
    assert!(m.submit_passwords("a", "a").is_none(), "not on the password step");
    m.link_opened();
    assert_eq!(m.step(), Step::Email, "no link yet");
    let api = FakeApi::new(vec![Ok("s".into())], vec![]);
    let c = m.submit_email("a@b.org");
    assert!(m.submit_email("a@b.org").is_none(), "busy: one request at a time");
    drive(&api, &mut m, c);
    m.link_opened();
    assert!(m.submit_passwords("a", "b").is_none());
    assert_eq!(m.error(), Some(ResetError::Mismatch));
    assert!(m.submit_passwords("", "").is_none());
    assert_eq!(m.error(), Some(ResetError::EmptyPassword));
}

#[test]
fn server_errors_keep_the_step_except_link_not_opened() {
    let api = FakeApi::new(
        vec![Err(ResetError::NotFound), Ok("s".into()), Ok("s2".into())],
        vec![Err(ResetError::WeakPassword), Err(ResetError::NotConfirmed)],
    );
    let mut m = PasswordReset::new();
    let c = m.submit_email("a@b.org");
    drive(&api, &mut m, c);
    assert_eq!((m.step(), m.error()), (Step::Email, Some(ResetError::NotFound)));
    let c = m.submit_email("a@b.org");
    drive(&api, &mut m, c);
    m.link_opened();
    let c = m.submit_passwords("x", "x");
    drive(&api, &mut m, c);
    assert_eq!((m.step(), m.error()), (Step::Passwords, Some(ResetError::WeakPassword)), "retry with another password");
    let c = m.submit_passwords("y", "y");
    drive(&api, &mut m, c);
    assert_eq!((m.step(), m.error()), (Step::Link, Some(ResetError::NotConfirmed)), "back to the link step");
    // Resend from the link step: the attempt counter grows, the secret stays.
    let c = m.submit_email("a@b.org");
    drive(&api, &mut m, c);
    let seen = api.seen.lock().unwrap().clone();
    assert!(seen.last().unwrap().ends_with(" a@b.org 3"));
    m.back();
    assert_eq!(m.step(), Step::Email);
}

/// A local homeserver that sees the whole request (head and body): (needle, status, body) first match wins.
async fn scripted(mut routes: Vec<(&'static str, u16, &'static str)>) -> String {
    // The SDK asks /versions before the first request.
    routes.push(("/versions", 200, r#"{"versions":["v1.11"]}"#));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 16384];
            let n = s.read(&mut buf).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).to_string();
            let (status, body) = routes.iter().find(|r| head.contains(r.0)).map(|r| (r.1, r.2))
                .unwrap_or((404, r#"{"errcode":"M_UNRECOGNIZED","error":"x"}"#));
            let reply = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = s.write_all(reply.as_bytes()).await;
            let _ = s.shutdown().await;
        }
    });
    url
}

const UIA_EMAIL: &str = r#"{"flows":[{"stages":["m.login.email.identity"]}],"params":{},"session":"S"}"#;

fn sdk_flow(routes: Vec<(&'static str, u16, &'static str)>, email: &str, password: &str) -> PasswordReset {
    runtime().block_on(async {
        let url = scripted(routes).await;
        let api = SdkReset::for_url(&HomeserverUrl::parse(&url).unwrap(), None).await.unwrap();
        let mut m = PasswordReset::new();
        let c = m.submit_email(email).unwrap();
        m.apply(reset_run(&api, c).await);
        if m.step() == Step::Link {
            m.link_opened();
            let c = m.submit_passwords(password, password).unwrap();
            m.apply(reset_run(&api, c).await);
        }
        m
    })
}

#[test]
fn sdk_adapter_requests_the_token_then_changes_the_password_with_email_identity() {
    // The second change_password carries threepid_creds (the proof); the first has none and gets the UIA session.
    let m = sdk_flow(
        vec![
            ("requestToken", 200, r#"{"sid":"sid9"}"#),
            ("threepid_creds", 200, "{}"),
            ("/account/password", 401, UIA_EMAIL),
        ],
        "a@b.org",
        "new-pass",
    );
    assert_eq!((m.step(), m.error()), (Step::Done, None));
}

#[test]
fn sdk_adapter_maps_server_lines() {
    let not_found = r#"{"errcode":"M_THREEPID_NOT_FOUND","error":"x"}"#;
    let m = sdk_flow(vec![("requestToken", 400, not_found)], "a@b.org", "p");
    assert_eq!((m.step(), m.error()), (Step::Email, Some(ResetError::NotFound)));
    // Mail not configured: a plain 400 M_UNKNOWN.
    let m = sdk_flow(vec![("requestToken", 400, r#"{"errcode":"M_UNKNOWN","error":"x"}"#)], "a@b.org", "p");
    assert_eq!(m.error(), Some(ResetError::NotConfigured));
    // Tuwunel without mail: 403 M_THREEPID_DENIED saying so; a plain denial stays «denied».
    let m = sdk_flow(vec![("requestToken", 403, r#"{"errcode":"M_THREEPID_DENIED","error":"Email verification is not configured"}"#)], "a@b.org", "p");
    assert_eq!(m.error(), Some(ResetError::NotConfigured));
    let m = sdk_flow(vec![("requestToken", 403, r#"{"errcode":"M_THREEPID_DENIED","error":"nope"}"#)], "a@b.org", "p");
    assert_eq!(m.error(), Some(ResetError::Denied));
    // Link not opened: the UIA challenge comes back even with the proof.
    let m = sdk_flow(vec![("requestToken", 200, r#"{"sid":"s"}"#), ("/account/password", 401, UIA_EMAIL)], "a@b.org", "p");
    assert_eq!((m.step(), m.error()), (Step::Link, Some(ResetError::NotConfirmed)));
    // Policy: M_PASSWORD_TOO_SHORT after the proof.
    let weak = r#"{"errcode":"M_PASSWORD_TOO_SHORT","error":"x"}"#;
    let m = sdk_flow(vec![("requestToken", 200, r#"{"sid":"s"}"#), ("threepid_creds", 400, weak), ("/account/password", 401, UIA_EMAIL)], "a@b.org", "p");
    assert_eq!((m.step(), m.error()), (Step::Passwords, Some(ResetError::WeakPassword)));
}

#[test]
fn sdk_adapter_on_tuwunel_answers_without_a_uia_session() {
    // Tuwunel: 401 M_MISSING_TOKEN without flows to the first request, the stage accepted at once; 403 M_FORBIDDEN while the link is closed.
    let missing = r#"{"errcode":"M_MISSING_TOKEN","error":"x"}"#;
    let ok = vec![("requestToken", 200, r#"{"sid":"s"}"#), ("threepid_creds", 200, "{}"), ("/account/password", 401, missing)];
    let m = sdk_flow(ok, "a@b.org", "p");
    assert_eq!((m.step(), m.error()), (Step::Done, None));
    let closed = vec![("requestToken", 200, r#"{"sid":"s"}"#), ("threepid_creds", 403, r#"{"errcode":"M_FORBIDDEN","error":"x"}"#), ("/account/password", 401, missing)];
    let m = sdk_flow(closed, "a@b.org", "p");
    assert_eq!((m.step(), m.error()), (Step::Link, Some(ResetError::NotConfirmed)));
}

#[test]
fn sdk_adapter_refuses_a_bad_trust_root_and_keeps_tls() {
    runtime().block_on(async {
        let url = HomeserverUrl::parse(&scripted(vec![]).await).unwrap();
        assert!(matches!(SdkReset::for_url(&url, Some(b"not a pem")).await, Err(ResetError::Failed)));
    });
}
