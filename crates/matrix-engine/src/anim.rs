//! Animated GIF, WebP and APNG: every frame as straight RGBA with its delay, inside hard limits.
//! Over a limit (or not animated) there is no animation and the caller keeps the first frame it already has.

/// Most frames kept; more and the picture stays still.
pub const MAX_FRAMES: usize = 200;
/// Longest side of a frame, in pixels.
pub const MAX_SIDE: u32 = 512;
/// What a wider source is shrunk to: 200 frames of 16:9 stay within [`MAX_BYTES`].
const SHRUNK_SIDE: u32 = 360;
/// Longest side accepted from a picture another client sent; over [`MAX_SIDE`] the frames are shrunk.
pub const MAX_SOURCE_SIDE: u32 = 4 * MAX_SIDE;
/// All decoded frames together (they live in memory as RGBA).
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
/// Shortest delay played: browsers do the same with the 0-10 ms files that are common in the wild.
pub const MIN_DELAY_MS: u32 = 20;

pub struct Frames {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<Vec<u8>>,
    pub delays_ms: Vec<u32>,
    /// The frames were scaled down while decoding (`width`/`height` are the scaled ones).
    pub scaled: bool,
}

impl Frames {
    pub fn bytes(&self) -> usize {
        self.rgba.iter().map(Vec::len).sum()
    }
}

/// The frame shown `elapsed_ms` after the start of the loop, and the milliseconds left before the next one.
pub fn frame_at(delays_ms: &[u32], elapsed_ms: u64) -> (usize, u32) {
    let total: u64 = delays_ms.iter().map(|d| u64::from(*d)).sum();
    if total == 0 {
        return (0, u32::MAX);
    }
    let mut left = elapsed_ms % total;
    for (i, d) in delays_ms.iter().enumerate() {
        if left < u64::from(*d) {
            return (i, (u64::from(*d) - left) as u32);
        }
        left -= u64::from(*d);
    }
    (0, delays_ms[0])
}

/// Why a file gives no animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnim {
    NotAnimated,
    /// Over the frame, side or memory limit.
    OverLimit,
    Broken,
}

/// All frames of an animated GIF, WebP or APNG; `None` when it is not animated, is over a limit or is broken.
/// Sources wider than [`MAX_SIDE`] (up to [`MAX_SOURCE_SIDE`]) are shrunk while decoding, further if the frames do not fit [`MAX_BYTES`].
#[cfg(feature = "sdk")]
pub fn decode(data: &[u8]) -> Option<Frames> {
    if crate::clip::is_clip(data) {
        return crate::clip::frames(data);
    }
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?.into_dimensions().ok()?;
    let fit = if w.max(h) > MAX_SIDE { SHRUNK_SIDE } else { MAX_SIDE };
    probe(data, MAX_SOURCE_SIDE, Some(fit), false).ok()
}

/// Like [`decode`] but accepts frames up to `max_side` and shrinks each one, as soon as it is decoded, to fit `fit` px
/// (aspect kept, never enlarged). The frame count and memory limits count the shrunk frames. Tells why it gave up.
#[cfg(feature = "sdk")]
pub fn decode_up_to(data: &[u8], max_side: u32, fit: u32) -> Result<Frames, NoAnim> {
    probe(data, max_side, Some(fit), true)
}

