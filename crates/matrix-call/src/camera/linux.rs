//! The camera on Linux, through GStreamer.
//! shortcut: `gst-launch-1.0` as a process, so nothing links GStreamer and a failing driver takes
//! only itself down; fixed 640x480. A linked pipeline when a resolution is wanted.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use livekit::webrtc::video_frame::{I420Buffer, VideoRotation};

use super::{Feed, HEIGHT, WIDTH};

/// The process runs while this lives.
pub(super) struct Device(Child);

/// The V4L2 capture devices; the other nodes of a device (metadata) have an `index` above 0.
/// shortcut: a camera only PipeWire knows is not listed, it still works as the default.
pub(super) fn cameras() -> Vec<(String, String)> {
    let Ok(nodes) = std::fs::read_dir("/sys/class/video4linux") else {
        return Vec::new();
    };
    let mut found: Vec<(u32, String)> = nodes
        .flatten()
        .filter_map(|node| {
            let n = node.file_name().to_str()?.strip_prefix("video")?.parse().ok()?;
            let read = |file| std::fs::read_to_string(node.path().join(file)).ok();
            (read("index")?.trim() == "0").then_some((n, read("name")?.trim().to_owned()))
        })
        .collect();
    found.sort();
    found
        .into_iter()
        .map(|(n, name)| (format!("v4l2src device=/dev/video{n}"), name))
        .collect()
}

pub(super) fn start(source: &str, _back: bool, feed: Arc<Feed>) -> std::io::Result<Device> {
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
    let device = Device(child);
    std::thread::Builder::new()
        .name("call-camera".into())
        .spawn(move || {
            let (width, height) = (WIDTH as usize, HEIGHT as usize);
            let (luma, chroma) = (width * height, width * height / 4);
            let mut raw = vec![0; luma + 2 * chroma];
            while pipe.read_exact(&mut raw).is_ok() && !feed.stopped() {
                let mut buffer = I420Buffer::new(WIDTH, HEIGHT);
                let (y, u, v) = buffer.data_mut();
                y.copy_from_slice(&raw[..luma]);
                u.copy_from_slice(&raw[luma..luma + chroma]);
                v.copy_from_slice(&raw[luma + chroma..]);
                feed.frame(buffer, VideoRotation::VideoRotation0);
            }
            feed.fail("no device, or GStreamer cannot use it");
        })?;
    Ok(device)
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
