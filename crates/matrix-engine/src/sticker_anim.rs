//! New animated sticker: decides what to upload for a file the user picked or pasted.
//! Static files return [`StickerPrep::Static`] and keep the editor/PNG path untouched.

use crate::anim::{self, NoAnim};

/// Animated files within these limits are uploaded as they are. 512 px is the sticker side the editor
/// already uses; 1 MiB is the sticker size limit (`stickers::MAX_BYTES`).
pub const KEEP_MAX_SIDE: u32 = anim::MAX_SIDE;
pub const KEEP_MAX_BYTES: usize = crate::stickers::MAX_BYTES;
/// Crop and «fill the square» are NOT applied to animations (only fit-in-square): the UI hides them.
pub const TOO_LARGE: &str = "Animation too large: saved as a still image";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnimatedSticker {
    pub bytes: Vec<u8>,
    /// `image/gif`, `image/webp` or `image/png` (APNG; older clients still show its first frame).
    pub mimetype: &'static str,
    pub width: u32,
    pub height: u32,
    /// `true` when the frames were scaled down and re-encoded as GIF; `false` for the original bytes.
    pub reencoded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StickerPrep {
    /// Not animated (or animation unusable): the UI keeps the editor → PNG path.
    /// `warning` is a one-line English reason (a catalog key for the UI) when an animation was lost.
    Static { warning: Option<&'static str> },
    /// Upload this payload as is; skip the editor.
    Animated(AnimatedSticker),
}

/// Never returns an `Animated` bigger than [`KEEP_MAX_BYTES`] or with a side over [`KEEP_MAX_SIDE`].
pub fn prepare(data: &[u8]) -> StickerPrep {
    // Decodes up to 4x the sticker side, shrinking each frame on the spot: a big GIF keeps its animation.
    let frames = match anim::decode_up_to(data, anim::MAX_SIDE * 4, KEEP_MAX_SIDE) {
        Ok(f) => f,
        Err(NoAnim::NotAnimated | NoAnim::Broken) => return StickerPrep::Static { warning: None },
        Err(NoAnim::OverLimit) => return StickerPrep::Static { warning: Some(TOO_LARGE) },
    };
    if !frames.scaled && data.len() <= KEEP_MAX_BYTES {
        let mimetype = match image::guess_format(data) {
            Ok(image::ImageFormat::Gif) => "image/gif",
            Ok(image::ImageFormat::WebP) => "image/webp",
            _ => "image/png",
        };
        return StickerPrep::Animated(AnimatedSticker { bytes: data.to_vec(), mimetype, width: frames.width, height: frames.height, reencoded: false });
    }
    reencode(&frames).map_or(StickerPrep::Static { warning: Some(TOO_LARGE) }, StickerPrep::Animated)
}

/// Frames re-encoded as an endless GIF with the same delays (to the GIF's 10 ms), never enlarged; over
/// `KEEP_MAX_BYTES` it retries on smaller sides as `stickers::prepare` does. `None` when even 128 px is too big.
fn reencode(f: &anim::Frames) -> Option<AnimatedSticker> {
    use image::{Delay, Frame, RgbaImage, codecs::gif, imageops};
    let top = f.width.max(f.height);
    let mut last = 0;
    for side in [KEEP_MAX_SIDE, 384, 256, 192, 128] {
        let side = side.min(top);
        if side == last {
            continue;
        }
        last = side;
        let scale = f64::from(side) / f64::from(top);
        let (w, h) = (((f64::from(f.width) * scale).round() as u32).clamp(1, side), ((f64::from(f.height) * scale).round() as u32).clamp(1, side));
        let mut bytes = Vec::new();
        {
            // Speed 10 = fastest palette search: fine for stickers, keeps a 120-frame file quick.
            let mut enc = gif::GifEncoder::new_with_speed(&mut bytes, 10);
            enc.set_repeat(gif::Repeat::Infinite).ok()?;
            for (px, ms) in f.rgba.iter().zip(&f.delays_ms) {
                let mut img = RgbaImage::from_raw(f.width, f.height, px.clone())?;
                if (w, h) != (f.width, f.height) {
                    img = imageops::resize(&img, w, h, imageops::FilterType::Lanczos3);
                }
                enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms((*ms + 5) / 10 * 10, 1))).ok()?;
            }
        }
        if bytes.len() <= KEEP_MAX_BYTES {
            return Some(AnimatedSticker { bytes, mimetype: "image/gif", width: w, height: h, reencoded: true });
        }
    }
    None
}

/// Frames kept in memory for the visible cells; the SDK's encrypted media store stays the only copy on disk.
pub const CACHE_BYTES: usize = 3 * anim::MAX_BYTES;
/// Decodes running at once: a screen full of GIFs does not spawn a thread per cell.
const MAX_DECODING: usize = 4;

