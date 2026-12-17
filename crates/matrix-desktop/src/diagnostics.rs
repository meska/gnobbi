//! «Copy diagnostics» (debug mode): one text block for a bug report. Only build, system, display, theme, the active
//! account's id and server, the account count, a few preferences and the tail of the room-open log, only while it holds our own timings and counts (default filter).
//! Never a token, password, key or message text: nothing of that is ever passed in.

/// What the block says; the caller reads each value from the app or the SDK.
pub struct Facts<'a> {
    pub system: &'a str,
    /// Window size in points and the scale (pixels per point) the UI is drawn at.
    pub screen: (f32, f32),
    pub scale: f32,
    pub theme: &'a str,
    pub user_id: Option<&'a str>,
    pub homeserver: Option<&'a str>,
    pub accounts: usize,
    /// `name=value` pairs of the preferences worth knowing.
    pub settings: &'a [(&'a str, String)],
}

/// The last `lines` lines of `log`, or nothing when `RUST_LOG` replaced the default filter: the file then holds SDK logs (room ids, events, other people's ids).
pub fn log_tail(log: &str, lines: usize, custom_filter: bool) -> String {
    if custom_filter {
        return String::new();
    }
    let all: Vec<&str> = log.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

/// The block: `log` is already the tail to include.
pub fn report(b: &crate::build_info::BuildInfo, f: &Facts, log: &str) -> String {
    let settings = f.settings.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", ");
    format!(
        "Gnobbi {} (build {}, {})\nSystem: {}\nWindow: {:.0}x{:.0} pt, scale {:.2}\nTheme: {}\nMatrix SDK: {}\nServer: {}\nAccount: {}\nAccounts: {}\nSettings: {}\n\nLog:\n{}\n",
        b.version, b.build, b.git_sha, f.system, f.screen.0, f.screen.1, f.scale, f.theme, b.matrix_sdk,
        f.homeserver.unwrap_or("-"), f.user_id.unwrap_or("-"), f.accounts, settings, log,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_has_every_part_and_the_log_tail_only() {
        let b = crate::build_info::BUILD_INFO;
        let settings = [("link_previews", "true".to_owned())];
        let f = Facts { system: "Debian (x86_64)", screen: (1280., 800.), scale: 1.5, theme: "dark", user_id: Some("@a:example.org"), homeserver: Some("https://example.org"), accounts: 2, settings: &settings };
        let log: String = (0..150).map(|i| format!("line {i}\n")).collect();
        let tail = log_tail(&log, 100, false);
        let text = report(&b, &f, &tail);
        for part in [b.version, b.matrix_sdk, "Debian (x86_64)", "1280x800 pt, scale 1.50", "Theme: dark", "Server: https://example.org", "Account: @a:example.org", "Accounts: 2", "link_previews=true", "line 149"] {
            assert!(text.contains(part), "{part} missing in {text}");
        }
        assert!(text.contains("line 50") && !text.contains("line 49\n"));
    }

    #[test]
    fn custom_filter_leaves_the_log_out() {
        assert_eq!(log_tail("GET /_matrix/client/r0/rooms/!x:example.org\n", 100, true), "");
    }

    #[test]
    fn no_account_and_short_log() {
        let f = Facts { system: "x", screen: (1., 1.), scale: 1., theme: "dark", user_id: None, homeserver: None, accounts: 0, settings: &[] };
        let text = report(&crate::build_info::BUILD_INFO, &f, &log_tail("a\nb", 100, false));
        assert!(text.contains("Account: -") && text.ends_with("a\nb\n"));
    }
}
