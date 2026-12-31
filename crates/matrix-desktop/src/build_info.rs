//! Build metadata compiled in by build.rs; nothing here is typed by hand.

pub const THIRD_PARTY_NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.md");
pub const LICENSE_MIT: &str = include_str!("../../../LICENSE-MIT");
pub const LICENSE_APACHE: &str = include_str!("../../../LICENSE-APACHE");

/// The one copyright line; packaging/macos/Info.plist.in repeats it for the system panel (a test keeps them equal).
pub const COPYRIGHT: &str = "© 2026 Meskatech";

/// The public repository, shown on the About screens.
pub const GITHUB_URL: &str = "https://github.com/meska/gnobbi";
/// Terms of use shown on the sign-in form (the app stores ask for them where users see each other's content).
pub const TERMS_URL: &str = "https://gnobbi.meskatech.net/terms/";

/// What build.rs puts in a value it could not find (no git, no GNOBBI_COMMIT); never shown on screen.
const UNKNOWN: &str = "sconosciuto";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildInfo {
    pub version: &'static str,
    pub build: &'static str,
    pub git_sha: &'static str,
    /// UTC instant of the build, RFC 3339; empty when build.rs had no clock.
    pub build_date: &'static str,
    pub matrix_sdk: &'static str,
}

pub const BUILD_INFO: BuildInfo = BuildInfo {
    version: env!("CARGO_PKG_VERSION"),
    build: env!("GNOBBI_BUILD_NUMBER"),
    git_sha: env!("GNOBBI_GIT_SHA"),
    build_date: env!("GNOBBI_BUILD_DATE"),
    matrix_sdk: env!("GNOBBI_MATRIX_SDK_VERSION"),
};

/// Built with an explicit `GNOBBI_BUILD` (release/nightly); local development builds are not.
pub const DISTRIBUTED: bool = option_env!("GNOBBI_DISTRIBUTED").is_some();

/// iOS has no /etc/os-release or sw_vers, and no process may be spawned there.
#[cfg(target_os = "ios")]
pub fn system_version() -> String {
    let v = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
    format!("iOS {}.{}.{} ({})", v.majorVersion, v.minorVersion, v.patchVersion, std::env::consts::ARCH)
}

/// OS name and version at runtime; falls back to the bare OS name.
#[cfg(not(target_os = "ios"))]
pub fn system_version() -> String {
    let os = std::env::consts::OS;
    let ver = if cfg!(target_os = "macos") {
        std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
    } else {
        std::fs::read_to_string("/etc/os-release").ok().and_then(|s| {
            s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim_matches('"').to_string())
        })
    };
    match ver.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        Some(v) if cfg!(target_os = "macos") => format!("macOS {v} ({})", std::env::consts::ARCH),
        Some(v) => format!("{v} ({})", std::env::consts::ARCH),
        None => format!("{os} ({})", std::env::consts::ARCH),
    }
}

impl BuildInfo {
    /// The commit for the screens: empty (its part of the line drops) when it is only build.rs's fallback.
    pub fn shown_sha(&self) -> &str {
        if self.git_sha == UNKNOWN { "" } else { self.git_sha }
    }

    /// The build instant in `tz`, as the app shows every date and time; empty when there is none.
    pub fn built_in<Tz: chrono::TimeZone>(&self, tz: &Tz, p: &crate::time_fmt::Patterns) -> String {
        chrono::DateTime::parse_from_rfc3339(self.build_date)
            .ok()
            .and_then(|t| u64::try_from(t.timestamp_millis()).ok())
            .map_or_else(String::new, |ms| crate::time_fmt::date_time_in(ms, tz, p))
    }

    /// `built_in` for this device: its zone and its locale.
    pub fn built(&self) -> String {
        self.built_in(&chrono::Local, crate::time_fmt::active())
    }

