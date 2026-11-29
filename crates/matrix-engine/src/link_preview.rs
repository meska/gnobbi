//! Link previews: the first http(s) URL of a message, resolved only by the homeserver
//! (`Media::get_media_preview`, authenticated `preview_url`); the client never fetches the page.
//! Any failure is «no preview», silently. No UI here.
use std::{collections::HashMap, future::Future, sync::Mutex};

use matrix_sdk::Client;

/// What a preview shows. `image` is the mxc URI of the small image; not downloaded here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkPreview {
    pub title: Option<String>,
    pub description: Option<String>,
    pub image: Option<String>,
}

/// The user's choices. Default: on, but off in encrypted rooms (the server would see the URL).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkPreviewOptions {
    pub enabled: bool,
    /// Allow previews in encrypted rooms when the room has no override of its own.
    pub in_encrypted_rooms: bool,
}

impl Default for LinkPreviewOptions {
    fn default() -> Self {
        Self { enabled: true, in_encrypted_rooms: false }
    }
}

/// Whether to ask the server for a preview. `room_override` is the per-room choice and wins;
/// unknown encryption counts as encrypted.
pub fn should_preview(opts: LinkPreviewOptions, room_encrypted: Option<bool>, room_override: Option<bool>) -> bool {
    room_override.unwrap_or(opts.enabled && (opts.in_encrypted_rooms || room_encrypted == Some(false)))
}

/// The first http/https URL in `text`, without the punctuation or markup that wraps it.
pub fn first_url(text: &str) -> Option<&str> {
    let start = ["https://", "http://"]
        .iter()
        .filter_map(|p| find_ci(text, p))
        .min()?;
    let rest = &text[start..];
    let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '[')).unwrap_or(rest.len());
    let mut url = &rest[..end];
    while let Some(last) = url.chars().next_back() {
        let unmatched_close = |open: char| last == match open { '(' => ')', _ => ']' } && url.matches(open).count() < url.matches(last).count();
        let trim = matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '~' | '`' | '}')
            || unmatched_close('(')
            || unmatched_close('[');
        if !trim {
            break;
        }
        url = &url[..url.len() - last.len_utf8()];
    }
    // A bare scheme is not a link.
    (url.len() > url.find("//").map_or(0, |i| i + 2)).then_some(url)
}

fn find_ci(text: &str, pat: &str) -> Option<usize> {
    text.char_indices()
        .map(|(i, _)| i)
        .find(|&i| text.get(i..i + pat.len()).is_some_and(|s| s.eq_ignore_ascii_case(pat)))
}

/// OpenGraph fields as the server returns them (`og:title`, `og:description`, `og:image`).
fn parse(raw: &str) -> Option<LinkPreview> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let text = |k: &str| v.get(k)?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    let p = LinkPreview {
        title: text("og:title"),
        description: text("og:description"),
        image: text("og:image").filter(|i| i.starts_with("mxc://")),
    };
    (p != LinkPreview::default()).then_some(p)
}

/// Asks the homeserver. Old servers fall back to the unauthenticated endpoint inside the SDK.
async fn fetch(client: &Client, url: &str) -> Option<LinkPreview> {
    let raw = client.media().get_media_preview(url, None).await.ok()??;
    parse(raw.get())
}

/// In-memory cache per URL, negative answers included so a failed URL is not asked again.
#[derive(Default)]
pub struct LinkPreviews {
    cache: Mutex<HashMap<String, Option<LinkPreview>>>,
}

impl LinkPreviews {
    pub async fn get(&self, client: &Client, url: &str) -> Option<LinkPreview> {
        self.get_with(url, |u| async move { fetch(client, &u).await }).await
    }

    async fn get_with<F, Fut>(&self, url: &str, fetch: F) -> Option<LinkPreview>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Option<LinkPreview>>,
    {
        if let Some(hit) = self.cache.lock().ok()?.get(url) {
            return hit.clone();
        }
        let got = fetch(url.to_owned()).await;
        if let Ok(mut c) = self.cache.lock() {
            c.insert(url.to_owned(), got.clone());
        }
        got
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn first_url_cases() {
        assert_eq!(first_url("nothing here, www.example.com"), None);
        assert_eq!(first_url("https://"), None);
        assert_eq!(first_url("a http://a.it/x then https://b.it"), Some("http://a.it/x"));
        assert_eq!(first_url("see https://a.it/x."), Some("https://a.it/x"));
        assert_eq!(first_url("(https://a.it/x)!"), Some("https://a.it/x"));
        assert_eq!(first_url("https://en.wikipedia.org/wiki/Foo_(bar)."), Some("https://en.wikipedia.org/wiki/Foo_(bar)"));
        assert_eq!(first_url("[t](https://a.it/x)"), Some("https://a.it/x"));
        assert_eq!(first_url("**https://a.it/x**"), Some("https://a.it/x"));
        assert_eq!(first_url("<https://a.it/x>"), Some("https://a.it/x"));
        assert_eq!(first_url("`https://a.it/x`"), Some("https://a.it/x"));
        assert_eq!(first_url("HTTPS://A.it/?q=1&b=2"), Some("HTTPS://A.it/?q=1&b=2"));
    }

    #[test]
    fn options_and_encrypted_rooms() {
        let d = LinkPreviewOptions::default();
        assert!(should_preview(d, Some(false), None));
        assert!(!should_preview(d, Some(true), None));
        assert!(!should_preview(d, None, None));
        let on = LinkPreviewOptions { in_encrypted_rooms: true, ..d };
        assert!(should_preview(on, Some(true), None));
        let off = LinkPreviewOptions { enabled: false, ..on };
        assert!(!should_preview(off, Some(false), None));
        assert!(!should_preview(off, Some(true), None));
        assert!(should_preview(d, Some(true), Some(true)));
        assert!(!should_preview(d, Some(false), Some(false)));
    }

    #[test]
    fn parses_open_graph() {
        let p = parse(r#"{"og:title":" T ","og:description":"","og:image":"mxc://s/i","x":1}"#).unwrap();
        assert_eq!(p, LinkPreview { title: Some("T".into()), description: None, image: Some("mxc://s/i".into()) });
        assert_eq!(parse(r#"{"og:image":"https://evil/i.png"}"#), None);
        assert_eq!(parse("not json"), None);
    }

    #[tokio::test]
    async fn cache_keeps_hits_and_misses() {
        let cache = LinkPreviews::default();
        let calls = AtomicUsize::new(0);
        let ok = LinkPreview { title: Some("T".into()), ..Default::default() };
        for _ in 0..2 {
            let got = cache.get_with("https://a", |_| async { calls.fetch_add(1, Ordering::SeqCst); Some(ok.clone()) }).await;
            assert_eq!(got, Some(ok.clone()));
        }
        for _ in 0..2 {
            assert_eq!(cache.get_with("https://b", |_| async { calls.fetch_add(1, Ordering::SeqCst); None }).await, None);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    // Without a reachable server the SDK errors; the answer is None, not an error.
    #[tokio::test]
    async fn unreachable_server_is_silent() {
        let client = Client::builder().homeserver_url("http://127.0.0.1:9").build().await.unwrap();
        assert_eq!(LinkPreviews::default().get(&client, "https://a.it").await, None);
    }
}
