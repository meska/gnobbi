//! In-app video playback. Apple: AVPlayer decodes (system codecs only) and an AVPlayerItemVideoOutput hands the frames over as RGBA.
//! Windows: Media Foundation decodes in a child process (`video_child.rs`), without sound. Elsewhere `open` answers `None` and the caller keeps the system opener.

use std::{ops::Range, path::Path, sync::Arc};

/// One decoded picture, tightly packed RGBA8.
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// Container of a video file by its brand (AVFoundation picks the demuxer from the name and type): (extension, UTI).
pub fn container(file: &[u8]) -> (&'static str, &'static str) {
    if file.get(8..12) == Some(b"qt  ") { ("mov", "com.apple.quicktime-movie") } else { ("mp4", "public.mpeg-4") }
}

/// The bytes of `data` a loader request for `want` bytes from `offset` gets (a negative or oversized request is cut to the file).
pub fn byte_range(len: usize, offset: i64, want: i64) -> Range<usize> {
    let start = usize::try_from(offset).unwrap_or(0).min(len);
    start..start.saturating_add(usize::try_from(want).unwrap_or(0)).min(len)
}

/// The pictures of a clip held in memory at `times` (seconds), no longer than `side` pixels, upright. Blocking: call off the
/// main thread.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) fn memory_pictures(bytes: Arc<[u8]>, times: &[f64], side: usize) -> Vec<Frame> {
    av::pictures(bytes, times, side)
}

pub struct VideoPlayer {
    #[cfg(any(target_os = "ios", target_os = "macos"))]
    av: av::Av,
    #[cfg(windows)]
    mf: crate::video_child::Player,
}

