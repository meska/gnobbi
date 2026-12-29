//! libwebrtc's generic capturer: the ScreenCast portal and PipeWire on Wayland, the
//! ScreenCaptureKit picker on macOS 14. Both ask the user which screen or window.

use std::sync::{Arc, Mutex};

use livekit::webrtc::desktop_capturer::{
    CaptureError, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions,
};

use super::{Bgra, Grab};

#[cfg(target_os = "linux")]
pub(super) fn available() -> bool {
    // There is no generic capturer on X11. The same two variables libwebrtc asks for.
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|kind| kind.starts_with("wayland"))
        && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

#[cfg(target_os = "macos")]
pub(super) fn available() -> bool {
    let fourteen = objc2_foundation::NSOperatingSystemVersion {
        majorVersion: 14,
        minorVersion: 0,
        patchVersion: 0,
    };
    objc2_foundation::NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(fourteen)
}

#[derive(Default)]
struct Latest {
    data: Vec<u8>,
    stride: u32,
    width: u32,
    height: u32,
    new: bool,
    over: bool,
}

/// libwebrtc says nothing when the portal dies: the stream just keeps its last picture. So the
/// bus names that serve a capture must keep the owners they had when the first picture came.
#[cfg(target_os = "linux")]
mod portal {
    use std::time::{Duration, Instant};

    use zbus::blocking::{Connection, fdo::DBusProxy};

    /// The front and every backend that can share a screen. We are not told which one serves us:
    /// losing any that runs ends the share, rather than leave a frozen screen.
    const NAMES: [&str; 6] = [
        "org.freedesktop.portal.Desktop",
        "org.freedesktop.impl.portal.desktop.wlr",
        "org.freedesktop.impl.portal.desktop.hyprland",
        "org.freedesktop.impl.portal.desktop.gnome",
        "org.freedesktop.impl.portal.desktop.kde",
        "org.freedesktop.impl.portal.desktop.cosmic",
    ];

    pub(super) struct Portal {
        bus: DBusProxy<'static>,
        owners: Vec<(&'static str, String)>,
        next: Instant,
    }

    impl Portal {
        pub(super) fn watch() -> Option<Self> {
            let bus = DBusProxy::new(&Connection::session().ok()?).ok()?;
            let owners = NAMES
                .into_iter()
                .filter_map(|name| Some((name, owner(&bus, name)?)))
                .collect();
            Some(Self { bus, owners, next: Instant::now() })
        }

        /// Asked once a second.
        pub(super) fn gone(&mut self) -> bool {
            if Instant::now() < self.next {
                return false;
            }
            self.next = Instant::now() + Duration::from_secs(1);
            lost(&self.owners, |name| owner(&self.bus, name))
        }
    }

    fn owner(bus: &DBusProxy, name: &str) -> Option<String> {
        Some(bus.get_name_owner(name.try_into().ok()?).ok()?.to_string())
    }

    fn lost(had: &[(&str, String)], owner: impl Fn(&str) -> Option<String>) -> bool {
        had.iter().any(|(name, had)| owner(name).as_ref() != Some(had))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_portal_that_leaves_the_bus_or_restarts_is_lost() {
            let had = [(NAMES[0], ":1.1".to_owned()), (NAMES[1], ":1.2".to_owned())];
            let now = |front: Option<&str>, back: Option<&str>| {
                lost(&had, |name| if name == NAMES[0] { front } else { back }.map(str::to_owned))
            };
            assert!(!now(Some(":1.1"), Some(":1.2")));
            assert!(now(Some(":1.1"), None), "backend died");
            assert!(now(None, Some(":1.2")), "front died");
            assert!(now(Some(":1.1"), Some(":1.9")), "another process took the name");
        }
    }
}

struct Desktop {
    capturer: DesktopCapturer,
    latest: Arc<Mutex<Latest>>,
    /// Watched from the first picture, when the portal serving us is surely running.
    #[cfg(target_os = "linux")]
    portal: Option<portal::Portal>,
}

pub(crate) fn open() -> Option<Box<dyn Grab>> {
    let mut options = DesktopCapturerOptions::new(DesktopCaptureSourceType::Generic);
    options.set_include_cursor(true);
    let Some(mut capturer) = DesktopCapturer::new(options) else {
        tracing::warn!("no screen capturer on this system");
        return None;
    };
    let latest = Arc::new(Mutex::new(Latest::default()));
    let into = latest.clone();
    capturer.start_capture(None, move |result| {
        let mut latest = into.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok(frame) => {
                latest.data.clear();
                latest.data.extend_from_slice(frame.data());
                latest.stride = frame.stride();
                latest.width = frame.width().max(0) as u32;
                latest.height = frame.height().max(0) as u32;
                latest.new = true;
            }
            // Cancelled, refused, or what was shared is gone.
            Err(CaptureError::Permanent) => {
                if !std::mem::replace(&mut latest.over, true) {
                    tracing::warn!("screen capture refused or over");
                }
            }
            // Still choosing, or nothing this time.
            Err(CaptureError::Temporary) => {}
        }
    });
    Some(Box::new(Desktop {
        capturer,
        latest,
        #[cfg(target_os = "linux")]
        portal: None,
    }))
}

impl Grab for Desktop {
    fn grab(&mut self, put: &mut dyn FnMut(Bgra)) -> bool {
        // The portal answers through GLib's default context, which nothing else here may run.
        #[cfg(target_os = "linux")]
        for _ in 0..64 {
            if !glib::MainContext::default().iteration(false) {
                break;
            }
        }
        self.capturer.capture_frame();
        let mut latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        if std::mem::take(&mut latest.new) {
            #[cfg(target_os = "linux")]
            if self.portal.is_none() {
                self.portal = portal::Portal::watch();
            }
            put(Bgra {
                data: &latest.data,
                stride: latest.stride,
                width: latest.width,
                height: latest.height,
            });
        }
        #[cfg(target_os = "linux")]
        if self.portal.as_mut().is_some_and(portal::Portal::gone)
            && !std::mem::replace(&mut latest.over, true)
        {
            tracing::warn!("screen capture over: its portal is gone");
        }
        !latest.over
    }
}
