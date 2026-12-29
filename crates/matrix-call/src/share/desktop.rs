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

struct Desktop {
    capturer: DesktopCapturer,
    latest: Arc<Mutex<Latest>>,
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
    Some(Box::new(Desktop { capturer, latest }))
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
            put(Bgra {
                data: &latest.data,
                stride: latest.stride,
                width: latest.width,
                height: latest.height,
            });
        }
        !latest.over
    }
}