#[cfg(windows)]
impl VideoPlayer {
    /// Windows plays from memory only (a file path would be a plaintext copy for nothing).
    pub fn open(_path: &Path) -> Option<Self> { None }
    /// Starts nothing yet and never waits: the child opens the clip paused on its first picture, `duration()` is 0 until it has one and `failed()` tells it cannot be decoded here; `None` only when the child cannot start.
    pub fn open_memory(bytes: Arc<[u8]>) -> Option<Self> { crate::video_child::Player::open(bytes).map(|mf| Self { mf }) }
    pub fn set_looping(&self, on: bool) { self.mf.set_looping(on) }
    pub fn play(&self) { self.mf.play() }
    pub fn pause(&self) { self.mf.pause() }
    pub fn playing(&self) -> bool { self.mf.playing() }
    pub fn failed(&self) -> bool { self.mf.failed() }
    pub fn duration(&self) -> f64 { self.mf.duration() }
    pub fn position(&self) -> f64 { self.mf.position() }
    pub fn seek(&self, seconds: f64) { self.mf.seek(seconds) }
    /// The pictures carry no sound yet.
    pub fn mute(&self, _muted: bool) {}
    pub fn volume(&self, _percent: u8) {}
    pub fn silent(&self) -> bool { false }
    pub fn blind(&self) -> bool { false }
    // shortcut: the Media Foundation child still hands over the file's size; scale there if Windows proves slow.
    pub fn limit(&self, _side: u32) {}
    pub fn frame(&self) -> Option<Frame> { self.mf.frame() }
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
impl VideoPlayer {
    /// Starts nothing yet: the file is opened paused. Must run on the main thread (AVFoundation's rule); `None` if it cannot.
    pub fn open(path: &Path) -> Option<Self> {
        av::Av::open(path).map(|av| Self { av })
    }
    /// Plays from memory: nothing is written to disk (the bytes may be a decrypted attachment). Same rules as `open`.
    pub fn open_memory(bytes: Arc<[u8]>) -> Option<Self> {
        av::Av::open_memory(bytes).map(|av| Self { av })
    }
    /// A looping player starts over at the end and never pauses there; a non-looping one pauses on the last frame.
    pub fn set_looping(&self, on: bool) { self.av.set_looping(on) }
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
    /// This player's sound only: the system volume is untouched.
    pub fn volume(&self, percent: u8) { self.av.volume(percent) }
    /// The file has a sound that could not be taken: the pictures play without it. Known once `duration` is.
    pub fn silent(&self) -> bool { self.av.silent() }
    /// The file has pictures that cannot be shown here: its sound plays alone. Known once `duration` is.
    pub fn blind(&self) -> bool { self.av.blind() }
    pub fn muted(&self) -> bool { self.av.muted() }
    /// The AVPlayer itself, for AVKit's controller to show (the same player: the video stays in memory).
    pub fn av_player(&self) -> objc2::rc::Retained<objc2::runtime::AnyObject> { self.av.player_object() }
    /// Pictures no longer than `side` pixels, never enlarged: a bubble needs no more. Call before the first `frame`.
    pub fn limit(&self, side: u32) { self.av.limit(side) }
    /// The next picture to show, if the player has a new one since the last call.
    pub fn frame(&self) -> Option<Frame> { self.av.frame() }
}

#[cfg(not(any(target_os = "ios", target_os = "macos", windows)))]
impl VideoPlayer {
    pub fn open(_path: &Path) -> Option<Self> { None }
    pub fn open_memory(_bytes: Arc<[u8]>) -> Option<Self> { None }
    pub fn set_looping(&self, _on: bool) {}
    pub fn play(&self) {}
    pub fn pause(&self) {}
    pub fn playing(&self) -> bool { false }
    pub fn failed(&self) -> bool { false }
    pub fn duration(&self) -> f64 { 0. }
    pub fn position(&self) -> f64 { 0. }
    pub fn seek(&self, _seconds: f64) {}
    pub fn mute(&self, _muted: bool) {}
    pub fn volume(&self, _percent: u8) {}
    pub fn silent(&self) -> bool { false }
    pub fn blind(&self) -> bool { false }
    pub fn limit(&self, _side: u32) {}
    pub fn frame(&self) -> Option<Frame> { None }
}

impl VideoPlayer {
    /// A non-looping video has played to its last frame.
    pub fn ended(&self) -> bool {
        let length = self.duration();
        length > 0. && self.position() >= length - 0.05 && !self.playing()
    }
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
    use super::{byte_range, container, Frame};
    use crate::{video_orientation::{orientation, Orientation}, video_pixels::{rgba, Rect}, video_webm::Left};
    use dispatch2::DispatchQueue;
    use objc2::{define_class, msg_send, rc::Retained, runtime::{AnyObject, NSObject, ProtocolObject}, AnyThread, DefinedClass, MainThreadMarker};
    use objc2_av_foundation::{AVAssetResourceLoader, AVAssetResourceLoaderDelegate, AVAssetResourceLoadingRequest, AVPlayer, AVPlayerActionAtItemEnd, AVPlayerItem, AVPlayerItemStatus, AVPlayerItemVideoOutput, AVURLAsset};
    use objc2_core_media::CMTime;
    use objc2_core_video::{CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress};
    use objc2_foundation::{NSData, NSDictionary, NSNumber, NSObjectProtocol, NSString, NSURL};
    use std::{cell::{Cell, RefCell}, path::Path, sync::{atomic::{AtomicBool, Ordering}, Arc, LazyLock}};

    /// The bytes AVFoundation reads; for a slow conversion they are made on the first request, on the loader's own queue.
    type Media = LazyLock<Option<Arc<[u8]>>, Box<dyn FnOnce() -> Option<Arc<[u8]>> + Send>>;

    /// kCVPixelFormatType_32BGRA.
    const BGRA: i32 = 0x4247_5241;

    /// Longest slice handed to AVFoundation per call: a whole video is never copied twice at once.
    const CHUNK: usize = 1 << 20;

    define_class!(
        /// Answers AVFoundation's byte requests from memory, so the file never exists on disk.
        #[unsafe(super(NSObject))]
        #[ivars = Media]
        struct Loader;

        unsafe impl NSObjectProtocol for Loader {}

        unsafe impl AVAssetResourceLoaderDelegate for Loader {
            #[unsafe(method(resourceLoader:shouldWaitForLoadingOfRequestedResource:))]
            fn should_wait(&self, _loader: &AVAssetResourceLoader, request: &AVAssetResourceLoadingRequest) -> bool {
                unsafe {
                    if let Some(data) = LazyLock::force(self.ivars()).as_ref() {
                        if let Some(info) = request.contentInformationRequest() {
                            info.setContentType(Some(&NSString::from_str(container(data).1)));
                            info.setContentLength(data.len() as i64);
                            info.setByteRangeAccessSupported(true);
                        }
                        if let Some(req) = request.dataRequest() {
                            let range = byte_range(data.len(), req.requestedOffset(), req.requestedLength() as i64);
                            for chunk in data[range].chunks(CHUNK) {
                                req.respondWithData(&NSData::with_bytes(chunk));
                            }
                        }
                        request.finishLoading();
                    } else {
                        request.finishLoadingWithError(None);
                    }
                }
                true
            }
        }
    );

