//! Link previews against a disposable Synapse (url_preview_enabled on, or off with LP_EXPECT=off).
//! Driver: LP_READY=<ready json of tools/linkpreview-synapse.py>, LP_ACCESS_LOG=<its access log>. Without them the test does nothing.
#![cfg(feature = "sdk")]
use matrix_engine::{
    link_preview::{first_url, LinkPreviews},
    sdk::{reqwest::Certificate, sliding_sync::VersionBuilder, Client},
};
use serde_json::Value;

async fn login() -> Option<(Client, Value)> {
    let ready = std::env::var("LP_READY").ok()?;
    let cfg: Value = serde_json::from_str(&std::fs::read_to_string(ready).unwrap()).unwrap();
    let ca = std::fs::read(cfg["ca"].as_str().unwrap()).unwrap();
    let client = Client::builder()
        .homeserver_url(cfg["url"].as_str().unwrap())
        .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()])
        .sliding_sync_version_builder(VersionBuilder::DiscoverUnstable)
        .build()
        .await
        .unwrap();
    client.matrix_auth().login_username("bob", cfg["bob"].as_str().unwrap()).send().await.unwrap();
    Some((client, cfg))
}

/// A page the server cannot fetch (404 → Synapse answers 502) must end as «no preview» in bounded time.
#[tokio::test]
async fn unfetchable_url_gives_up() {
    let Some((client, cfg)) = login().await else { return };
    let url = format!("{}/missing", cfg["page"].as_str().unwrap());
    let got = tokio::time::timeout(std::time::Duration::from_secs(30), LinkPreviews::default().get(&client, &url)).await;
    assert_eq!(got.expect("the request is still retrying after 30 s"), None);
}

#[tokio::test]
async fn preview_through_the_authenticated_endpoint() {
    let (Some((client, cfg)), Ok(log)) = (login().await, std::env::var("LP_ACCESS_LOG")) else { return };
    let on = std::env::var("LP_EXPECT").as_deref() != Ok("off");
    let page = cfg["page"].as_str().unwrap();
    let previews = LinkPreviews::default();
    let count = || std::fs::read_to_string(&log).unwrap().lines().filter(|l| l.contains("preview_url")).count();

    // A message with two links: only the first is asked.
    let first = first_url(&format!("Due link: {page}/a poi {page}/b")).unwrap().to_owned();
    assert_eq!(first, format!("{page}/a"));
    let p = previews.get(&client, &first).await;
    if on {
        let p = p.expect("preview from the server");
        assert_eq!(p.title.as_deref(), Some("Gnobbi, chat Matrix leggera"));
        assert!(p.description.unwrap().contains("Matrix nativo"));
        assert!(p.image.unwrap().starts_with("mxc://"), "image must be an mxc uri");
    } else {
        assert_eq!(p, None, "server without previews: no card, no error");
    }
    let after_first = count();
    // Cache: the same URL again does not reach the server.
    assert_eq!(previews.get(&client, &first).await.is_some(), on);
    assert_eq!(count(), after_first, "second request must come from the cache");
    // Page without OpenGraph: Synapse falls back to the body text as description (a card with no title); a broken URL gives no card.
    let plain = previews.get(&client, &format!("{page}/plain")).await;
    assert_eq!(plain.map(|p| (p.title, p.description)), on.then(|| (None, Some("no metadata".to_owned()))));
    assert_eq!(first_url("Indirizzo rotto http:// e basta"), None);
}
