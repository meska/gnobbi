//! In-app video playback. Apple: AVPlayer decodes (system codecs only) and an AVPlayerItemVideoOutput hands the frames over as RGBA.
//! Elsewhere `open` answers `None` and the caller keeps the system opener.

use std::path::Path;

/// One decoded picture, tightly packed RGBA8.
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

pub struct VideoPlayer {
    #[cfg(any(target_os = "ios", target_os = "macos"))]
    av: av::Av,
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
impl VideoPlayer {
    /// Starts nothing yet: the file is opened paused. Must run on the main thread (AVFoundation's rule); `None` if it cannot.
    pub fn open(path: &Path) -> Option<Self> {
        av::Av::open(path).map(|av| Self { av })
    }
    pub fn play(&self) { self.av.play() }
    pub fn pause(&self) { self.av.pause() }
    pub fn playing(&self) -> bool { self.av.playing() }
    /// The system could not decode the file (known a moment after `open`).
    pub fn failed(&self) -> bool { self.av.failed() }
    /// Seconds; 0 until the length is known.
    pub fn duration(&self) -> f64 { self.av.duration() }
    pub fn position(&self) -> f64 { self.av.position() }
    pub fn seek(&self, seconds: f64) { self.av.seek(seconds) }
    pub fn mute(&self, muted: bool) { self.av.mute(muted) }
    /// The next picture to show, if the player has a new one since the last call.
    pub fn frame(&self) -> Option<Frame> { self.av.frame() }
}

#[cfg(not(any(target_os = "ios", target_os = "macos")))]
impl VideoPlayer {
    pub fn open(_path: &Path) -> Option<Self> { None }
    pub fn play(&self) {}
    pub fn pause(&self) {}
    pub fn playing(&self) -> bool { false }
    pub fn failed(&self) -> bool { false }
    pub fn duration(&self) -> f64 { 0. }
    pub fn position(&self) -> f64 { 0. }
    pub fn seek(&self, _seconds: f64) {}
    pub fn mute(&self, _muted: bool) {}
    pub fn frame(&self) -> Option<Frame> { None }
}

impl VideoPlayer {
    /// Play/pause; from the end it starts over.
    pub fn toggle(&self) {
        if self.playing() {
            self.pause();
        } else {
            let length = self.duration();
            if length > 0. && self.position() >= length - 0.1 { self.seek(0.); }
            self.play();
        }
    }
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
mod av {
    use super::Frame;
    use objc2::{rc::Retained, runtime::AnyObject, AnyThread, MainThreadMarker};
    use objc2_av_foundation::{AVPlayer, AVPlayerItem, AVPlayerItemStatus, AVPlayerItemVideoOutput};
    use objc2_core_media::CMTime;
    use objc2_core_video::{CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress};
    use objc2_foundation::{NSDictionary, NSNumber, NSString, NSURL};
    use std::path::Path;

    /// kCVPixelFormatType_32BGRA.
    const BGRA: i32 = 0x4247_5241;

    pub struct Av {
        player: Retained<AVPlayer>,
        item: Retained<AVPlayerItem>,
        output: Retained<AVPlayerItemVideoOutput>,
    }

    fn seconds(t: CMTime) -> f64 {
        // flags bit 0 = valid; an indefinite or invalid time (length not known yet) is 0.
        if t.flags.0 & 1 == 0 || t.timescale <= 0 { 0. } else { t.value as f64 / f64::from(t.timescale) }
    }

    impl Av {
        pub fn open(path: &Path) -> Option<Self> {
            let mtm = MainThreadMarker::new()?;
            unsafe {
                let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
                let item = AVPlayerItem::playerItemWithURL(&url, mtm);
                let format: Retained<AnyObject> = Retained::into_super(Retained::into_super(NSNumber::new_i32(BGRA))).into_super();
                let key = NSString::from_str("PixelFormatType"); // kCVPixelBufferPixelFormatTypeKey
                let attributes = NSDictionary::from_retained_objects(&[&*key], &[format]);
                let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(AVPlayerItemVideoOutput::alloc(), Some(&attributes));
                item.addOutput(&output);
                let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
                Some(Self { player, item, output })
            }
        }
        pub fn play(&self) { unsafe { self.player.play() } }
        pub fn pause(&self) { unsafe { self.player.pause() } }
        pub fn playing(&self) -> bool { unsafe { self.player.rate() != 0. } }
        pub fn failed(&self) -> bool { unsafe { self.item.status() == AVPlayerItemStatus::Failed } }
        pub fn duration(&self) -> f64 { seconds(unsafe { self.item.duration() }) }
        pub fn position(&self) -> f64 { seconds(unsafe { self.item.currentTime() }) }
        pub fn seek(&self, to: f64) { unsafe { self.player.seekToTime(CMTime::new((to.max(0.) * 1000.) as i64, 1000)) } }
        pub fn mute(&self, muted: bool) { unsafe { self.player.setMuted(muted) } }
        pub fn frame(&self) -> Option<Frame> {
            unsafe {
                let now = self.item.currentTime();
                if !self.output.hasNewPixelBufferForItemTime(now) { return None; }
                let buffer = self.output.copyPixelBufferForItemTime_itemTimeForDisplay(now, std::ptr::null_mut())?;
                if CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly) != 0 { return None; }
                let (width, height, stride) = (CVPixelBufferGetWidth(&buffer), CVPixelBufferGetHeight(&buffer), CVPixelBufferGetBytesPerRow(&buffer));
                let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
                let mut rgba = Vec::new();
                if !base.is_null() && width > 0 && height > 0 && stride >= width * 4 {
                    rgba.reserve_exact(width * height * 4);
                    for row in 0..height {
                        for px in std::slice::from_raw_parts(base.add(row * stride), width * 4).chunks_exact(4) {
                            rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
                        }
                    }
                }
                CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly);
                (!rgba.is_empty()).then_some(Frame { width, height, rgba })
            }
        }
    }

    impl Drop for Av {
        fn drop(&mut self) {
            unsafe { self.player.pause() }
        }
    }
}