    impl Loader {
        fn new(media: Media) -> Retained<Self> {
            unsafe { msg_send![super(Self::alloc().set_ivars(media)), init] }
        }
    }

    pub(super) fn pictures(bytes: Arc<[u8]>, times: &[f64], side: usize) -> Vec<Frame> {
        use objc2_av_foundation::AVAssetImageGenerator;
        use objc2_core_foundation::CGSize;
        let ext = container(&bytes).0;
        unsafe {
            let Some(url) = NSURL::URLWithString(&NSString::from_str(&format!("gnobbi-memory://video/clip.{ext}"))) else { return Vec::new() };
            let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
            let loader = Loader::new(LazyLock::new(Box::new(move || Some(bytes))));
            // Its own queue: this thread blocks on the generator while the loader answers it.
            let queue = DispatchQueue::new("gnobbi.clip", None);
            asset.resourceLoader().setDelegate_queue(Some(ProtocolObject::from_ref(&*loader)), Some(&queue));
            let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
            generator.setAppliesPreferredTrackTransform(true);
            generator.setMaximumSize(CGSize::new(side as f64, side as f64));
            generator.setRequestedTimeToleranceBefore(CMTime::new(1, 20));
            generator.setRequestedTimeToleranceAfter(CMTime::new(1, 20));
            times.iter().filter_map(|t| {
                #[allow(deprecated)] // the async API needs a block and a runtime hop for each picture
                let image = generator.copyCGImageAtTime_actualTime_error(CMTime::new((t * 1000.) as i64, 1000), std::ptr::null_mut()).ok()?;
                crate::video_frame::picture_of(&image, side)
            }).collect()
        }
    }

    pub struct Av {
        player: Retained<AVPlayer>,
        item: Retained<AVPlayerItem>,
        /// `None` from `limit` until the video's size is known.
        output: RefCell<Option<Retained<AVPlayerItemVideoOutput>>>,
        /// Longest side of the pictures asked for; 0 is the file's own size.
        side: Cell<u32>,
        looping: Cell<bool>,
        /// The video output hands the pictures over as recorded, without the track's matrix.
        orientation: Orientation,
        /// The resource loader holds its delegate weakly.
        _loader: Option<Retained<Loader>>,
        /// Set when the player goes away, so a conversion still running gives up.
        stop: Arc<AtomicBool>,
        /// Set by the conversion that had to leave the sound out.
        silent: Arc<AtomicBool>,
        /// Set by the conversion that had to leave the pictures out.
        blind: Arc<AtomicBool>,
    }

    /// A video output handing over BGRA, scaled to `size` when given.
    fn video_output(size: Option<(i32, i32)>) -> Retained<AVPlayerItemVideoOutput> {
        let number = |n: i32| -> Retained<AnyObject> { Retained::into_super(Retained::into_super(NSNumber::new_i32(n))).into_super() };
        // kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey, kCVPixelBufferHeightKey.
        let (format, width, height) = (NSString::from_str("PixelFormatType"), NSString::from_str("Width"), NSString::from_str("Height"));
        let (mut keys, mut values) = (vec![&*format], vec![number(BGRA)]);
        if let Some((w, h)) = size {
            keys.extend([&*width, &*height]);
            values.extend([number(w), number(h)]);
        }
        let attributes = NSDictionary::from_retained_objects(&keys, &values);
        unsafe { AVPlayerItemVideoOutput::initWithPixelBufferAttributes(AVPlayerItemVideoOutput::alloc(), Some(&attributes)) }
    }

