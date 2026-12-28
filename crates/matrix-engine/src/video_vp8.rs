//! VP8 on Apple, which has no system decoder: the libvpx inside libwebrtc decodes (csrc/vp8.c) and VideoToolbox encodes
//! the pictures again as H.264, so that the player, seek, mute and the system controller are the ones of any MP4.
//! An alpha channel (a second VP8 stream beside each picture) is not read: the pictures are shown opaque.
//! The file comes from a stranger: sizes are read from the bitstream and checked before the decoder sees them.

use crate::video_play::Frame;
use std::{
    ffi::{c_int, c_uint, c_void},
    sync::{atomic::{AtomicBool, Ordering}, Mutex},
};

/// Pictures times their pixels that one clip may ask to decode: two minutes of 1080p30, a quarter of an hour of 452x654.
const MAX_WORK: u64 = 1920 * 1080 * 30 * 120;

unsafe extern "C" {
    fn gnobbi_vp8_open() -> *mut c_void;
    fn gnobbi_vp8_close(codec: *mut c_void);
    fn gnobbi_vp8_decode(codec: *mut c_void, data: *const u8, size: c_uint, planes: *mut *const u8, strides: *mut c_int, width: *mut c_uint, height: *mut c_uint) -> c_int;
}

/// The size a keyframe declares; `None` for the pictures between keyframes, an error for a damaged header.
fn keyframe_size(data: &[u8]) -> Result<Option<(u32, u32)>, &'static str> {
    match data {
        [first, ..] if first & 1 == 1 => Ok(None),
        [_, _, _, 0x9d, 0x01, 0x2a, w0, w1, h0, h1, ..] => Ok(Some((u32::from(u16::from_le_bytes([*w0, *w1]) & 0x3fff), u32::from(u16::from_le_bytes([*h0, *h1]) & 0x3fff)))),
        _ => Err("damaged video frame"),
    }
}

/// An I420 picture borrowed from the decoder.
pub(crate) struct Picture<'a> {
    pub width: usize,
    pub height: usize,
    planes: [&'a [u8]; 3],
    strides: [usize; 3],
}

impl Picture<'_> {
    fn row(&self, plane: usize, y: usize, len: usize) -> &[u8] {
        &self.planes[plane][y * self.strides[plane]..][..len]
    }

    /// BT.601, video range: what VP8 carries.
    fn rgba(&self) -> Frame {
        let (width, height) = (self.width, self.height);
        let mut rgba = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            let (luma, u, v) = (self.row(0, y, width), self.row(1, y / 2, width.div_ceil(2)), self.row(2, y / 2, width.div_ceil(2)));
            for x in 0..width {
                let (c, d, e) = ((i32::from(luma[x]) - 16) * 298 + 128, i32::from(u[x / 2]) - 128, i32::from(v[x / 2]) - 128);
                let byte = |n: i32| (n >> 8).clamp(0, 255) as u8;
                rgba.extend_from_slice(&[byte(c + 409 * e), byte(c - 100 * d - 208 * e), byte(c + 516 * d), 255]);
            }
        }
        Frame { width, height, rgba }
    }
}

struct Decoder {
    codec: *mut c_void,
    size: Option<(u32, u32)>,
    work: u64,
}

impl Decoder {
    fn new() -> Result<Self, &'static str> {
        let codec = unsafe { gnobbi_vp8_open() };
        if codec.is_null() {
            return Err("no VP8 decoder");
        }
        Ok(Self { codec, size: None, work: 0 })
    }

    /// The picture of one packet; `None` for a packet that shows nothing.
    fn decode(&mut self, data: &[u8]) -> Result<Option<Picture<'_>>, &'static str> {
        if let Some((w, h)) = keyframe_size(data)? {
            let (side, pixels) = (crate::video_webm::MAX_SIDE, crate::video_webm::MAX_PIXELS);
            if w == 0 || h == 0 || u64::from(w) > side || u64::from(h) > side || u64::from(w) * u64::from(h) > pixels {
                return Err("picture too large");
            }
            // shortcut: a clip that changes size half way (some call recordings) is refused; a new encoder per size if one shows up.
            if self.size.is_some_and(|size| size != (w, h)) {
                return Err("picture size changes");
            }
            self.size = Some((w, h));
        }
        let Some((w, h)) = self.size else { return Err("damaged video frame") };
        self.work += u64::from(w) * u64::from(h);
        if self.work > MAX_WORK {
            return Err("video too long");
        }
        let length = c_uint::try_from(data.len()).map_err(|_| "damaged video frame")?;
        let (mut planes, mut strides) = ([std::ptr::null(); 3], [0; 3]);
        let (mut width, mut height) = (0, 0);
        // SAFETY: the codec is open, `data` is `length` bytes and the outputs have the three entries the shim writes.
        match unsafe { gnobbi_vp8_decode(self.codec, data.as_ptr(), length, planes.as_mut_ptr(), strides.as_mut_ptr(), &mut width, &mut height) } {
            0 => return Ok(None),
            1 if (width, height) == (w, h) && planes.iter().all(|p| !p.is_null()) && strides.iter().all(|s| *s > 0) => {}
            _ => return Err("damaged video frame"),
        }
        let (width, height) = (width as usize, height as usize);
        let strides = strides.map(|s| s as usize);
        let plane = |i: usize, w: usize, h: usize| unsafe { std::slice::from_raw_parts(planes[i], (h - 1) * strides[i] + w) };
        let planes = [plane(0, width, height), plane(1, width.div_ceil(2), height.div_ceil(2)), plane(2, width.div_ceil(2), height.div_ceil(2))];
        Ok(Some(Picture { width, height, planes, strides }))
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { gnobbi_vp8_close(self.codec) }
    }
}

