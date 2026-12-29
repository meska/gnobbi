//! Our camera: one capture backend per system, all feeding the same [`Feed`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use livekit::webrtc::video_frame::{I420Buffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use tokio::sync::mpsc;

use crate::video::{MAX_SIDE, Slot, picture};

#[cfg_attr(target_os = "linux", path = "camera/linux.rs")]
#[cfg_attr(target_os = "android", path = "camera/android.rs")]
#[cfg_attr(any(target_os = "ios", target_os = "macos"), path = "camera/apple.rs")]
#[cfg_attr(target_os = "windows", path = "camera/windows.rs")]
mod platform;
#[cfg(target_os = "android")]
pub(crate) use platform::init;

pub(crate) const WIDTH: u32 = 640;
pub(crate) const HEIGHT: u32 = 480;

/// Where a backend puts what the device gives.
struct Feed {
    sink: NativeVideoSource,
    own: Slot,
    token: u64,
    failed: mpsc::Sender<()>,
    stopped: AtomicBool,
}

impl Feed {
    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    /// One picture, to be turned clockwise by `rotation` to stand upright.
    fn frame(&self, buffer: I420Buffer, rotation: VideoRotation) {
        if self.stopped() {
            return;
        }
        let frame = VideoFrame::new(rotation, buffer);
        self.sink.capture_frame(&frame);
        self.own.put(self.token, picture(&frame.buffer, rotation, MAX_SIDE));
    }

    /// The device gave up by itself (or was refused).
    fn fail(&self, why: &str) {
        if !self.stopped() {
            tracing::warn!(why, "call camera stopped");
            self.own.end(self.token);
            let _ = self.failed.try_send(());
        }
    }
}

/// Runs while it lives.
pub(crate) struct Camera {
    feed: Arc<Feed>,
    _device: platform::Device,
}

impl Camera {
    /// Frames go to `sink` and to the `own` slot. `failed` gets a word when the camera stops by
    /// itself. `back`: the rear camera of a phone; `source`: the GStreamer source (Linux).
    pub(crate) fn start(
        source: &str,
        back: bool,
        sink: NativeVideoSource,
        own: Slot,
        failed: mpsc::Sender<()>,
    ) -> std::io::Result<Self> {
        let token = own.begin();
        let feed = Arc::new(Feed {
            sink,
            own,
            token,
            failed,
            stopped: AtomicBool::new(false),
        });
        let device = platform::start(source, back, feed.clone())?;
        Ok(Self {
            feed,
            _device: device,
        })
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.feed.stopped.store(true, Ordering::Relaxed);
        self.feed.own.end(self.feed.token);
    }
}
