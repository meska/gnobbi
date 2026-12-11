//! Update channel detection (AUTO_UPDATE.md §0.1-0.2). Pure: all facts come from [`Env`].
//! Only `AppImage`, `WindowsPortable`, `MacDmg` and `AndroidDirect` are updated in-app; every other channel does nothing.

use std::path::{Path, PathBuf};

/// How this binary was installed, hence who updates it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Channel {
    /// Linux AppImage; `target` is the file to swap.
    AppImage { target: PathBuf },
    /// Windows `gnobbi.exe` in a writable folder.
    WindowsPortable { exe: PathBuf },
    /// macOS Developer ID `.app` (DMG download, no `_MASReceipt`) in a writable, non-translocated folder; `app` is the bundle.
    MacDmg { app: PathBuf },
    /// Android APK of the `direct` flavor (`BuildConfig.SELF_UPDATE`): the system installer applies the update.
    AndroidDirect,
    /// Mac App Store / TestFlight (Apple updates it).
    MacStore,
    /// Windows MSIX / Microsoft Store (package identity present): the Store updates it.
    WindowsStore,
    Flatpak,
    /// Distro package, `/usr`, `/opt` or Snap.
    SystemPackage,
    /// Dev build, macOS outside the store, read-only Windows folder, anything else.
    Unknown,
}

impl Channel {
    /// True when the app may check for and download updates itself.
    pub fn self_updates(&self) -> bool {
        matches!(self, Channel::AppImage { .. } | Channel::WindowsPortable { .. } | Channel::MacDmg { .. } | Channel::AndroidDirect)
    }
}

/// Snapshot of the facts the detection needs; build it with [`Env::from_process`] or fake it in tests.
#[derive(Debug, Clone, Default)]
pub struct Env {
    /// `std::env::consts::OS`.
    pub os: String,
    pub home: Option<PathBuf>,
    /// `$APPIMAGE`, empty treated as unset.
    pub appimage: Option<PathBuf>,
    pub flatpak_id: bool,
    /// `/.flatpak-info` exists.
    pub flatpak_info: bool,
    pub snap: bool,
    pub current_exe: Option<PathBuf>,
    /// macOS: `<bundle>/Contents/_MASReceipt/receipt` exists.
    pub mas_receipt: bool,
    /// Windows: the folder of `gnobbi.exe` is writable. macOS: the folder holding the `.app` is.
    pub exe_dir_writable: bool,
    /// Android: `BuildConfig.SELF_UPDATE` (true only in the `direct` flavor, never in the Play build).
    pub android_direct: bool,
    /// Windows: the process has a package identity (Store/MSIX install).
    pub packaged: bool,
}

impl Env {
    /// Reads the real process environment (read-only: no file is created or modified).
    pub fn from_process() -> Env {
        let var = |k| std::env::var_os(k).filter(|v| !v.is_empty());
        let home = var("HOME").or_else(|| var("USERPROFILE")).map(PathBuf::from);
        let current_exe = std::env::current_exe().ok();
        let dir = current_exe.as_deref().and_then(Path::parent);
        Env {
            os: std::env::consts::OS.into(),
            appimage: var("APPIMAGE").map(PathBuf::from),
            flatpak_id: var("FLATPAK_ID").is_some(),
            flatpak_info: Path::new("/.flatpak-info").exists(),
            snap: var("SNAP").is_some(),
            // exe is <bundle>/Contents/MacOS/<bin>
            mas_receipt: dir
                .and_then(Path::parent)
                .is_some_and(|c| c.join("_MASReceipt/receipt").exists()),
            // shortcut: readonly flag + Program Files name; a real ACL check needs a write probe, which this module must not do.
            exe_dir_writable: if std::env::consts::OS == "macos" {
                current_exe.as_deref().and_then(mac_bundle).and_then(|a| a.parent().map(mac_writable)).unwrap_or(false)
            } else {
                dir.is_some_and(|d| {
                    !d.to_string_lossy().contains("Program Files")
                        && std::fs::metadata(d).is_ok_and(|m| !m.permissions().readonly())
                })
            },
            android_direct: android_direct(),
            packaged: has_package_identity(),
            home,
            current_exe,
        }
    }
}

/// Detects the channel. Linux order: Flatpak, `$APPIMAGE`, Snap, system folders, `target/`.
/// Flatpak goes first so a stray `$APPIMAGE` inside a sandbox never proposes an update.
pub fn detect_channel(env: &Env) -> Channel {
    match env.os.as_str() {
        "linux" => detect_linux(env),
        "macos" if env.mas_receipt => Channel::MacStore,
        "macos" => match env.current_exe.as_deref().and_then(mac_bundle) {
            // Translocated (quarantined, run from Downloads) and mounted images are read-only copies: nothing to replace.
            Some(app) if env.exe_dir_writable && !in_target(&app) && !app.starts_with("/Volumes") && !app.components().any(|c| c.as_os_str() == "AppTranslocation") => Channel::MacDmg { app },
            _ => Channel::Unknown,
        },
        "android" if env.android_direct => Channel::AndroidDirect,
        "windows" if env.packaged => Channel::WindowsStore,
        "windows" => match &env.current_exe {
            Some(exe) if env.exe_dir_writable && !in_target(exe) => {
                Channel::WindowsPortable { exe: exe.clone() }
            }
            _ => Channel::Unknown,
        },
        _ => Channel::Unknown,
    }
}