/// The pictures on screen at these times (nanoseconds from the first packet), for the poster.
pub(crate) fn pictures<'a>(packets: impl Iterator<Item = (u64, &'a [u8])>, times: &[u64]) -> Vec<Frame> {
    let (Ok(mut decoder), mut times, mut frames, mut start) = (Decoder::new(), times.iter().peekable(), Vec::new(), None) else { return Vec::new() };
    for (at, data) in packets {
        let start = *start.get_or_insert(at);
        let Some(&&time) = times.peek() else { break };
        let Ok(picture) = decoder.decode(data) else { break };
        if let Some(picture) = picture.filter(|_| at.saturating_sub(start) >= time) {
            frames.push(picture.rgba());
            times.next();
        }
    }
    frames
}

/// One H.264 picture: (its place among the packets given, keyframe, length-prefixed NAL units).
pub(crate) struct Encoded {
    pub source: usize,
    pub key: bool,
    pub data: Vec<u8>,
}

pub(crate) struct H264 {
    pub width: u16,
    pub height: u16,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    pub pictures: Vec<Encoded>,
}

/// The VP8 packets as H.264, without reordering. `stop` gives up (the player was closed), `budget` bounds the result.
pub(crate) fn to_h264<'a>(packets: impl Iterator<Item = (u64, &'a [u8])>, budget: usize, stop: &AtomicBool) -> Result<H264, &'static str> {
    let mut decoder = Decoder::new()?;
    let mut encoder: Option<vt::Encoder> = None;
    for (source, (at, data)) in packets.enumerate() {
        if stop.load(Ordering::Relaxed) {
            return Err("closed");
        }
        let Some(picture) = decoder.decode(data)? else { continue };
        let encoder = match &mut encoder {
            Some(encoder) => encoder,
            none => none.insert(vt::Encoder::new(picture.width, picture.height)?),
        };
        encoder.encode(source, at, &picture)?;
        if encoder.output().bytes > budget {
            return Err("video too long");
        }
    }
    encoder.ok_or("no pictures")?.finish()
}

mod vt {
    use super::*;
    use objc2_core_media::CMTime;

    type Ref = *const c_void;