/// Decoded frames, least recently used out first, never above `limit` bytes. Memory only, never written anywhere.
pub struct FrameCache<K> {
    limit: usize,
    used: usize,
    entries: std::collections::VecDeque<(K, std::sync::Arc<anim::Frames>)>,
}
impl<K: PartialEq> FrameCache<K> {
    pub fn new(limit: usize) -> Self {
        Self { limit, used: 0, entries: Default::default() }
    }
    pub fn used_bytes(&self) -> usize {
        self.used
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    /// A hit becomes the most recent.
    pub fn get(&mut self, key: &K) -> Option<std::sync::Arc<anim::Frames>> {
        let i = self.entries.iter().position(|(k, _)| k == key)?;
        let e = self.entries.remove(i)?;
        let f = e.1.clone();
        self.entries.push_back(e);
        Some(f)
    }
    /// `false` (nothing stored) when the frames alone are over the limit.
    pub fn insert(&mut self, key: K, frames: std::sync::Arc<anim::Frames>) -> bool {
        let n = frames.bytes();
        if n > self.limit {
            return false;
        }
        if let Some(i) = self.entries.iter().position(|(k, _)| *k == key) {
            self.used -= self.entries.remove(i).map_or(0, |e| e.1.bytes());
        }
        while self.used + n > self.limit {
            self.used -= self.entries.pop_front().map_or(0, |e| e.1.bytes());
        }
        self.used += n;
        self.entries.push_back((key, frames));
        true
    }
}

/// What to paint for a visible cell and when to come back: `ctx.request_repaint_after(next_in)`.
pub struct Tick {
    pub frames: std::sync::Arc<anim::Frames>,
    pub index: usize,
    pub next_in: std::time::Duration,
}
impl Tick {
    pub fn rgba(&self) -> &[u8] {
        &self.frames.rgba[self.index]
    }
}

type Done<K> = (K, Option<std::sync::Arc<anim::Frames>>);

/// Animates the visible cells of a grid. Decoding runs on a worker thread; `wake` (the UI's `request_repaint`) is
/// called when one finishes. Cells not asked for in a pass are neither decoded nor advanced: hidden tab or window =
/// no `tick` calls = no repaint scheduled.
pub struct Animator<K> {
    cache: FrameCache<K>,
    started: std::collections::HashMap<K, std::time::Instant>,
    pending: std::collections::HashSet<K>,
    /// Files that are not animations or failed: not decoded again.
    stills: std::collections::HashSet<K>,
    tx: std::sync::mpsc::Sender<Done<K>>,
    rx: std::sync::mpsc::Receiver<Done<K>>,
    wake: std::sync::Arc<dyn Fn() + Send + Sync>,
}
impl<K: std::hash::Hash + Eq + Clone + Send + 'static> Animator<K> {
    pub fn new(cache_bytes: usize, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { cache: FrameCache::new(cache_bytes), started: Default::default(), pending: Default::default(), stills: Default::default(), tx, rx, wake: std::sync::Arc::new(wake) }
    }

    /// The frame of a cell at `now`, or `None` (draw the still the caller has) while it decodes, if it is hidden or
    /// not an animation. `bytes` runs on the worker and fetches the file (media store); it is called only when the
    /// cell is visible and not cached.
    pub fn tick(&mut self, key: &K, visible: bool, now: std::time::Instant, bytes: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) -> Option<Tick> {
        while let Ok((k, f)) = self.rx.try_recv() {
            self.pending.remove(&k);
            if !f.is_some_and(|f| self.cache.insert(k.clone(), f)) {
                self.stills.insert(k);
            }
        }
        if !visible {
            self.started.remove(key); // its loop restarts when it comes back
            return None;
        }
        if self.stills.contains(key) {
            return None;
        }
        let Some(frames) = self.cache.get(key) else {
            if !self.pending.contains(key) && self.pending.len() < MAX_DECODING {
                self.pending.insert(key.clone());
                let (tx, wake, k) = (self.tx.clone(), self.wake.clone(), key.clone());
                std::thread::spawn(move || {
                    let _ = tx.send((k, bytes().and_then(|b| anim::decode(&b)).map(std::sync::Arc::new)));
                    wake();
                });
            }
            return None;
        };
        let start = *self.started.entry(key.clone()).or_insert(now);
        let elapsed = now.saturating_duration_since(start).as_millis() as u64;
        let (index, left) = anim::frame_at(&frames.delays_ms, elapsed);
        Some(Tick { frames, index, next_in: std::time::Duration::from_millis(u64::from(left)) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};

    fn gif(w: u32, h: u32, delays: &[u32]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = GifEncoder::new(&mut out);
            for (i, ms) in delays.iter().enumerate() {
                let c = Rgba([(i * 80) as u8, 255 - (i * 80) as u8, 0, 255]);
                e.encode_frame(Frame::from_parts(RgbaImage::from_pixel(w, h, c), 0, 0, Delay::from_numer_denom_ms(*ms, 1))).unwrap();
            }
        }
        out
    }

    #[test]
    fn small_gif_is_kept_byte_for_byte() {
        let g = gif(40, 30, &[30, 50]);
        let StickerPrep::Animated(a) = prepare(&g) else { panic!() };
        assert_eq!((a.bytes, a.mimetype, a.width, a.height, a.reencoded), (g, "image/gif", 40, 30, false));
    }

    #[test]
    fn big_gif_is_shrunk_keeping_frames_delays_and_aspect() {
        let StickerPrep::Animated(a) = prepare(&gif(1000, 500, &[30, 50, 100])) else { panic!() };
        assert_eq!((a.mimetype, a.width, a.height, a.reencoded), ("image/gif", 512, 256, true));
        let back = anim::decode(&a.bytes).unwrap();
        assert_eq!((back.width, back.height), (512, 256));
        assert_eq!(back.delays_ms, [30, 50, 100]);
    }

    #[test]
    fn single_frame_and_png_are_static_without_warning() {
        assert_eq!(prepare(&gif(8, 8, &[40])), StickerPrep::Static { warning: None });
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::new(4, 4).write_to(&mut png, image::ImageFormat::Png).unwrap();
        assert_eq!(prepare(png.get_ref()), StickerPrep::Static { warning: None });
    }

    #[test]
    fn too_many_frames_falls_back_to_still_with_a_warning() {
        let StickerPrep::Static { warning } = prepare(&gif(4, 4, &vec![40; anim::MAX_FRAMES + 1])) else { panic!() };
        assert!(warning.is_some());
    }
}
