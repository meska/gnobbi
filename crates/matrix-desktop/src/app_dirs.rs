//! Per-platform config/data/cache directories for the app.
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
}

impl Platform {
    pub const CURRENT: Platform = if cfg!(any(target_os = "macos", target_os = "ios")) {
        Platform::MacOs
    } else if cfg!(windows) {
        Platform::Windows
    } else {
        Platform::Linux
    };
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDirs {
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

/// Absolute, non-empty environment value; anything else counts as unset (XDG rule).
fn absolute(env: &impl Fn(&str) -> Option<String>, key: &str) -> Option<PathBuf> {
    let value = env(key).filter(|v| !v.is_empty())?;
    Path::new(&value)
        .is_absolute()
        .then(|| PathBuf::from(value))
}

/// Directories for `platform`, or `None` when the base variables are missing or unusable.
pub fn app_dirs(platform: Platform, env: impl Fn(&str) -> Option<String>) -> Option<AppDirs> {
    match platform {
        Platform::Linux => {
            let home = absolute(&env, "HOME");
            let pick = |var: &str, fallback: &str| {
                absolute(&env, var)
                    .or_else(|| home.as_ref().map(|h| h.join(fallback)))
                    .map(|base| base.join("gnobbi"))
            };
            Some(AppDirs {
                config: pick("XDG_CONFIG_HOME", ".config")?,
                data: pick("XDG_DATA_HOME", ".local/share")?,
                cache: pick("XDG_CACHE_HOME", ".cache")?,
            })
        }
        Platform::MacOs => {
            let library = absolute(&env, "HOME")?.join("Library");
            let support = library.join("Application Support").join("Gnobbi");
            // iOS with the App Group: the account stores live in the shared container (`app_group::migrate` moves them there).
            #[cfg(all(target_os = "ios", not(target_abi = "sim")))]
            let data = crate::app_group::data_dir().unwrap_or_else(|| support.clone());
            #[cfg(not(all(target_os = "ios", not(target_abi = "sim"))))]
            let data = support.clone();
            Some(AppDirs {
                config: support,
                data,
                cache: library.join("Caches").join("Gnobbi"),
            })
        }
        Platform::Windows => {
            let local = absolute_windows(&env, "LOCALAPPDATA")?.join("Gnobbi");
            Some(AppDirs {
                config: absolute_windows(&env, "APPDATA")?.join("Gnobbi"),
                cache: local.join("cache"),
                data: local,
            })
        }
    }
}

// shortcut: a Windows path is only checked for being non-empty, because `is_absolute` is host-specific; fine while the variables come from Windows itself.
fn absolute_windows(env: &impl Fn(&str) -> Option<String>, key: &str) -> Option<PathBuf> {
    env(key).filter(|v| !v.is_empty()).map(PathBuf::from)
}

#[cfg(all(test, feature = "stt-whisper"))]
mod models_tests {
    use super::*;

    #[test]
    fn speech_models_live_in_private_data() {
        let root = tempfile::tempdir().unwrap();
        let dirs = AppDirs { config: root.path().join("config"), data: root.path().join("data"), cache: root.path().join("cache") };
        assert_eq!(dirs.models().unwrap(), dirs.data.join("models/speech"));
    }
}

impl AppDirs {
    /// Private speech-model directory, created on demand.
    #[cfg(feature = "stt-whisper")]
    pub fn models(&self) -> std::io::Result<PathBuf> {
        #[cfg(target_os = "android")]
        let base = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| self.data.clone());
        #[cfg(target_os = "ios")]
        let base = self.config.clone();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let base = self.data.clone();
        let dir = base.join("models/speech");
        crate::create_private_dir(&dir)?;
        Ok(dir)
    }

    /// Create all three directories, owner-only where the platform supports it.
    pub fn ensure(&self) -> std::io::Result<()> {
        for dir in [&self.config, &self.data, &self.cache] {
            #[cfg(unix)]
            crate::create_private_dir(dir)?;
            #[cfg(not(unix))]
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    /// Regenerable thumbnail cache, created on demand.
    pub fn thumbnails(&self) -> std::io::Result<PathBuf> {
        let dir = self.cache.join("thumbnails");
        #[cfg(unix)]
        crate::create_private_dir(&dir)?;
        #[cfg(not(unix))]
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }
}