    #[link(name = "VideoToolbox", kind = "framework")]
    unsafe extern "C" {
        fn VTCompressionSessionCreate(allocator: Ref, width: i32, height: i32, codec: u32, specification: Ref, attributes: Ref, data_allocator: Ref, callback: extern "C" fn(*mut c_void, *mut c_void, i32, u32, Ref), context: *mut c_void, out: *mut Ref) -> i32;
        fn VTCompressionSessionEncodeFrame(session: Ref, image: Ref, at: CMTime, duration: CMTime, properties: Ref, frame: *mut c_void, info: *mut u32) -> i32;
        fn VTCompressionSessionCompleteFrames(session: Ref, until: CMTime) -> i32;
        fn VTCompressionSessionInvalidate(session: Ref);
        fn VTSessionSetProperty(session: Ref, key: Ref, value: Ref) -> i32;
        static kVTCompressionPropertyKey_AllowFrameReordering: Ref;
        static kVTCompressionPropertyKey_AverageBitRate: Ref;
        static kVTCompressionPropertyKey_ColorPrimaries: Ref;
        static kVTCompressionPropertyKey_TransferFunction: Ref;
        static kVTCompressionPropertyKey_YCbCrMatrix: Ref;
    }
    #[link(name = "CoreVideo", kind = "framework")]
    unsafe extern "C" {
        fn CVPixelBufferCreate(allocator: Ref, width: usize, height: usize, format: u32, attributes: Ref, out: *mut Ref) -> i32;
        fn CVPixelBufferLockBaseAddress(buffer: Ref, flags: u64) -> i32;
        fn CVPixelBufferUnlockBaseAddress(buffer: Ref, flags: u64) -> i32;
        fn CVPixelBufferGetBaseAddressOfPlane(buffer: Ref, plane: usize) -> *mut u8;
        fn CVPixelBufferGetBytesPerRowOfPlane(buffer: Ref, plane: usize) -> usize;
        static kCVImageBufferColorPrimaries_SMPTE_C: Ref;
        static kCVImageBufferTransferFunction_ITU_R_709_2: Ref;
        static kCVImageBufferYCbCrMatrix_ITU_R_601_4: Ref;
    }
    #[link(name = "CoreMedia", kind = "framework")]
    unsafe extern "C" {
        fn CMSampleBufferGetDataBuffer(sample: Ref) -> Ref;
        fn CMSampleBufferGetFormatDescription(sample: Ref) -> Ref;
        fn CMBlockBufferGetDataLength(block: Ref) -> usize;
        fn CMBlockBufferCopyDataBytes(block: Ref, offset: usize, length: usize, to: *mut u8) -> i32;
        fn CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format: Ref, index: usize, set: *mut *const u8, size: *mut usize, count: *mut usize, nal_length: *mut c_int) -> i32;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanFalse: Ref;
        fn CFNumberCreate(allocator: Ref, kind: isize, value: *const c_void) -> Ref;
        fn CFRelease(object: Ref);
    }

    /// kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange.
    const NV12: u32 = u32::from_be_bytes(*b"420v");

    #[derive(Default)]
    pub(super) struct Output {
        sps: Vec<u8>,
        pps: Vec<u8>,
        pictures: Vec<Encoded>,
        pub bytes: usize,
        failed: bool,
    }

    /// Called by VideoToolbox on its own thread, one picture at a time and in order.
    extern "C" fn encoded(context: *mut c_void, frame: *mut c_void, status: i32, _info: u32, sample: Ref) {
        // SAFETY: `context` is the session's `Mutex<Output>`, alive until the session is invalidated.
        let output = unsafe { &*context.cast::<Mutex<Output>>() };
        let mut output = output.lock().unwrap_or_else(|e| e.into_inner());
        if status != 0 || sample.is_null() {
            output.failed = true;
            return;
        }
        // SAFETY: a successful callback hands a valid H.264 sample buffer for the length of the call.
        unsafe {
            if output.sps.is_empty() {
                let format = CMSampleBufferGetFormatDescription(sample);
                let set = |index| {
                    let (mut at, mut size) = (std::ptr::null(), 0);
                    let ok = !format.is_null() && CMVideoFormatDescriptionGetH264ParameterSetAtIndex(format, index, &mut at, &mut size, std::ptr::null_mut(), std::ptr::null_mut()) == 0;
                    if ok && !at.is_null() { std::slice::from_raw_parts(at, size).to_vec() } else { Vec::new() }
                };
                output.sps = set(0);
                output.pps = set(1);
            }
            let block = CMSampleBufferGetDataBuffer(sample);
            let length = if block.is_null() { 0 } else { CMBlockBufferGetDataLength(block) };
            let mut data = vec![0; length];
            if length == 0 || CMBlockBufferCopyDataBytes(block, 0, length, data.as_mut_ptr()) != 0 {
                output.failed = true;
                return;
            }
            output.bytes += length;
            // A keyframe holds an IDR slice (NAL type 5); each unit is preceded by its length in 4 bytes.
            let (mut at, mut key) = (0, false);
            while let Some(&[a, b, c, d, kind]) = data.get(at..at + 5) {
                key |= kind & 31 == 5;
                at += 4 + u32::from_be_bytes([a, b, c, d]) as usize;
            }
            output.pictures.push(Encoded { source: frame as usize, key, data });
        }
    }

    pub(super) struct Encoder {
        session: Ref,
        output: Box<Mutex<Output>>,
        width: usize,
        height: usize,
        sent: usize,
    }

    impl Encoder {
        pub(super) fn new(width: usize, height: usize) -> Result<Self, &'static str> {
            // 4:2:0 wants even sides: an odd picture loses its last column or row.
            let (width, height) = (width & !1, height & !1);
            if width < 16 || height < 16 {
                return Err("picture too small");
            }
            let output = Box::<Mutex<Output>>::default();
            let mut session = std::ptr::null();
            let context = std::ptr::from_ref(&*output).cast_mut().cast();
            // SAFETY: sides are checked above and `context` outlives the session (see `Drop`).
            let status = unsafe {
                VTCompressionSessionCreate(std::ptr::null(), width as i32, height as i32, u32::from_be_bytes(*b"avc1"), std::ptr::null(), std::ptr::null(), std::ptr::null(), encoded, context, &mut session)
            };
            if status != 0 || session.is_null() {
                return Err("cannot encode the video");
            }
            let encoder = Self { session, output, width, height, sent: 0 };
            // 8 bits per pixel and second: about 2.4 Mbit/s for a 452x654 clip.
            let rate = (width * height * 8) as i64;
            unsafe {
                let number = CFNumberCreate(std::ptr::null(), 4 /* SInt64 */, std::ptr::from_ref(&rate).cast());
                VTSessionSetProperty(session, kVTCompressionPropertyKey_AverageBitRate, number);
                CFRelease(number);
                VTSessionSetProperty(session, kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_SMPTE_C);
                VTSessionSetProperty(session, kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2);
                VTSessionSetProperty(session, kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_601_4);
                if VTSessionSetProperty(session, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse) != 0 {
                    return Err("cannot encode the video");
                }
            }
            Ok(encoder)
        }

        pub(super) fn output(&self) -> std::sync::MutexGuard<'_, Output> {
            self.output.lock().unwrap_or_else(|e| e.into_inner())
        }

        pub(super) fn encode(&mut self, source: usize, at: u64, picture: &Picture) -> Result<(), &'static str> {
            let (width, height) = (self.width, self.height);
            if picture.width & !1 != width || picture.height & !1 != height {
                return Err("picture size changes");
            }
            let mut buffer = std::ptr::null();
            // SAFETY: the planes of the new buffer hold `width` x `height` luma and half as many rows of interleaved chroma.
            unsafe {
                if CVPixelBufferCreate(std::ptr::null(), width, height, NV12, std::ptr::null(), &mut buffer) != 0 || buffer.is_null() {
                    return Err("cannot encode the video");
                }
                let mut status = CVPixelBufferLockBaseAddress(buffer, 0);
                if status == 0 {
                    let (luma, chroma) = (CVPixelBufferGetBaseAddressOfPlane(buffer, 0), CVPixelBufferGetBaseAddressOfPlane(buffer, 1));
                    let (luma_row, chroma_row) = (CVPixelBufferGetBytesPerRowOfPlane(buffer, 0), CVPixelBufferGetBytesPerRowOfPlane(buffer, 1));
                    for y in 0..height {
                        std::ptr::copy_nonoverlapping(picture.row(0, y, width).as_ptr(), luma.add(y * luma_row), width);
                    }
                    for y in 0..height / 2 {
                        let (u, v) = (picture.row(1, y, width / 2), picture.row(2, y, width / 2));
                        let row = std::slice::from_raw_parts_mut(chroma.add(y * chroma_row), width);
                        for (pair, (u, v)) in row.chunks_exact_mut(2).zip(u.iter().zip(v)) {
                            pair.copy_from_slice(&[*u, *v]);
                        }
                    }
                    CVPixelBufferUnlockBaseAddress(buffer, 0);
                    let time = CMTime::new((at / 1000) as i64, 1_000_000);
                    let unknown = CMTime { value: 0, timescale: 0, flags: objc2_core_media::CMTimeFlags(0), epoch: 0 };
                    status = VTCompressionSessionEncodeFrame(self.session, buffer, time, unknown, std::ptr::null(), source as *mut c_void, std::ptr::null_mut());
                }
                CFRelease(buffer);
                if status != 0 {
                    return Err("cannot encode the video");
                }
            }
            self.sent += 1;
            Ok(())
        }

        pub(super) fn finish(self) -> Result<H264, &'static str> {
            let all = CMTime { value: 0, timescale: 0, flags: objc2_core_media::CMTimeFlags(0), epoch: 0 };
            // SAFETY: the session is live.
            let status = unsafe { VTCompressionSessionCompleteFrames(self.session, all) };
            let mut output = std::mem::take(&mut *self.output());
            if status != 0 || output.failed || output.pictures.len() != self.sent || output.sps.is_empty() || output.pps.is_empty() {
                return Err("cannot encode the video");
            }
            Ok(H264 { width: self.width as u16, height: self.height as u16, sps: std::mem::take(&mut output.sps), pps: std::mem::take(&mut output.pps), pictures: std::mem::take(&mut output.pictures) })
        }
    }

    impl Drop for Encoder {
        fn drop(&mut self) {
            // SAFETY: after Invalidate returns no callback runs, so `output` may be freed.
            unsafe {
                VTCompressionSessionInvalidate(self.session);
                CFRelease(self.session);
            }
        }
    }
}
