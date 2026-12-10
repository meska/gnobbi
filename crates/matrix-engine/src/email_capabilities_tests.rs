// email_capabilities against a scripted fake homeserver. Included by auth_tests (reuses `session`).
use crate::email_capabilities::{EmailCapabilities, EmailFeature};

/// Routes by path: (path fragment, status, body); anything else is 404 M_UNRECOGNIZED.
async fn routed(routes: Vec<(&'static str, u16, &'static str)>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = s.read(&mut buf).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).to_string();
            let line = head.lines().next().unwrap_or("").to_owned();
            let (status, body) = routes.iter().find(|r| line.contains(r.0)).map(|r| (r.1, r.2))
                .unwrap_or((404, r#"{"errcode":"M_UNRECOGNIZED","error":"x"}"#));
            let reply = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = s.write_all(reply.as_bytes()).await;
            let _ = s.shutdown().await;
        }
    });
    url
}

const LOGIN_PW: &str = r#"{"flows":[{"type":"m.login.password"}]}"#;
const LOGIN_SSO: &str = r#"{"flows":[{"type":"m.login.sso"}]}"#;
const REG_EMAIL: &str = r#"{"flows":[{"stages":["m.login.email.identity","m.login.dummy"]}],"params":{},"session":"S"}"#;
const REG_DUMMY: &str = r#"{"flows":[{"stages":["m.login.dummy"]}],"params":{},"session":"S"}"#;
const CAPS_OFF: &str = r#"{"capabilities":{"m.3pid_changes":{"enabled":false}}}"#;
const CAPS_ON: &str = r#"{"capabilities":{"m.3pid_changes":{"enabled":true}}}"#;

fn read(routes: Vec<(&'static str, u16, &'static str)>) -> EmailCapabilities {
    runtime().block_on(async {
        let url = routed(routes).await;
        session(&url).await.email_capabilities().await
    })
}

#[test]
fn email_flows_present_are_read_from_login_register_and_capabilities() {
    let c = read(vec![("/login", 200, LOGIN_PW), ("/register", 401, REG_EMAIL), ("/capabilities", 200, CAPS_ON)]);
    assert_eq!(c, EmailCapabilities { can_manage_3pid: true, can_reset_password: true, can_email_pusher: true, registration_email: true });
}

#[test]
fn email_flows_absent_switch_features_off() {
    let c = read(vec![("/login", 200, LOGIN_SSO), ("/register", 401, REG_DUMMY), ("/capabilities", 200, CAPS_OFF)]);
    assert_eq!(c, EmailCapabilities { can_manage_3pid: false, can_reset_password: false, can_email_pusher: true, registration_email: false });
}

#[test]
fn server_without_the_endpoints_is_optimistic_until_the_first_call() {
    // Everything 404 M_UNRECOGNIZED (Tuwunel-like): nothing proves absence.
    let c = read(vec![]);
    assert_eq!(c, EmailCapabilities::UNKNOWN);
}

#[test]
fn first_call_unrecognized_or_threepid_error_is_remembered() {
    let err = |status: u16, body: &'static str| -> matrix_sdk::Error {
        runtime().block_on(async {
            let url = routed(vec![("/", status, body)]).await;
            let s = session(&url).await;
            s.client.as_ref().unwrap().account().change_password("x", None).await.unwrap_err().into()
        })
    };
    let unrec = err(404, r#"{"errcode":"M_UNRECOGNIZED","error":"x"}"#);
    let denied = err(403, r#"{"errcode":"M_THREEPID_DENIED","error":"no"}"#);
    let other = err(403, r#"{"errcode":"M_FORBIDDEN","error":"no"}"#);
    let mut c = EmailCapabilities::UNKNOWN;
    assert!(!c.learn(EmailFeature::Manage3pid, &other));
    assert_eq!(c, EmailCapabilities::UNKNOWN);
    assert!(c.learn(EmailFeature::ResetPassword, &unrec));
    assert!(c.learn(EmailFeature::EmailPusher, &denied));
    assert!(c.can_manage_3pid && !c.can_reset_password && !c.can_email_pusher);
}
