//! Pictures of a call on their way to the window: one slot each for the other side and for our own
//! camera, holding only the newest frame. A late one is replaced, never queued.

use std::sync::{Arc, Mutex};

use livekit::track::TrackSource;
use livekit::webrtc::video_frame::native::VideoFrameBufferExt;
use livekit::webrtc::video_frame::{I420Buffer, VideoBuffer, VideoFormatType, VideoRotation};

/// Longest side of a picture handed to the window: more costs time and memory, not sight.
pub(crate) const MAX_SIDE: u32 = 1280;
/// A shared screen holds text: it keeps more.
pub(crate) const SHARE_SIDE: u32 = 1920;

/// Upright RGBA.
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

#[derive(Default)]
struct State {
    /// Which track may write.
    owner: u64,
    changed: bool,
    /// A picture is on its way to the window or in it.
    showing: bool,
    picture: Option<Picture>,
}

#[derive(Clone)]
pub struct Slot {
    state: Arc<Mutex<State>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Slot {
    fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            state: Arc::default(),
            wake,
        }
    }

    /// `write` runs when `token` still owns the slot (`None`: whoever owns it).
    fn set(&self, token: Option<u64>, write: impl FnOnce(&mut State)) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if token.is_some_and(|token| token != state.owner) {
                return;
            }
            write(&mut state);
            state.changed = true;
        }
        (self.wake)();
    }

    /// A new track takes the slot over: what was there goes away.
    pub(crate) fn begin(&self) -> u64 {
        let mut token = 0;
        self.set(None, |state| {
            state.owner += 1;
            (state.picture, state.showing) = (None, false);
            token = state.owner;
        });
        token
    }

    pub(crate) fn put(&self, token: u64, picture: Picture) {
        self.set(Some(token), |state| (state.picture, state.showing) = (Some(picture), true));
    }

    /// Nothing to show for now.
    pub(crate) fn blank(&self, token: u64) {
        self.set(Some(token), |state| (state.picture, state.showing) = (None, false));
    }

    /// The track of `token` is over: nothing of it shows any more, even a frame still being made.
    pub(crate) fn end(&self, token: u64) {
        self.set(Some(token), |state| {
            state.owner += 1;
            (state.picture, state.showing) = (None, false);
        });
    }

    /// There is a picture here, taken or not.
    pub fn showing(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).showing
    }

    /// `None`: nothing new. `Some(None)`: the picture is gone.
    pub fn take(&self) -> Option<Option<Picture>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut state.changed).then(|| state.picture.take())
    }
}

/// Where the video of one account's calls goes.
#[derive(Clone)]
pub struct Screen {
    pub remote: Slot,
    pub own: Slot,
    /// The screen the other side shares.
    pub share: Slot,
    /// The GStreamer source of the camera (Linux).
    pub camera: String,
}

impl Screen {
    /// `wake` is called after every change, off the UI thread.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        Self {
            remote: Slot::new(wake.clone()),
            own: Slot::new(wake.clone()),
            share: Slot::new(wake),
            camera: "v4l2src".into(),
        }
    }
}

impl Screen {
    /// Where the pictures of a remote track of `source` go.
    pub(crate) fn slot(&self, source: TrackSource) -> &Slot {
        if source == TrackSource::Screenshare { &self.share } else { &self.remote }
    }
}

fn convert(buffer: &I420Buffer) -> Picture {
    let (width, height) = (buffer.width(), buffer.height());
    let mut rgba = vec![0; width as usize * height as usize * 4];
    // libyuv names the order of a little-endian word: «ABGR» is R, G, B, A in memory.
    buffer.to_argb(
        VideoFormatType::ABGR,
        &mut rgba,
        width * 4,
        width as i32,
        height as i32,
    );
    Picture {
        width: width as usize,
        height: height as usize,
        rgba,
    }
}

/// Turned as the sender's camera says, and no larger than the window needs.
pub(crate) fn picture(buffer: &dyn VideoBuffer, rotation: VideoRotation, most: u32) -> Picture {
    let mut i420 = buffer.to_i420();
    let side = i420.width().max(i420.height());
    if side > most {
        let fit = |n: u32| (n * most / side).max(2) as i32;
        i420 = i420.scale(fit(i420.width()), fit(i420.height()));
    }
    rotate(convert(&i420), rotation)
}

fn rotate(from: Picture, rotation: VideoRotation) -> Picture {
    let (w, h) = (from.width, from.height);
    let (width, height) = match rotation {
        VideoRotation::VideoRotation0 => return from,
        VideoRotation::VideoRotation180 => (w, h),
        VideoRotation::VideoRotation90 | VideoRotation::VideoRotation270 => (h, w),
    };
    let mut rgba = Vec::with_capacity(from.rgba.len());
    for y in 0..height {
        for x in 0..width {
            // The pixel of `from` that lands on (x, y), turning clockwise.
            let (sx, sy) = match rotation {
                VideoRotation::VideoRotation90 => (y, h - 1 - x),
                VideoRotation::VideoRotation180 => (w - 1 - x, h - 1 - y),
                _ => (w - 1 - y, x),
            };
            let at = (sy * w + sx) * 4;
            rgba.extend_from_slice(&from.rgba[at..at + 4]);
        }
    }
    Picture {
        width,
        height,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_red_frame_stays_red_and_a_large_one_is_scaled_down() {
        let mut red = I420Buffer::new(2000, 1000);
        let (y, u, v) = red.data_mut();
        // BT.601 red.
        y.fill(81);
        u.fill(90);
        v.fill(240);
        let picture = picture(&red, VideoRotation::VideoRotation0, MAX_SIDE);
        assert_eq!((picture.width, picture.height), (1280, 640));
        let [r, g, b, a] = picture.rgba[..4] else {
            panic!()
        };
        assert!(r > 240 && g < 20 && b < 20 && a == 255, "{r} {g} {b} {a}");
    }

    #[test]
    fn rotation_turns_clockwise() {
        // 2x1: A then B.
        let turned = |rotation| {
            let from = Picture {
                width: 2,
                height: 1,
                rgba: vec![1, 1, 1, 1, 2, 2, 2, 2],
            };
            let p = rotate(from, rotation);
            (
                p.width,
                p.height,
                p.rgba.iter().step_by(4).copied().collect::<Vec<_>>(),
            )
        };
        assert_eq!(turned(VideoRotation::VideoRotation90), (1, 2, vec![1, 2]));
        assert_eq!(turned(VideoRotation::VideoRotation180), (2, 1, vec![2, 1]));
        assert_eq!(turned(VideoRotation::VideoRotation270), (1, 2, vec![2, 1]));
    }

    #[test]
    fn a_slot_keeps_only_the_newest_and_nothing_of_a_track_that_ended() {
        let screen = Screen::new(|| {});
        let slot = &screen.remote;
        let one = |n| Picture {
            width: 1,
            height: 1,
            rgba: vec![n; 4],
        };
        let shown = |slot: &Slot| slot.take().map(|p| p.map(|p| p.rgba[0]));
        assert_eq!(shown(slot), None);
        let first = slot.begin();
        slot.put(first, one(1));
        slot.put(first, one(2));
        assert_eq!(shown(slot), Some(Some(2)));
        assert_eq!(shown(slot), None);
        let second = slot.begin();
        slot.put(first, one(3));
        slot.end(first);
        slot.put(second, one(4));
        assert_eq!(shown(slot), Some(Some(4)));
        slot.end(second);
        slot.put(second, one(5));
        assert_eq!(shown(slot), Some(None));
    }
}