/// True when running with a Windows package identity (Store/MSIX). The one seam to mock: tests set `Env::packaged`.
#[cfg(windows)]
fn has_package_identity() -> bool {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentPackageFullName(len: *mut u32, name: *mut u16) -> i32;
    }
    const APPMODEL_ERROR_NO_PACKAGE: i32 = 15700;
    let mut len = 0u32;
    // With a null buffer: NO_PACKAGE if unpackaged, INSUFFICIENT_BUFFER (122) if packaged.
    unsafe { GetCurrentPackageFullName(&mut len, std::ptr::null_mut()) != APPMODEL_ERROR_NO_PACKAGE }
}

#[cfg(not(windows))]
fn has_package_identity() -> bool {
    false
}

/// `BuildConfig.SELF_UPDATE` through `Native.selfUpdate()`; any JNI failure counts as the Play build (no updater).
#[cfg(target_os = "android")]
fn android_direct() -> bool {
    super::android::self_update().unwrap_or(false)
}

#[cfg(not(target_os = "android"))]
fn android_direct() -> bool {
    false
}

fn detect_linux(env: &Env) -> Channel {
    if env.flatpak_info || env.flatpak_id {
        return Channel::Flatpak;
    }
    if let Some(image) = &env.appimage {
        return Channel::AppImage { target: image.clone() };
    }
    if env.snap {
        return Channel::SystemPackage;
    }
    match &env.current_exe {
        Some(e) if in_target(e) => Channel::Unknown,
        Some(e) if ["/usr", "/opt"].iter().any(|p| e.starts_with(p)) => Channel::SystemPackage,
        _ => Channel::Unknown,
    }
}

/// `<X>.app` of `<X>.app/Contents/MacOS/<bin>`.
pub(super) fn mac_bundle(exe: &Path) -> Option<PathBuf> {
    let app = exe.parent()?.parent()?.parent()?;
    (exe.parent()?.file_name()? == "MacOS" && app.extension()? == "app").then(|| app.to_path_buf())
}

/// Real permission check (owner, ACLs), not a mode bit: the app folder must let us create siblings and rename.
fn mac_writable(dir: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::CString::new(dir.as_os_str().as_bytes()).is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = dir;
        false
    }
}