    fn seconds(t: CMTime) -> f64 {
        // flags bit 0 = valid; an indefinite or invalid time (length not known yet) is 0.
        if t.flags.0 & 1 == 0 || t.timescale <= 0 { 0. } else { t.value as f64 / f64::from(t.timescale) }
    }

    impl Av {
        pub fn open(path: &Path) -> Option<Self> {
            let mtm = MainThreadMarker::new()?;
            let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
            let how = std::fs::read(path).map(|file| orientation(&file)).unwrap_or_default();
            Some(Self::start(unsafe { AVPlayerItem::playerItemWithURL(&url, mtm) }, None, how, mtm))
        }

        pub fn open_memory(bytes: Arc<[u8]>) -> Option<Self> {
            let mtm = MainThreadMarker::new()?;
            let stop = Arc::new(AtomicBool::new(false));
            let silent = Arc::new(AtomicBool::new(false));
            let blind = Arc::new(AtomicBool::new(false));
            // VP8 and Vorbis are converted off the main thread and the player waits for it; anything else is ready now.
            let slow = crate::video_webm::is_slow(&bytes);
            let (ext, how, media): (_, _, Media) = if slow {
                let (stop, silent, blind) = (stop.clone(), silent.clone(), blind.clone());
                ("mp4", Orientation::default(), LazyLock::new(Box::new(move || {
                    let (bytes, left) = crate::video_webm::playable(bytes, &stop, true)?;
                    silent.store(left == Some(Left::Sound), Ordering::Relaxed);
                    blind.store(left == Some(Left::Picture), Ordering::Relaxed);
                    Some(bytes)
                })))
            } else {
                let (bytes, left) = crate::video_webm::playable(bytes, &stop, true)?;
                silent.store(left == Some(Left::Sound), Ordering::Relaxed);
                blind.store(left == Some(Left::Picture), Ordering::Relaxed);
                (container(&bytes).0, orientation(&bytes), LazyLock::new(Box::new(move || Some(bytes))))
            };
            unsafe {
                let url = NSURL::URLWithString(&NSString::from_str(&format!("gnobbi-memory://video/clip.{ext}")))?;
                let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
                let loader: Retained<Loader> = Loader::new(media);
                let own = slow.then(|| DispatchQueue::new("gnobbi.webm", None));
                let queue = own.as_deref().unwrap_or_else(|| DispatchQueue::main());
                asset.resourceLoader().setDelegate_queue(Some(ProtocolObject::from_ref(&*loader)), Some(queue));
                let mut player = Self::start(AVPlayerItem::playerItemWithAsset(&asset, mtm), Some(loader), how, mtm);
                (player.stop, player.silent, player.blind) = (stop, silent, blind);
                Some(player)
            }
        }

