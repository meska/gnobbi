//! The camera on Linux, through GStreamer.
//! shortcut: `gst-launch-1.0` as a process, so nothing links GStreamer and a failing driver takes
//! only itself down; fixed 640x480. A linked pipeline when a device list or a resolution is wanted.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use livekit::webrtc::video_frame::{I420Buffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::native::NativeVideoSource;
use tokio::sync::mpsc;

use crate::video::{Slot, picture};

pub(crate) const WIDTH: u32 = 640;
pub(crate) const HEIGHT: u32 = 480;

/// Runs while it lives.
pub(crate) struct Camera {
    child: Child,
    stopped: Arc<AtomicBool>,
}

impl Camera {
    /// Frames of `source` go to `sink` and to the `own` slot. `failed` gets a word when the
    /// camera stops by itself.
    pub(crate) fn start(
        source: &str,
        sink: NativeVideoSource,
        own: Slot,
        failed: mpsc::Sender<()>,
    ) -> std::io::Result<Self> {
        let caps = format!(
            "video/x-raw,format=I420,width={WIDTH},height={HEIGHT},framerate=24/1,pixel-aspect-ratio=1/1"
        );
        let mut child = Command::new("gst-launch-1.0")
            .arg("-q")
            .args(source.split_whitespace())
            .args(["!", "videorate", "!", "videoconvert", "!"])
            .args(["videoscale", "add-borders=true", "!", &caps, "!"])
            .args(["queue", "leaky=downstream", "max-size-buffers=1", "!"])
            .args(["fdsink", "fd=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut pipe = child.stdout.take().expect("piped");
        let stopped = Arc::new(AtomicBool::new(false));
        let camera = Self {
            child,
            stopped: stopped.clone(),
        };
        let token = own.begin();
        std::thread::Builder::new()
            .name("call-camera".into())
            .spawn(move || {
                let (width, height) = (WIDTH as usize, HEIGHT as usize);
                let (luma, chroma) = (width * height, width * height / 4);
                let mut raw = vec![0; luma + 2 * chroma];
                while pipe.read_exact(&mut raw).is_ok() && !stopped.load(Ordering::Relaxed) {
                    let mut buffer = I420Buffer::new(WIDTH, HEIGHT);
                    let (y, u, v) = buffer.data_mut();
                    y.copy_from_slice(&raw[..luma]);
                    u.copy_from_slice(&raw[luma..luma + chroma]);
                    v.copy_from_slice(&raw[luma + chroma..]);
                    let frame = VideoFrame::new(VideoRotation::VideoRotation0, buffer);
                    sink.capture_frame(&frame);
                    own.put(token, picture(&frame.buffer, frame.rotation));
                }
                own.end(token);
                if !stopped.load(Ordering::Relaxed) {
                    tracing::warn!("call camera stopped: no device, or GStreamer cannot use it");
                    let _ = failed.try_send(());
                }
            })?;
        Ok(camera)
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