/// `tell_why`: decode up to two full frames to tell a big still from a big animation (only the sticker path needs it);
/// without it, frames over [`MAX_BYTES`] are decoded once more, smaller. `fit`: `None` is that second pass.
#[cfg(feature = "sdk")]
fn probe(data: &[u8], max_side: u32, fit: Option<u32>, tell_why: bool) -> Result<Frames, NoAnim> {
    use image::{AnimationDecoder, ImageDecoder, ImageFormat, codecs};
    let cursor = std::io::Cursor::new(data);
    let broken = |_| NoAnim::Broken;
    let (dims, frames) = match image::guess_format(data).map_err(broken)? {
        ImageFormat::Gif => {
            let d = codecs::gif::GifDecoder::new(cursor).map_err(broken)?;
            (d.dimensions(), d.into_frames())
        }
        ImageFormat::WebP => {
            let d = codecs::webp::WebPDecoder::new(cursor).map_err(broken)?;
            if !d.has_animation() {
                return Err(NoAnim::NotAnimated);
            }
            (d.dimensions(), d.into_frames())
        }
        ImageFormat::Png => {
            let d = codecs::png::PngDecoder::new(cursor).map_err(broken)?;
            if !d.is_apng().map_err(broken)? {
                return Err(NoAnim::NotAnimated);
            }
            (d.dimensions(), d.apng().map_err(broken)?.into_frames())
        }
        _ => return Err(NoAnim::NotAnimated),
    };
    let (width, height) = dims;
    if width == 0 || height == 0 {
        return Err(NoAnim::Broken);
    }
    // The app's default log filter only lets this target through.
    let over = |frames: usize| {
        tracing::warn!(target: "matrix_engine::room_sync", frames, width, height, "animation over a limit: shown still");
        NoAnim::OverLimit
    };
    // One frame over the memory limit is refused before any frame is decoded.
    if width as usize * height as usize * 4 > MAX_BYTES {
        return Err(over(0));
    }
    // A single big picture is not an animation: only a second frame makes the side limit a real over-limit.
    let mut frames = frames;
    if width > max_side || height > max_side {
        let two = !tell_why || (frames.next().is_some() && frames.next().is_some());
        return Err(if two { over(0) } else { NoAnim::NotAnimated });
    }
    let scale = match fit {
        Some(fit) => f64::from(fit) / f64::from(width.max(height)),
        // The area that lets MAX_FRAMES frames fit: this pass cannot run out of memory.
        None => (MAX_BYTES as f64 / (4 * MAX_FRAMES) as f64 / (f64::from(width) * f64::from(height))).sqrt(),
    }
    .min(1.0);
    // The second pass rounds down, or the area could end up just over.
    let side = |n: u32| {
        let px = f64::from(n) * scale;
        (if fit.is_some() { px.round() } else { px.floor() } as u32).clamp(1, n)
    };
    let (w, h) = (side(width), side(height));
    let scaled = (w, h) != (width, height);
    let (mut rgba, mut delays_ms, mut bytes) = (Vec::new(), Vec::new(), 0usize);
    for frame in frames {
        let frame = frame.map_err(broken)?;
        let (n, d) = frame.delay().numer_denom_ms();
        let mut buffer = frame.into_buffer();
        if buffer.dimensions() != (width, height) {
            return Err(NoAnim::Broken);
        }
        if scaled {
            // Box filter: Lanczos over 150 frames outlasts the download deadline on a slow build.
            buffer = image::imageops::thumbnail(&buffer, w, h);
        }
        bytes += buffer.as_raw().len();
        // Stops while decoding: a hostile file never gets to fill memory.
        if bytes > MAX_BYTES && rgba.len() < MAX_FRAMES && fit.is_some() && !tell_why {
            drop(rgba); // never two sets of frames in memory
            return probe(data, max_side, None, tell_why);
        }
        if rgba.len() >= MAX_FRAMES || bytes > MAX_BYTES {
            return Err(over(rgba.len()));
        }
        delays_ms.push((n / d.max(1)).max(MIN_DELAY_MS));
        rgba.push(buffer.into_raw());
    }
    if rgba.len() > 1 { Ok(Frames { width: w, height: h, rgba, delays_ms, scaled }) } else { Err(NoAnim::NotAnimated) }
}

#[cfg(all(test, feature = "sdk"))]
mod tests {
    use super::*;

