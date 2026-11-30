//! «Nuova versione» for App Store builds (macOS, iOS, iPadOS): the public iTunes Lookup tells the store version.
//! Store builds have no updater (`update::channel`), so this keeps its own announced state, read by the update button.
//! TestFlight, dev builds and the GitHub DMG have no store receipt: no connection at all. Every failure is a log line only.
use crate::Preferences;
use std::{future::Future, sync::Mutex};

/// What the button shows and opens: the store version and its `trackViewUrl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announced { pub version: String, pub url: String }

/// The facts of the running app, read once (fake them in tests).
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub bundle_id: String,
    /// `CFBundleShortVersionString`.
    pub version: String,
    /// ISO 3166 region of the device, if known.
    pub country: Option<String>,
}

static ANNOUNCED: Mutex<Option<Announced>> = Mutex::new(None);

/// The announced store version, for the update button.
pub fn announced() -> Option<Announced> {
    ANNOUNCED.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `receipt` is the file at `appStoreReceiptURL`: an installed store build has it; TestFlight and Xcode builds are `sandboxReceipt`.
pub fn is_store_receipt(receipt: &str, exists: bool) -> bool {
    exists && !receipt.ends_with("sandboxReceipt")
}

/// Numeric dotted versions only ("1.10.0" > "1.9"); anything else never counts as newer.
pub fn newer(store: &str, running: &str) -> bool {
    let parts = |v: &str| v.split('.').map(|p| p.parse::<u64>().ok()).collect::<Option<Vec<_>>>();
    let (Some(mut a), Some(mut b)) = (parts(store), parts(running)) else { return false };
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

fn lookup_url(f: &Facts) -> Option<String> {
    let ok = |s: &str, extra: &[char]| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(&c));
    ok(&f.bundle_id, &['.', '-']).then_some(())?;
    let country = f.country.as_deref().filter(|c| c.len() == 2 && ok(c, &[])).map(|c| format!("&country={}", c.to_ascii_lowercase()));
    Some(format!("https://itunes.apple.com/lookup?bundleId={}{}", f.bundle_id, country.unwrap_or_default()))
}

/// One check. `fetch` gets the URL and returns the body; `None` for anything but a newer store version (no results, bad JSON, network).
pub async fn lookup<Fut: Future<Output = Result<Vec<u8>, String>>>(fetch: impl FnOnce(String) -> Fut, f: &Facts) -> Option<Announced> {
    let body = fetch(lookup_url(f)?).await.map_err(|e| matrix_domain::qeprintln!("store update: {e}")).ok()?;
    let json: serde_json::Value = serde_json::from_slice(&body).map_err(|e| matrix_domain::qeprintln!("store update: {e}")).ok()?;
    let app = json.get("results")?.get(0)?; // resultCount 0: not public yet, nothing to say
    let (version, url) = (app.get("version")?.as_str()?, app.get("trackViewUrl")?.as_str()?);
    (url.starts_with("https://") && newer(version, &f.version)).then(|| Announced { version: version.into(), url: url.into() })
}

/// At most once a day, and only with the update switch on. A `last_check` in the future counts as due.
#[cfg_attr(not(any(target_os = "macos", target_os = "ios", test)), allow(dead_code))]
fn due(prefs: &Preferences, now: u64) -> bool {
    prefs.update_check_enabled && prefs.last_check.is_none_or(|t| t > now || now - t >= 24 * 3600)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
async fn get(url: String) -> Result<Vec<u8>, String> {
    let t = std::time::Duration::from_secs(20);
    let client = crate::http::client_builder().user_agent("Gnobbi").connect_timeout(t).read_timeout(t).build().map_err(|e| e.to_string())?;
    let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
    if resp.status() != reqwest::StatusCode::OK { return Err(format!("status {}", resp.status())); }
    resp.bytes().await.map(|b| b.to_vec()).map_err(|e| e.to_string())
}

/// Starts the checker thread (30 s after launch, then every 6 h; the daily cap is `last_check`). Nothing runs without a store receipt.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub fn start(dirs: crate::AppDirs) {
    let Some(facts) = native::facts() else { return };
    let _ = std::thread::Builder::new().name("store-update".into()).spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_time().enable_all().build() else { return };
        std::thread::sleep(std::time::Duration::from_secs(30));
        loop {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            if Preferences::load_checked(&dirs).is_ok_and(|p| due(&p, now)) && Preferences::update(&dirs, |p| p.last_check = Some(now)).is_ok() {
                if let Some(a) = rt.block_on(lookup(get, &facts)) { *ANNOUNCED.lock().unwrap_or_else(|e| e.into_inner()) = Some(a); }
            }
            std::thread::sleep(std::time::Duration::from_secs(6 * 3600));
        }
    });
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod native {
    use super::*;
    use objc2_foundation::{NSBundle, NSLocale, NSString};

    /// `None` unless this is an installed store build.
    #[allow(deprecated)] // `regionCode` needs iOS 16 / macOS 13; `countryCode` works on every target
    pub fn facts() -> Option<Facts> {
        let bundle = NSBundle::mainBundle();
        let receipt = bundle.appStoreReceiptURL()?.path()?.to_string();
        if !is_store_receipt(&receipt, std::path::Path::new(&receipt).exists()) { return None; }
        let version = bundle.objectForInfoDictionaryKey(&NSString::from_str("CFBundleShortVersionString"))?.downcast::<NSString>().ok()?.to_string();
        Some(Facts { bundle_id: bundle.bundleIdentifier()?.to_string(), version, country: NSLocale::currentLocale().countryCode().map(|c| c.to_string()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts { Facts { bundle_id: "net.meskatech.gnobbi".into(), version: "1.2.0".into(), country: Some("IT".into()) } }
    fn run(body: Result<&str, &str>, f: &Facts) -> (Option<Announced>, Option<String>) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let seen = std::cell::RefCell::new(None);
        let got = rt.block_on(lookup(|u| { *seen.borrow_mut() = Some(u); let r = body.map(|b| b.as_bytes().to_vec()).map_err(String::from); async move { r } }, f));
        (got, seen.into_inner())
    }
    const HIT: &str = r#"{"resultCount":1,"results":[{"version":"1.10.0","trackViewUrl":"https://apps.apple.com/it/app/gnobbi/id1"}]}"#;

    #[test]
    fn announces_a_newer_store_version_with_its_link() {
        let (got, url) = run(Ok(HIT), &facts());
        assert_eq!(got, Some(Announced { version: "1.10.0".into(), url: "https://apps.apple.com/it/app/gnobbi/id1".into() }));
        assert_eq!(url.unwrap(), "https://itunes.apple.com/lookup?bundleId=net.meskatech.gnobbi&country=it");
    }

    #[test]
    fn same_older_empty_and_broken_answers_say_nothing() {
        for v in ["1.10.0", "2.0.0"] { assert_eq!(run(Ok(HIT), &Facts { version: v.into(), ..facts() }).0, None, "{v}"); }
        for body in [Ok(r#"{"resultCount":0,"results":[]}"#), Ok("<html>"), Ok("{}"), Ok(r#"{"results":[{"version":"9.0"}]}"#), Err("timeout"),
            Ok(r#"{"results":[{"version":"9.0","trackViewUrl":"http://x"}]}"#)] {
            assert_eq!(run(body, &facts()).0, None, "{body:?}");
        }
    }

    #[test]
    fn bad_bundle_id_opens_no_connection_and_missing_country_is_left_out() {
        assert_eq!(run(Ok(HIT), &Facts { bundle_id: "a&b".into(), ..facts() }).1, None);
        assert_eq!(run(Ok(HIT), &Facts { country: None, ..facts() }).1.unwrap(), "https://itunes.apple.com/lookup?bundleId=net.meskatech.gnobbi");
    }

    #[test]
    fn versions_compare_numerically() {
        assert!(newer("1.10", "1.9.9") && newer("1.2.1", "1.2") && !newer("1.2.0", "1.2") && !newer("1.1", "1.2"));
        assert!(!newer("x", "1") && !newer("2.0-beta", "1.0"));
    }

    #[test]
    fn only_an_installed_store_receipt_counts() {
        assert!(is_store_receipt("/a/Contents/_MASReceipt/receipt", true));
        assert!(!is_store_receipt("/a/StoreKit/sandboxReceipt", true), "TestFlight / Xcode");
        assert!(!is_store_receipt("/a/receipt", false));
    }

    #[test]
    fn daily_cap_and_switch() {
        let p = |on, last| Preferences { update_check_enabled: on, last_check: last, ..Preferences::default() };
        let now = 1_000_000;
        assert!(due(&p(true, None), now) && due(&p(true, Some(now - 86400)), now) && due(&p(true, Some(now + 5)), now));
        assert!(!due(&p(true, Some(now - 86399)), now) && !due(&p(false, None), now));
    }
}