    /// Plain text for «Copia informazioni». No account, user, path or host data.
    pub fn copy_text(&self, system: &str) -> String {
        format!(
            "Gnobbi {}\nBuild: {} ({}, {})\nSistema: {}\nMatrix SDK: {}\n",
            self.version, self.build, self.git_sha, self.build_date, system, self.matrix_sdk
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_match_compiled_env() {
        assert_eq!(BUILD_INFO.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(BUILD_INFO.build, env!("GNOBBI_BUILD_NUMBER"));
        assert_eq!(BUILD_INFO.git_sha, env!("GNOBBI_GIT_SHA"));
        assert_eq!(BUILD_INFO.build_date, env!("GNOBBI_BUILD_DATE"));
        assert_eq!(BUILD_INFO.matrix_sdk, env!("GNOBBI_MATRIX_SDK_VERSION"));
        assert!(BUILD_INFO.build_date.is_empty() || chrono::DateTime::parse_from_rfc3339(BUILD_INFO.build_date).is_ok(), "{}", BUILD_INFO.build_date);
    }

    fn info(git_sha: &'static str, build_date: &'static str) -> BuildInfo {
        BuildInfo { version: "0.0.0", build: "1", git_sha, build_date, matrix_sdk: "0" }
    }

    #[test]
    fn the_fallback_sha_build_rs_really_produces_is_not_shown() {
        assert_eq!(info(UNKNOWN, "").shown_sha(), "");
        assert_eq!(info("abc1234", "").shown_sha(), "abc1234");
        // build.rs: no git and no GNOBBI_COMMIT gives exactly this value.
        let src = include_str!("../build.rs");
        assert!(src.contains(&format!("unwrap_or_else(|| \"{UNKNOWN}\".into())")));
    }

    #[test]
    fn the_build_instant_is_shown_in_the_zone_and_locale_of_the_device() {
        let cet = chrono::FixedOffset::east_opt(3600).unwrap();
        let utc = chrono::FixedOffset::east_opt(0).unwrap();
        let it = crate::time_fmt::Patterns::fallback();
        assert_eq!(info("a", "2026-11-27T17:55:09Z").built_in(&cet, &it), "27/11/26 18:55");
        assert_eq!(info("a", "2026-11-27T17:55:09Z").built_in(&utc, &it), "27/11/26 17:55");
        // A locale with another order and a 12 h clock follows its patterns.
        let us = crate::time_fmt::Patterns { date: "M/d/yy".into(), time: "h:mm a".into(), ..it.clone() };
        assert_eq!(info("a", "2026-11-27T17:55:09Z").built_in(&utc, &us), "11/27/26 5:55 PM");
        // No instant, or one that is not RFC 3339: the date part is dropped, as for the commit.
        assert_eq!(info("a", "").built_in(&cet, &it), "");
        assert_eq!(info("a", "2026-11-27").built_in(&cet, &it), "");
    }

    #[test]
    fn the_github_link_is_the_public_repository() {
        assert_eq!(GITHUB_URL, "https://github.com/meska/gnobbi");
        assert!(crate::SafeWebUrl::parse(GITHUB_URL).is_some());
    }

    #[test]
    fn sdk_version_comes_from_the_lockfile() {
        let lock = include_str!("../../../Cargo.lock");
        let want = format!("name = \"matrix-sdk\"\nversion = \"{}\"", BUILD_INFO.matrix_sdk);
        assert!(lock.contains(&want));
    }

    #[test]
    fn copy_text_has_the_build_fields_and_nothing_personal() {
        let t = BUILD_INFO.copy_text("Test OS 1.0 (x86_64)");
        for f in [BUILD_INFO.version, BUILD_INFO.build, BUILD_INFO.git_sha, BUILD_INFO.matrix_sdk, "Test OS 1.0"] {
            assert!(t.contains(f), "{f} missing in {t}");
        }
        let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
        let home = std::env::var("HOME").unwrap_or_default();
        for p in ["@", "://", "/Users/", "/home/", user.as_str(), home.as_str()] {
            assert!(p.is_empty() || !t.contains(p), "personal data {p:?} in {t}");
        }
        assert!(!system_version().contains('\n'));
    }

    #[test]
    fn copyright_matches_the_macos_bundle() {
        assert!(include_str!("../../../packaging/macos/Info.plist.in").contains(&format!("<string>{COPYRIGHT}</string>")));
    }

    #[test]
    fn licenses_and_notices_are_bundled() {
        assert!(LICENSE_MIT.contains("MIT License"));
        assert!(LICENSE_APACHE.contains("Apache License"));
        assert!(THIRD_PARTY_NOTICES.contains("matrix-sdk 0.21.0"));
    }
}
