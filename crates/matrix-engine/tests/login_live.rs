//! Sign-in matrix against any real homeserver (disposable fixture or a live test server).
//! `LOGIN_CASES=<json file>`: {"url","ca"?,"cases":[{"name","url"?,"user","password","expect"}]}; `expect` is "ok" or the
//! Debug name of the SignInError (e.g. "Authentication(CredentialsRejected)"). Passwords are never printed. Skipped without the env var.
#![cfg(all(feature = "sdk", unix))]
use matrix_domain::AccountId;
use matrix_engine::signin::{PasswordSignIn, Secret};
use std::os::unix::fs::DirBuilderExt;

#[tokio::test]
async fn login_matrix() {
    let Ok(path) = std::env::var("LOGIN_CASES") else { return };
    let cfg: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let ca = cfg["ca"].as_str().map(|p| std::fs::read(p).unwrap());
    let mut bad = vec![];
    for (i, c) in cfg["cases"].as_array().unwrap().iter().enumerate() {
        let root = std::env::current_exe().unwrap().parent().unwrap().join(format!("gnobbi-test-login-{}-{i}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let got = match PasswordSignIn::new(
            root.clone(),
            AccountId::new(1),
            c["url"].as_str().unwrap_or(cfg["url"].as_str().unwrap()).into(),
            c["user"].as_str().unwrap().into(),
            Secret::new(c["password"].as_str().unwrap().into()).unwrap(),
            Secret::new("gnobbi-test-phrase-0123456789".into()).unwrap(),
            ca.clone(),
        ) {
            Err(e) => format!("{e:?}"),
            Ok(login) => match login.run().await {
                Ok(_) => "ok".to_owned(),
                Err(e) => format!("{e:?}"),
            },
        };
        let (name, want) = (c["name"].as_str().unwrap(), c["expect"].as_str().unwrap());
        println!("{} {name}: got {got}, want {want}", if got == want { "PASS" } else { "FAIL" });
        if got != want { bad.push(name.to_owned()) }
        let _ = std::fs::remove_dir_all(root);
        // Tuwunel rate-limits password attempts per user (429, shown by the engine as Transport).
        if let Some(ms) = std::env::var("LOGIN_PAUSE_MS").ok().and_then(|v| v.parse().ok()) {
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        }
    }
    assert!(bad.is_empty(), "failed: {bad:?}");
}
