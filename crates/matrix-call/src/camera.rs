//! Our camera: one capture backend per system, all feeding the same [`Feed`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use livekit::webrtc::video_frame::{I420Buffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use tokio::sync::mpsc;

use crate::video::{MAX_SIDE, Picture, Screen, Slot, picture};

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
    /// `None`: a [`Preview`], nothing is sent.
    sink: Option<NativeVideoSource>,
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
        if let Some(sink) = &self.sink {
            sink.capture_frame(&frame);
        }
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
    /// itself. `back`: the rear camera of a phone; `source`: the GStreamer source (Linux) or the
    /// id of one of [`cameras`] (else the system's camera).
    pub(crate) fn start(
        source: &str,
        back: bool,
        sink: Option<NativeVideoSource>,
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

/// The cameras of a desktop as `(source, name)`; a phone only has front and back and lists none.
pub fn cameras() -> Vec<(String, String)> {
    platform::cameras()
}

/// Our camera shown to ourselves only: no call, nothing sent or saved. Off when dropped.
pub struct Preview {
    screen: Screen,
    failed: mpsc::Receiver<()>,
    _camera: Camera,
}

impl Preview {
    /// `source` and `back` as for a call's camera; `wake` is called after every new picture.
    /// On a phone or a Mac the permission is asked here when missing.
    pub fn start(
        source: &str,
        back: bool,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let screen = Screen::new(wake);
        let (tx, failed) = mpsc::channel(1);
        let camera = Camera::start(source, back, None, screen.own.clone(), tx)?;
        Ok(Self {
            screen,
            failed,
            _camera: camera,
        })
    }

    /// As [`Slot::take`].
    pub fn take(&self) -> Option<Option<Picture>> {
        self.screen.own.take()
    }

    /// True once, when the camera gave up: refused, missing or gone.
    pub fn failed(&mut self) -> bool {
        self.failed.try_recv().is_ok()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn wait<T>(mut ready: impl FnMut() -> Option<T>) -> T {
        let from = Instant::now();
        loop {
            if let Some(value) = ready() {
                return value;
            }
            assert!(from.elapsed() < Duration::from_secs(20), "nothing came");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Needs GStreamer, as a call with video does.
    #[test]
    fn a_preview_shows_pictures_and_says_when_there_is_no_camera() {
        let preview = Preview::start("videotestsrc is-live=true", false, || {}).unwrap();
        let picture = wait(|| preview.take().flatten());
        assert_eq!((picture.width, picture.height), (640, 480));
        let mut none =
            Preview::start("v4l2src device=/dev/video-none", false, || {}).unwrap();
        wait(|| none.failed().then_some(()));
    }
}