        fn start(item: Retained<AVPlayerItem>, loader: Option<Retained<Loader>>, orientation: Orientation, mtm: MainThreadMarker) -> Self {
            unsafe {
                let output = video_output(None);
                item.addOutput(&output);
                let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
                Self { player, item, output: RefCell::new(Some(output)), side: Cell::new(0), looping: Cell::new(false), orientation, _loader: loader, stop: Arc::default(), silent: Arc::default(), blind: Arc::default() }
            }
        }
        pub fn set_looping(&self, on: bool) {
            self.looping.set(on);
            // None keeps the clock running through the end, so the restart below is one seek, not pause + play.
            let action = if on { AVPlayerActionAtItemEnd::None } else { AVPlayerActionAtItemEnd::Pause };
            unsafe { self.player.setActionAtItemEnd(action) }
        }
        pub fn play(&self) { unsafe { self.player.play() } }
        pub fn pause(&self) { unsafe { self.player.pause() } }
        pub fn playing(&self) -> bool { unsafe { self.player.rate() != 0. } }
        pub fn failed(&self) -> bool { unsafe { self.item.status() == AVPlayerItemStatus::Failed } }
        pub fn duration(&self) -> f64 { seconds(unsafe { self.item.duration() }) }
        pub fn position(&self) -> f64 { seconds(unsafe { self.item.currentTime() }) }
        pub fn seek(&self, to: f64) { unsafe { self.player.seekToTime(CMTime::new((to.max(0.) * 1000.) as i64, 1000)) } }
        pub fn mute(&self, muted: bool) { unsafe { self.player.setMuted(muted) } }
        pub fn muted(&self) -> bool { unsafe { self.player.isMuted() } }
        pub fn volume(&self, percent: u8) { unsafe { self.player.setVolume(f32::from(percent) / 100.) } }
        pub fn silent(&self) -> bool { self.silent.load(Ordering::Relaxed) }
        pub fn blind(&self) -> bool { self.blind.load(Ordering::Relaxed) }
        pub fn player_object(&self) -> Retained<AnyObject> { Retained::into_super(self.player.clone()).into_super() }
        pub fn limit(&self, side: u32) {
            self.side.set(side);
            if let Some(output) = self.output.take() { unsafe { self.item.removeOutput(&output) } }
        }
        /// The output to read, made here after `limit`: the size asked for keeps the video's shape, known once it is ready.
        fn output(&self) -> Option<Retained<AVPlayerItemVideoOutput>> {
            if let Some(output) = self.output.borrow().as_ref() { return Some(output.clone()); }
            // The shape as shown; the buffers come as recorded, so a quarter turn swaps the sides.
            let shown = unsafe { self.item.presentationSize() };
            let (mut w, mut h) = (shown.width, shown.height);
            if w < 1. || h < 1. { return None; }
            if matches!(self.orientation.turn, 90 | 270) { std::mem::swap(&mut w, &mut h); }
            let scale = f64::from(self.side.get()) / w.max(h);
            let size = (scale < 1.).then(|| (((w * scale).round() as i32).max(1), ((h * scale).round() as i32).max(1)));
            let output = video_output(size);
            unsafe { self.item.addOutput(&output) };
            *self.output.borrow_mut() = Some(output.clone());
            Some(output)
        }
        pub fn frame(&self) -> Option<Frame> {
            // The poster of the last frame stays up until the first frame of the next lap arrives: no flash.
            let length = self.duration();
            if self.looping.get() && length > 0. && self.position() >= length - 0.05 { self.seek(0.); }
            unsafe {
                let output = self.output()?;
                let now = self.item.currentTime();
                if !output.hasNewPixelBufferForItemTime(now) { return None; }
                let buffer = output.copyPixelBufferForItemTime_itemTimeForDisplay(now, std::ptr::null_mut())?;
                if CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly) != 0 { return None; }
                let (width, height, stride) = (CVPixelBufferGetWidth(&buffer), CVPixelBufferGetHeight(&buffer), CVPixelBufferGetBytesPerRow(&buffer));
                let base = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
                let mut frame = None;
                if !base.is_null() && width > 0 && height > 0 && stride >= width * 4 {
                    let rows: Vec<&[u8]> = (0..height).map(|row| std::slice::from_raw_parts(base.add(row * stride), width * 4)).collect();
                    frame = rgba(&rows, Rect { x: 0, y: 0, w: width, h: height }, self.orientation);
                }
                CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly);
                frame
            }
        }
    }

    impl Drop for Av {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            unsafe {
                self.player.pause();
                if let Some(output) = self.output.take() { self.item.removeOutput(&output); }
                self.player.replaceCurrentItemWithPlayerItem(None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_by_brand() {
        let mut mov = vec![0u8; 12];
        mov[8..12].copy_from_slice(b"qt  ");
        assert_eq!(container(&mov), ("mov", "com.apple.quicktime-movie"));
        assert_eq!(container(b"\0\0\0\x18ftypmp42"), ("mp4", "public.mpeg-4"));
        assert_eq!(container(b""), ("mp4", "public.mpeg-4"));
    }

    #[test]
    fn requests_are_cut_to_the_file() {
        assert_eq!(byte_range(100, 0, 100), 0..100);
        assert_eq!(byte_range(100, 10, 20), 10..30);
        assert_eq!(byte_range(100, 90, 1 << 40), 90..100);
        assert_eq!(byte_range(100, 500, 10), 100..100);
        assert_eq!(byte_range(100, -5, -1), 0..0);
        assert_eq!(byte_range(100, 10, i64::MAX), 10..100);
    }
}
