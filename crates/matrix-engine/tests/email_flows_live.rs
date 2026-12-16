//! The three email flows (add address, «Forgot password?», email pusher) through the engine adapters against a real homeserver
//! with a fake SMTP sink. Launcher: `tools/email_flows_e2e.py synapse|tuwunel` (sets `EMAIL_FLOWS=<cfg json>`, 0600; skipped without it).
//! cfg: {kind, url, ca, mail_dir, accounts:{alice|bob|carol:{password, token}}}. The mail sink writes mail-N.json {to, subject, links}.
//! Passwords, tokens and links are never printed. Independent checks use the fixture token over raw HTTPS (same CA, no bypass).
#![cfg(all(feature = "sdk", unix))]
use matrix_domain::AccountId;
use matrix_engine::{
    auth::AccountSession,
    email_account::{EmailError, EmailFlow},
    email_push::EmailPushFlow,
    password_reset::{PasswordReset, ResetError, SdkReset, Step, run as reset_run},
    signin::{PasswordSignIn, Secret},
};
use serde_json::Value;
use std::{os::unix::fs::DirBuilderExt, path::PathBuf, time::Duration};

struct Env {
    cfg: Value,
    http: reqwest::Client,
    dir: PathBuf,
}

fn env() -> Option<Env> {
    let cfg: Value = serde_json::from_slice(&std::fs::read(std::env::var("EMAIL_FLOWS").ok()?).unwrap()).unwrap();
    if cfg["smtp"] == false { return None; } // the server has no mail: only `f_` runs, through `env_any`
    env_of(cfg)
}

fn env_any() -> Option<Env> {
    env_of(serde_json::from_slice(&std::fs::read(std::env::var("EMAIL_FLOWS").ok()?).unwrap()).unwrap())
}

fn env_of(cfg: Value) -> Option<Env> {
    let ca = reqwest::Certificate::from_pem(&std::fs::read(cfg["ca"].as_str().unwrap()).unwrap()).unwrap();
    let http = reqwest::Client::builder().add_root_certificate(ca).timeout(Duration::from_secs(20)).build().unwrap();
    let dir = std::env::current_exe().unwrap().parent().unwrap().join(format!("gnobbi-test-emailflows-{}", std::process::id()));
    Some(Env { cfg, http, dir })
}

impl Env {
    fn kind(&self) -> &str { self.cfg["kind"].as_str().unwrap() }
    fn pw(&self, who: &str) -> String { self.cfg["accounts"][who]["password"].as_str().unwrap().to_owned() }
    fn url(&self, path: &str) -> String { format!("{}{}", self.cfg["url"].as_str().unwrap().trim_end_matches('/'), path) }