// `/usr/local` is covered by `/usr`.
fn in_target(exe: &Path) -> bool {
    exe.components().any(|c| c.as_os_str() == "target")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linux() -> Env {
        Env {
            os: "linux".into(),
            home: Some("/home/u".into()),
            current_exe: Some("/tmp/.mount_gnobbiXX/usr/bin/gnobbi".into()),
            ..Env::default()
        }
    }

    #[test]
    fn appimage_uses_env_path_not_current_exe() {
        let env = Env { appimage: Some("/home/u/Downloads/g.AppImage".into()), ..linux() };
        assert_eq!(
            detect_channel(&env),
            Channel::AppImage { target: "/home/u/Downloads/g.AppImage".into() }
        );
    }

    #[test]
    fn appimage_target_is_never_the_stable_copy() {
        // Gear Lever (DESKTOPINTEGRATION set) keeps the file in ~/AppImages; a copy in ~/Applications may also exist.
        let stable = "/home/u/Applications/gnobbi.AppImage";
        for exe in [stable, "/tmp/.mount_gnobbiXX/usr/bin/gnobbi"] {
            let env = Env {
                appimage: Some("/home/u/AppImages/gnobbi.appimage".into()),
                current_exe: Some(exe.into()),
                ..linux()
            };
            assert_eq!(
                detect_channel(&env),
                Channel::AppImage { target: "/home/u/AppImages/gnobbi.appimage".into() }
            );
        }
        // no $APPIMAGE: no AppImage channel, so nothing is ever redirected to ~/Applications
        let env = Env { current_exe: Some(stable.into()), ..linux() };
        assert_eq!(detect_channel(&env), Channel::Unknown);
    }

    #[test]
    fn flatpak_wins_over_spurious_appimage() {
        for (info, id) in [(true, false), (false, true)] {
            let env = Env {
                appimage: Some("/x.AppImage".into()),
                flatpak_info: info,
                flatpak_id: id,
                ..linux()
            };
            assert_eq!(detect_channel(&env), Channel::Flatpak);
        }
    }

    #[test]
    fn snap_and_system_folders_are_system_package() {
        assert_eq!(detect_channel(&Env { snap: true, ..linux() }), Channel::SystemPackage);
        for p in ["/usr/bin/gnobbi", "/usr/local/bin/gnobbi", "/opt/gnobbi/gnobbi"] {
            let env = Env { current_exe: Some(p.into()), ..linux() };
            assert_eq!(detect_channel(&env), Channel::SystemPackage, "{p}");
        }
    }

    #[test]
    fn dev_build_and_container_only_are_unknown() {
        for p in ["/home/u/gnobbi/target/debug/gnobbi", "/home/u/bin/gnobbi"] {
            let env = Env { current_exe: Some(p.into()), ..linux() };
            assert_eq!(detect_channel(&env), Channel::Unknown, "{p}");
        }
    }

    #[test]
    fn macos_receipt_means_store_else_unknown() {
        let mac = Env { os: "macos".into(), ..Env::default() };
        assert_eq!(detect_channel(&Env { mas_receipt: true, ..mac.clone() }), Channel::MacStore);
        assert_eq!(detect_channel(&mac), Channel::Unknown);
    }

    #[test]
    fn macos_developer_id_bundle_updates_itself_only_where_it_can_be_replaced() {
        let mac = |exe: &str, writable: bool, receipt: bool| Env {
            os: "macos".into(),
            current_exe: Some(exe.into()),
            exe_dir_writable: writable,
            mas_receipt: receipt,
            ..Env::default()
        };
        let exe = "/Applications/Gnobbi.app/Contents/MacOS/Gnobbi";
        let ch = detect_channel(&mac(exe, true, false));
        assert_eq!(ch, Channel::MacDmg { app: "/Applications/Gnobbi.app".into() });
        assert!(ch.self_updates());
        // store receipt always wins (TestFlight/App Store are updated by Apple)
        assert_eq!(detect_channel(&mac(exe, true, true)), Channel::MacStore);
        for (e, w) in [
            (exe, false), // /Applications of a standard user
            ("/private/var/folders/x/AppTranslocation/ABC/d/Gnobbi.app/Contents/MacOS/Gnobbi", true),
            ("/Volumes/Gnobbi/Gnobbi.app/Contents/MacOS/Gnobbi", true),
            ("/Users/u/gnobbi/target/release/gnobbi", true),
            ("/Users/u/bin/Contents/MacOS/Gnobbi", true), // not inside a .app
        ] {
            assert_eq!(detect_channel(&mac(e, w, false)), Channel::Unknown, "{e}");
        }
    }

    #[test]
    fn windows_needs_writable_folder_and_not_target() {
        let win = Env {
            os: "windows".into(),
            current_exe: Some(r"C:\Gnobbi\gnobbi.exe".into()),
            exe_dir_writable: true,
            ..Env::default()
        };
        assert_eq!(
            detect_channel(&win),
            Channel::WindowsPortable { exe: r"C:\Gnobbi\gnobbi.exe".into() }
        );
        assert_eq!(detect_channel(&Env { exe_dir_writable: false, ..win.clone() }), Channel::Unknown);
        let dev = Env { current_exe: Some("C:/dev/target/debug/gnobbi.exe".into()), ..win };
        assert_eq!(detect_channel(&dev), Channel::Unknown);
    }

    #[test]
    fn windows_package_identity_disables_the_updater() {
        let win = Env {
            os: "windows".into(),
            current_exe: Some(r"C:\Gnobbi\gnobbi.exe".into()),
            exe_dir_writable: true,
            ..Env::default()
        };
        let store = detect_channel(&Env { packaged: true, ..win.clone() });
        assert_eq!(store, Channel::WindowsStore);
        assert!(!store.self_updates());
        assert!(detect_channel(&win).self_updates(), "no identity: portable as before");
        // the flag means nothing outside Windows
        assert_eq!(detect_channel(&Env { packaged: true, ..linux() }), Channel::Unknown);
        assert!(detect_channel(&Env { packaged: true, appimage: Some("/x.AppImage".into()), ..linux() }).self_updates());
    }

    #[test]
    fn android_updates_itself_only_in_the_direct_flavor() {
        let android = Env { os: "android".into(), current_exe: Some("/data/app/net.meskatech.gnobbi/lib/arm64/libgnobbi.so".into()), ..Env::default() };
        assert_eq!(detect_channel(&Env { android_direct: true, ..android.clone() }), Channel::AndroidDirect);
        assert!(Channel::AndroidDirect.self_updates());
        assert_eq!(detect_channel(&android), Channel::Unknown, "play build: no updater");
        // the flag means nothing outside Android
        assert_eq!(detect_channel(&Env { android_direct: true, ..linux() }), Channel::Unknown);
    }

    #[test]
    fn only_four_channels_self_update() {
        assert!(Channel::AppImage { target: "x".into() }.self_updates());
        assert!(!Channel::MacStore.self_updates());
        assert!(!Channel::Unknown.self_updates());
    }
}
