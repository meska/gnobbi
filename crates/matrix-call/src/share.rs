//! Our screen or one of our windows, as the system's own picker chooses it. One capture backend per
//! system behind [`Grab`]; the thread here makes, uses and destroys it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::video_frame::{I420Buffer, VideoBuffer};
use tokio::sync::mpsc;

#[cfg_attr(
    any(target_os = "linux", target_os = "macos"),
    path = "share/desktop.rs"
)]
#[cfg_attr(target_os = "windows", path = "share/windows.rs")]
#[cfg_attr(any(target_os = "ios", target_os = "android"), path = "share/none.rs")]
mod platform;
pub(crate) use platform::open;

/// Whether this system can share its screen: without it there is no button.
pub fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(platform::available)
}

/// Longest side of what we send.
const MAX_SIDE: u32 = 1920;
/// shortcut: 15 pictures a second, raise it if asked.
const EVERY: Duration = Duration::from_millis(66);

/// A picture of the capture: B, G, R, A in memory, rows `stride` bytes apart.
pub(crate) struct Bgra<'a> {
    pub data: &'a [u8],
    pub stride: u32,
    pub width: u32,
    pub height: u32,
}

/// A running capture.
pub(crate) trait Grab {
    /// Hands over the new picture, if there is one. `false`: the capture is over.
    fn grab(&mut self, put: &mut dyn FnMut(Bgra)) -> bool;
}

/// What the capture thread says.
pub(crate) enum Signal {
    /// The first picture is here: publish it, with this size.
    First { width: u32, height: u32 },
    /// Nothing more comes; before `First`, nothing was ever shared.
    Over,
}

/// Runs while it lives.
pub(crate) struct Capture {
    stop: Arc<AtomicBool>,
    pub signals: mpsc::Receiver<Signal>,
}