    async fn login(&self, who: &str, password: &str) -> Result<AccountSession, String> {
        let root = self.dir.join(format!("{who}-{}", rand_suffix()));
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&root).unwrap();
        let ca = std::fs::read(self.cfg["ca"].as_str().unwrap()).unwrap();
        PasswordSignIn::new(root, AccountId::new(1), self.cfg["url"].as_str().unwrap().into(), format!("@{who}:matrix-desktop.test"),
            Secret::new(password.into()).unwrap(), Secret::new("gnobbi-test-phrase-0123456789".into()).unwrap(), Some(ca))
            .map_err(|e| format!("{e:?}"))?
            .run().await.map_err(|e| format!("{e:?}"))
    }

    /// Raw GET with the fixture token: (status, json).
    async fn raw(&self, who: &str, path: &str) -> (u16, Value) {
        let r = self.http.get(self.url(path)).bearer_auth(self.cfg["accounts"][who]["token"].as_str().unwrap()).send().await.unwrap();
        (r.status().as_u16(), serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null))
    }

    async fn post_json(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self.http.post(self.url(path)).header("content-type", "application/json").body(body.to_string()).send().await.unwrap();
        (r.status().as_u16(), serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null))
    }

    /// The next unread mail for `to`; marks it read. Polls the sink dir, at most 20 s.
    async fn mail_links(&self, to: &str) -> Vec<String> {
        let dir = self.cfg["mail_dir"].as_str().unwrap();
        for _ in 0..100 {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !name.starts_with("mail-") || !name.ends_with(".json") { continue; }
                let m: Value = serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap();
                if m["to"].as_array().unwrap().iter().any(|t| t.as_str().is_some_and(|t| t.eq_ignore_ascii_case(to))) {
                    std::fs::rename(e.path(), e.path().with_extension("read")).unwrap();
                    return m["links"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_owned()).collect();
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("no mail for the address within 20 s (server did not send)");
    }

    /// The server may throttle verification links (Tuwunel: 429 after a few): wait and retry, up to 90 s.
    async fn send_retry(&self, build: impl Fn() -> reqwest::RequestBuilder) -> reqwest::Response {
        for _ in 0..18 {
            let r = build().send().await.unwrap();
            if r.status().as_u16() != 429 { return r; }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        panic!("verification link still throttled (429) after 90 s");
    }

    /// Opens the verification link like a browser: GET, and if the page is a POST form (Tuwunel) submits its hidden fields.
    async fn open_link(&self, links: &[String]) {
        let link = links.iter().find(|l| l.contains("token") || l.contains("validate") || l.contains("submit")).expect("a verification link in the mail");
        let page = self.send_retry(|| self.http.get(link)).await;
        let (status, base) = (page.status(), page.url().clone());
        let html = String::from_utf8_lossy(&page.bytes().await.unwrap()).into_owned();
        assert!(status.is_success(), "link answered {status}");
        if let Some(i) = html.to_lowercase().find("<form") {
            let form = &html[i..];
            let attr = |s: &str, name: &str| s.split(&format!("{name}=\"")).nth(1).and_then(|r| r.split('"').next()).map(str::to_owned);
            let action = attr(form, "action").unwrap_or_default();
            let mut body = url::form_urlencoded::Serializer::new(String::new());
            for inp in form.split("<input").skip(1) {
                let tag = inp.split('>').next().unwrap();
                if let Some(n) = attr(tag, "name") { body.append_pair(&n, &attr(tag, "value").unwrap_or_default()); }
            }
            let (target, body) = (base.join(&action).unwrap(), body.finish());
            let r = self.send_retry(|| self.http.post(target.clone()).header("content-type", "application/x-www-form-urlencoded").body(body.clone())).await;
            assert!(r.status().is_success(), "link form answered {}", r.status());
        }
    }

    /// Add `addr` to `who` through the Settings → Email flow, opening the mail link, and return the session.
    async fn bind(&self, who: &str, addr: &str) -> (AccountSession, EmailFlow) {
        let session = self.login(who, &self.pw(who)).await.expect("login");
        let api = session.email_api().expect("signed in");
        let mut flow = EmailFlow::default();
        flow.add(&api, addr).await;
        assert_eq!((flow.view().error, flow.view().pending.as_deref()), (None, Some(addr)), "add requests the link");
        self.open_link(&self.mail_links(addr).await).await;
        flow.confirm(&api, &self.pw(who)).await;
        assert_eq!(flow.view().error, None, "confirm after the link");
        assert!(flow.view().emails.iter().any(|a| a == addr), "the address is listed");
        drop(api);
        (session, flow)
    }
}

fn rand_suffix() -> u128 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() }

fn three_pids(v: &Value) -> Vec<String> {
    v["threepids"].as_array().map(|a| a.iter().filter(|t| t["medium"] == "email").map(|t| t["address"].as_str().unwrap().to_owned()).collect()).unwrap_or_default()
}

/// (a) Settings → Email: add, not confirmed yet, wrong password, link opened, listed by get_3pids; address of another account is refused; remove.
#[tokio::test]
async fn a_add_email_and_open_link() {
    let Some(e) = env() else { return };
    let addr = "alice@mail.test";
    let session = e.login("alice", &e.pw("alice")).await.expect("login");
    let api = session.email_api().unwrap();
    let mut flow = EmailFlow::default();
    flow.refresh(&api).await;
    assert_eq!((flow.view().error, flow.view().emails.len()), (None, 0), "{}: fresh account has no email", e.kind());
    flow.add(&api, addr).await;
    assert_eq!((flow.view().error, flow.view().pending.as_deref()), (None, Some(addr)));
    let links = e.mail_links(addr).await;
    flow.confirm(&api, &e.pw("alice")).await;
    assert_eq!(flow.view().error, Some(EmailError::NotConfirmed), "«I confirmed» before the link");
    assert!(flow.view().pending.is_some(), "still pending after NotConfirmed");
    e.open_link(&links).await;
    flow.confirm(&api, "definitely-not-the-password").await;
    assert_eq!(flow.view().error, Some(EmailError::WrongPassword), "wrong UIA password");
    assert!(flow.view().pending.is_some(), "still pending after a wrong password");
    flow.confirm(&api, &e.pw("alice")).await;
    assert_eq!((flow.view().error, flow.view().emails.clone(), flow.view().pending), (None, vec![addr.to_owned()], None));
    let (st, v) = e.raw("alice", "/_matrix/client/v3/account/3pid").await;
    assert_eq!((st, three_pids(&v)), (200, vec![addr.to_owned()]), "get_3pids on the server");
    // Another account asks for the same address: refused at the token request.
    let bob = e.login("bob", &e.pw("bob")).await.expect("login");
    let mut other = EmailFlow::default();
    other.add(&bob.email_api().unwrap(), addr).await;
    assert_eq!((other.view().error, other.view().pending), (Some(EmailError::InUse), None), "address in use");
    // Remove it again.
    flow.remove(&api, addr).await;
    assert_eq!((flow.view().error, flow.view().emails.len()), (None, 0));
    assert!(three_pids(&e.raw("alice", "/_matrix/client/v3/account/3pid").await.1).is_empty(), "removed on the server");
    // An invalid address never reaches the server.
    flow.add(&api, "not-an-address").await;
    assert_eq!(flow.view().error, Some(EmailError::Invalid));
}

/// «Forgot password?» for `who` (address `addr` is bound first): unknown address, mail, optionally «I opened the link» before opening it,
/// link, new password. Then: old password rejected, new one accepted, old session dead. Returns the deviations of the premature click.
async fn reset_flow(e: &Env, who: &str, addr: &str, premature: bool) -> Vec<String> {
    let (_old_session, _flow) = e.bind(who, addr).await;
    assert_eq!(e.raw(who, "/_matrix/client/v3/account/whoami").await.0, 200, "fixture token valid before the reset");
    let ca = std::fs::read(e.cfg["ca"].as_str().unwrap()).unwrap();
    let api = SdkReset::connect(e.cfg["url"].as_str().unwrap(), Some(&ca)).await.expect("connect with the private CA the sign-in was given");
    assert!(api.can_reset_password().await, "{} offers password reset", e.kind());
    let mut m = PasswordReset::new();
    let c = m.submit_email("nobody@mail.test").unwrap();
    m.apply(reset_run(&api, c).await);
    assert_eq!((m.step(), m.error()), (Step::Email, Some(ResetError::NotFound)), "unknown address");
    let c = m.submit_email(addr).unwrap();
    m.apply(reset_run(&api, c).await);
    assert_eq!((m.step(), m.error()), (Step::Link, None), "mail requested");
    let links = e.mail_links(addr).await;
    let new = format!("Reset-{}-Aa1!", rand_suffix());
    let mut deviations = vec![];
    if premature {
        m.link_opened();
        let c = m.submit_passwords(&new, &new).unwrap();
        m.apply(reset_run(&api, c).await);
        assert!(m.error().is_some(), "an unopened link must not reset the password");
        println!("{}: «I opened the link» before opening it -> step {:?}, error {:?}", e.kind(), m.step(), m.error());
        if (m.step(), m.error()) != (Step::Link, Some(ResetError::NotConfirmed)) {
            deviations.push(format!("premature «I opened the link»: engine shows {:?}/{:?}, expected Link/NotConfirmed", m.step(), m.error()));
        }
    }
    e.open_link(&links).await;
    if m.step() == Step::Link { m.link_opened(); }
    let c = m.submit_passwords(&new, &new).unwrap();
    m.apply(reset_run(&api, c).await);
    assert_eq!((m.step(), m.error()), (Step::Done, None), "reset done (premature={premature})");
    assert!(e.login(who, &e.pw(who)).await.is_err(), "old password rejected");
    assert!(e.login(who, &new).await.is_ok(), "new password works");
    assert_eq!(e.raw(who, "/_matrix/client/v3/account/whoami").await.0, 401, "old session invalidated");
    deviations
}

/// (e) The private CA is what makes the reset work: with it the server is reached, without it (no SSL_CERT_FILE either) TLS refuses.
#[tokio::test]
async fn e_reset_trusts_the_private_ca_only_when_given() {
    let Some(e) = env() else { return };
    let url = e.cfg["url"].as_str().unwrap();
    let ca = std::fs::read(e.cfg["ca"].as_str().unwrap()).unwrap();
    assert!(SdkReset::connect(url, Some(&ca)).await.unwrap().can_reset_password().await);
    assert!(matches!(SdkReset::connect(url, None).await, Err(ResetError::NoConnection)), "no CA, no connection: TLS is not relaxed");
    assert!(matches!(SdkReset::connect(url, Some(b"not a pem")).await, Err(ResetError::Failed)));
}

/// (b) Login → «Forgot password?», normal path: link opened, then the new password.
#[tokio::test]
async fn b_password_reset_by_email() {
    let Some(e) = env() else { return };
    let d = reset_flow(&e, "bob", "bob@mail.test", false).await;
    assert!(d.is_empty(), "{d:#?}");
}

/// (b2) Same, but «I opened the link» is pressed before the link was opened: the engine must say so and keep the link step.
#[tokio::test]
async fn b2_password_reset_premature_click() {
    let Some(e) = env() else { return };
    let d = reset_flow(&e, "alice", "alice2@mail.test", true).await;
    assert!(d.is_empty(), "deviations from the expected behaviour: {d:#?}");
}

/// (d) The same reset as raw HTTP (no engine), to tell a server difference from an engine one: UIA flows offered, answer of the final request.
#[tokio::test]
async fn d_password_reset_raw_uia() {
    let Some(e) = env() else { return };
    let addr = "carol3@mail.test";
    let (session, mut flow) = e.bind("carol", addr).await; // runs last: the raw reset changes carol's password
    let secret = "rawprobe0123456789";
    // Tuwunel rate-limits token requests after the earlier tests' ones: wait the server's retry_after_ms (max 30 s) and ask again.
    let (mut st, mut tok) = (0, Value::Null);
    for _ in 0..4 {
        (st, tok) = e.post_json("/_matrix/client/v3/account/password/email/requestToken", serde_json::json!({ "client_secret": secret, "email": addr, "send_attempt": 1 })).await;
        if st != 429 { break; }
        tokio::time::sleep(Duration::from_millis(tok["retry_after_ms"].as_u64().unwrap_or(5000).min(30_000))).await;
    }
    assert_eq!(st, 200, "token request");
    e.open_link(&e.mail_links(addr).await).await;
    let body = |auth: Value| serde_json::json!({ "new_password": format!("Raw-{}-Aa1!", rand_suffix()), "logout_devices": false, "auth": auth });
    let (st, uia) = e.post_json("/_matrix/client/v3/account/password", body(Value::Null)).await;
    println!("{}: first request -> {st} {}", e.kind(), uia.to_string().replace(uia["session"].as_str().unwrap_or("-"), "<session>"));
    let auth = serde_json::json!({ "type": "m.login.email.identity", "session": uia["session"], "threepid_creds": { "sid": tok["sid"], "client_secret": secret } });
    let (st, ans) = e.post_json("/_matrix/client/v3/account/password", body(auth)).await;
    println!("{}: with email.identity -> {st} {} {}", e.kind(), ans["errcode"], ans["error"]);
    assert_eq!(st, 200, "raw reset with email.identity");
    let api = session.email_api().unwrap();
    flow.remove(&api, addr).await;
}

/// (c) Settings → Notifications: pusher created (kind email, app_id m.email, pushkey = address) and present in GET /pushers, then removed.
#[tokio::test]
async fn c_email_pusher_created_and_removed() {
    let Some(e) = env() else { return };
    let addr = "carol@mail.test";
    let (session, _flow) = e.bind("carol", addr).await;
    let api = session.email_push_api().unwrap();
    let supported = session.email_capabilities().await.can_email_pusher_page();
    let pushers = |v: &Value| v["pushers"].as_array().map(|a| a.iter().filter(|p| p["app_id"] == "m.email").map(|p| (p["pushkey"].as_str().unwrap().to_owned(), p["kind"].as_str().unwrap().to_owned())).collect::<Vec<_>>()).unwrap_or_default();
    let mut flow = EmailPushFlow::default();
    flow.refresh(&api, supported).await;
    assert_eq!(flow.view().rows, [(addr.to_owned(), false)], "{}: row visible, switch off", e.kind());
    flow.set(&api, addr, true).await;
    assert_eq!(flow.view().rows, [(addr.to_owned(), true)], "switch on");
    let (st, v) = e.raw("carol", "/_matrix/client/v3/pushers").await;
    assert_eq!((st, pushers(&v)), (200, vec![(addr.to_owned(), "email".to_owned())]), "GET /pushers lists it");
    let mut again = EmailPushFlow::default();
    again.refresh(&api, supported).await;
    assert_eq!(again.view().rows, [(addr.to_owned(), true)], "a fresh read starts on");
    flow.set(&api, addr, false).await;
    assert_eq!(flow.view().rows, [(addr.to_owned(), false)], "switch off");
    assert!(pushers(&e.raw("carol", "/_matrix/client/v3/pushers").await.1).is_empty(), "GET /pushers empty again");
}

/// (f) Server WITHOUT outgoing mail (cfg smtp=false): what the two token requests really answer, and the line the engine gives.
#[tokio::test]
async fn f_server_without_smtp_says_it_cannot_send_email() {
    let Some(e) = env_any() else { return };
    if e.cfg["smtp"] != false { return; }
    for path in ["/_matrix/client/v3/account/3pid/email/requestToken", "/_matrix/client/v3/account/password/email/requestToken"] {
        let (st, v) = e.post_json(path, serde_json::json!({ "client_secret": "nosmtp0123456789", "email": "nobody@mail.test", "send_attempt": 1 })).await;
        println!("{}: {} -> {st} {} {}", e.kind(), path.rsplit("/account/").next().unwrap(), v["errcode"], v["error"]);
    }
    let session = e.login("alice", &e.pw("alice")).await.expect("login");
    let mut flow = EmailFlow::default();
    flow.add(&session.email_api().unwrap(), "alice@mail.test").await;
    println!("{}: add address -> {:?}", e.kind(), flow.view().error);
    let ca = std::fs::read(e.cfg["ca"].as_str().unwrap()).unwrap();
    let api = SdkReset::connect(e.cfg["url"].as_str().unwrap(), Some(&ca)).await.unwrap();
    let mut m = PasswordReset::new();
    let c = m.submit_email("alice@mail.test").unwrap();
    m.apply(reset_run(&api, c).await);
    println!("{}: reset -> {:?}", e.kind(), m.error());
    assert_eq!((flow.view().error, m.error()), (Some(EmailError::NotConfigured), Some(ResetError::NotConfigured)), "{}: one precise line, not «Failed»", e.kind());
}