    fn gif(delays: &[u32]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
            for (i, ms) in delays.iter().enumerate() {
                let colour = image::Rgba([(i * 80) as u8, 255 - (i * 80) as u8, 0, 255]);
                let frame = image::Frame::from_parts(image::RgbaImage::from_pixel(4, 3, colour), 0, 0, image::Delay::from_numer_denom_ms(*ms, 1));
                encoder.encode_frame(frame).unwrap();
            }
        }
        out
    }

    #[test]
    fn three_frames_keep_their_delays() {
        let f = decode(&gif(&[30, 50, 100])).unwrap();
        assert_eq!((f.width, f.height, f.rgba.len()), (4, 3, 3));
        assert_eq!(f.delays_ms, [30, 50, 100]);
        assert_ne!(f.rgba[0], f.rgba[1]);
    }

    #[test]
    fn too_many_frames_means_no_animation() {
        assert!(decode(&gif(&vec![40; MAX_FRAMES])).is_some());
        assert!(decode(&gif(&vec![40; MAX_FRAMES + 1])).is_none());
        assert!(decode(&gif(&[40])).is_none());
    }

    #[test]
    fn real_size_gif_150_frames_animates() {
        let (w, h) = (400u32, 225u32);
        let mut out = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 30);
            for i in 0..150u32 {
                let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x + i * 3) as u8, (y + i) as u8, (x ^ y) as u8, 255]));
                encoder.encode_frame(image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(40, 1))).unwrap();
            }
        }
        let f = decode(&out).expect("150 frames at 400x225 must animate");
        assert_eq!((f.rgba.len(), f.width, f.height), (150, w, h));
        assert!(f.bytes() <= MAX_BYTES);
    }

    fn sized_gif(w: u32, h: u32, n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 30);
            for i in 0..n {
                let img = image::RgbaImage::from_pixel(w, h, image::Rgba([(i % 2) as u8 * 255, 0, 0, 255]));
                encoder.encode_frame(image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(40, 1))).unwrap();
            }
        }
        out
    }

    /// Pictures from other clients are not shrunk before sending: wider than the frame side they still play, shrunk here.
    #[test]
    fn wide_gif_from_another_client_is_shrunk_and_animates() {
        let f = decode(&sized_gif(640, 360, 150)).expect("640x360x150 must animate");
        assert_eq!((f.rgba.len(), f.width, f.height, f.scaled), (150, 360, 203, true));
        assert!(f.bytes() <= MAX_BYTES);
    }

    /// Over the memory limit at the usual size: shrunk further, down to what 200 frames need, never left still.
    #[test]
    fn gifs_over_the_memory_limit_are_shrunk_until_they_fit() {
        for (w, h, n) in [(480, 480, 100), (498, 280, 150), (498, 280, MAX_FRAMES), (640, 640, MAX_FRAMES)] {
            let f = decode(&sized_gif(w, h, n)).unwrap_or_else(|| panic!("{w}x{h}x{n} must animate"));
            assert_eq!((f.rgba.len(), f.scaled), (n, true), "{w}x{h}x{n}");
            assert!(f.width < w && f.height < h && f.bytes() <= MAX_BYTES, "{w}x{h}x{n}: {}x{} {}B", f.width, f.height, f.bytes());
        }
    }

    #[test]
    fn shrunk_gifs_keep_the_frame_and_side_limits() {
        assert!(decode(&sized_gif(640, 640, MAX_FRAMES + 1)).is_none());
        assert!(decode(&sized_gif(640, 360, MAX_FRAMES + 1)).is_none());
        assert!(decode(&sized_gif(MAX_SOURCE_SIDE + 1, 8, 2)).is_none());
    }

    #[test]
    fn current_frame_follows_the_clock() {
        let d = [30, 50, 100];
        assert_eq!(frame_at(&d, 0), (0, 30));
        assert_eq!(frame_at(&d, 29), (0, 1));
        assert_eq!(frame_at(&d, 30), (1, 50));
        assert_eq!(frame_at(&d, 80), (2, 100));
        assert_eq!(frame_at(&d, 180 + 40), (1, 40));
        assert_eq!(frame_at(&[], 5).0, 0);
    }

    // Guard: a GIF with loop count 1 (NETSCAPE) still repeats forever while visible.
    #[test]
    fn finite_loop_count_still_repeats_forever() {
        let mut out = Vec::new();
        {
            let mut e = image::codecs::gif::GifEncoder::new(&mut out);
            e.set_repeat(image::codecs::gif::Repeat::Finite(1)).unwrap();
            for i in 0..3u8 {
                e.encode_frame(image::Frame::from_parts(image::RgbaImage::from_pixel(4, 3, image::Rgba([i * 80, 0, 0, 255])), 0, 0, image::Delay::from_numer_denom_ms(40, 1))).unwrap();
            }
        }
        let f = decode(&out).unwrap();
        assert!(out.windows(11).any(|w| w == b"NETSCAPE2.0"));
        let total: u64 = f.delays_ms.iter().map(|d| u64::from(*d)).sum();
        assert_eq!(frame_at(&f.delays_ms, 50 * total + 45).0, 1);
    }
}