impl Capture {
    /// `open` shows the system's picker, on the capture thread; every picture goes to `put`,
    /// repeated while the source stays still.
    pub(crate) fn start(
        open: impl FnOnce() -> Option<Box<dyn Grab>> + Send + 'static,
        mut put: impl FnMut(&I420Buffer) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (tell, signals) = mpsc::channel(2);
        let stopped = stop.clone();
        // Not joined: a picker still open would block whoever stops.
        std::thread::spawn(move || {
            if let Some(mut grab) = open() {
                let mut last: Option<I420Buffer> = None;
                let mut said = false;
                while !stopped.load(Ordering::Relaxed) {
                    let mut new = None;
                    let live = grab.grab(&mut |picture| new = convert(picture));
                    last = new.or(last);
                    if let Some(picture) = &last {
                        if !std::mem::replace(&mut said, true) {
                            let (width, height) = (picture.width(), picture.height());
                            let _ = tell.try_send(Signal::First { width, height });
                        }
                        put(picture);
                    }
                    if !live {
                        break;
                    }
                    std::thread::sleep(EVERY);
                }
            }
            let _ = tell.try_send(Signal::Over);
        });
        Self { stop, signals }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// To I420, at most [`MAX_SIDE`] on the long side, both sides even. `None`: not a picture.
fn convert(from: Bgra) -> Option<I420Buffer> {
    let Bgra {
        data,
        stride,
        width,
        height,
    } = from;
    let row = u64::from(width) * 4;
    if width < 2
        || height < 2
        || u64::from(stride) < row
        || (data.len() as u64) < u64::from(stride) * u64::from(height)
    {
        return None;
    }
    let mut full = I420Buffer::new(width, height);
    let (stride_y, stride_u, stride_v) = full.strides();
    let (y, u, v) = full.data_mut();
    // libyuv names the order of a little-endian word: «ARGB» is B, G, R, A in memory.
    yuv_helper::argb_to_i420(
        data,
        stride,
        y,
        stride_y,
        u,
        stride_u,
        v,
        stride_v,
        width as i32,
        height as i32,
    );
    let side = width.max(height);
    let fit = |n: u32| {
        let n = if side > MAX_SIDE {
            n * MAX_SIDE / side
        } else {
            n
        };
        (n & !1).max(2)
    };
    let (w, h) = (fit(width), fit(height));
    Some(if (w, h) == (width, height) {
        full
    } else {
        full.scale(w as i32, h as i32)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    /// Gives `script` one step a tick (`Some`: a picture, `None`: none yet), then is over.
    struct Fake {
        script: std::vec::IntoIter<Option<u8>>,
        forever: bool,
        dropped: Arc<AtomicBool>,
    }

    impl Grab for Fake {
        fn grab(&mut self, put: &mut dyn FnMut(Bgra)) -> bool {
            match self.script.next() {
                Some(Some(grey)) => put(Bgra {
                    data: &[grey; 16],
                    stride: 8,
                    width: 2,
                    height: 2,
                }),
                Some(None) => {}
                None => return self.forever,
            }
            true
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    fn run(script: Vec<Option<u8>>, forever: bool) -> (Capture, Arc<Mutex<u32>>, Arc<AtomicBool>) {
        let (frames, dropped) = (Arc::new(Mutex::new(0)), Arc::new(AtomicBool::new(false)));
        let (count, fake) = (frames.clone(), dropped.clone());
        let capture = Capture::start(
            move || {
                Some(Box::new(Fake {
                    script: script.into_iter(),
                    forever,
                    dropped: fake,
                }) as Box<dyn Grab>)
            },
            move |_| *count.lock().unwrap() += 1,
        );
        (capture, frames, dropped)
    }

    fn next(capture: &mut Capture) -> Option<&'static str> {
        for _ in 0..200 {
            match capture.signals.try_recv() {
                Ok(Signal::First { width, height }) => {
                    assert_eq!((width, height), (2, 2));
                    return Some("first");
                }
                Ok(Signal::Over) => return Some("over"),
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        None
    }

    #[test]
    fn nothing_is_said_to_publish_before_the_first_picture() {
        let (mut capture, frames, _) = run(vec![None, None], false);
        assert_eq!(next(&mut capture), Some("over"), "refused or cancelled");
        assert_eq!(*frames.lock().unwrap(), 0);
        let (mut capture, frames, _) = run(vec![None, Some(1), None], false);
        assert_eq!(next(&mut capture), Some("first"));
        assert_eq!(next(&mut capture), Some("over"));
        // The picture is repeated while the source stays still.
        assert!(*frames.lock().unwrap() >= 2);
    }

    #[test]
    fn a_picker_that_cannot_open_shares_nothing() {
        let mut capture = Capture::start(|| None, |_| {});
        assert_eq!(next(&mut capture), Some("over"));
    }

    #[test]
    fn dropping_the_capture_stops_its_thread() {
        let (mut capture, _, dropped) = run(vec![Some(1)], true);
        assert_eq!(next(&mut capture), Some("first"));
        drop(capture);
        for _ in 0..200 {
            if dropped.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the capture outlived its owner");
    }

    #[test]
    fn a_picture_is_converted_scaled_and_made_even() {
        // Red, with padding after each row that must not show.
        let picture = |width: u32, height: u32| {
            let stride = width * 4 + 12;
            let mut data = vec![0x55; (stride * height) as usize];
            for row in data.chunks_mut(stride as usize) {
                for pixel in row[..width as usize * 4].chunks_mut(4) {
                    pixel.copy_from_slice(&[0, 0, 255, 255]);
                }
            }
            convert(Bgra {
                data: &data,
                stride,
                width,
                height,
            })
            .map(|i420| {
                let (y, u, v) = i420.data();
                assert!(
                    y.iter().all(|y| (78..=84).contains(y)),
                    "{}x{}",
                    width,
                    height
                );
                assert!(u.iter().all(|u| (88..=92).contains(u)) && v.iter().all(|v| *v > 236));
                (i420.width(), i420.height())
            })
        };
        assert_eq!(picture(3840, 2160), Some((1920, 1080)));
        assert_eq!(picture(1001, 601), Some((1000, 600)));
        assert_eq!(picture(640, 480), Some((640, 480)));
        assert_eq!(picture(1, 1), None);
        let short = [0; 8];
        assert!(
            convert(Bgra {
                data: &short,
                stride: 8,
                width: 2,
                height: 2
            })
            .is_none(),
            "truncated"
        );
    }
}
