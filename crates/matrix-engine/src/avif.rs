//! AVIF stills: container by `avif-parse`, AV1 by `rav1d` (pure Rust, `image` has no decoder for it).
// shortcut: no `grid` (tiled) pictures, no animation, no `irot`/`imir` rotation (avif-parse does not expose it), no HDR
// tone mapping, nearest-neighbour chroma; revisit when a real picture needs one of them.
use crate::media::{MAX_IMAGE_PIXELS, MediaError};
use avif_parse::AvifData;
use rav1d::include::dav1d::{
    data::Dav1dData,
    dav1d::{Dav1dContext, Dav1dSettings},
    headers::*,
    picture::Dav1dPicture,
};
use rav1d::src::lib::*;
use std::{mem::MaybeUninit, ptr::NonNull};

fn parse(data: &[u8]) -> Result<AvifData, MediaError> {
    // The parser can panic on a broken file (a `debug_assert` among others): that is a broken picture too.
    std::panic::catch_unwind(|| avif_parse::read_avif(&mut &data[..]))
        .ok()
        .and_then(Result::ok)
        .ok_or(MediaError::InvalidImage)
}

/// Size declared by the colour stream; the decoder enforces the pixel limit again on every frame.
pub(crate) fn dimensions(data: &[u8]) -> Result<(u32, u32), MediaError> {
    let avif = parse(data)?;
    let meta = std::panic::catch_unwind(|| avif.primary_item_metadata().ok())
        .ok()
        .flatten()
        .ok_or(MediaError::InvalidImage)?;
    Ok((meta.max_frame_width.get(), meta.max_frame_height.get()))
}

pub(crate) fn decode(data: &[u8]) -> Result<image::RgbaImage, MediaError> {
    // `rav1d` can `unwrap` on a broken stream; the vendored copy lets that unwind to here instead of aborting.
    std::panic::catch_unwind(|| decode_unchecked(data)).unwrap_or(Err(MediaError::InvalidImage))
}

fn decode_unchecked(data: &[u8]) -> Result<image::RgbaImage, MediaError> {
    let avif = parse(data)?;
    let colour = Picture::decode(&avif.primary_item)?;
    let mut out = colour.to_rgba()?;
    if let Some(item) = &avif.alpha_item {
        let alpha = Picture::decode(item)?;
        if (alpha.0.p.w, alpha.0.p.h) != (colour.0.p.w, colour.0.p.h) {
            return Err(MediaError::InvalidImage);
        }
        let (full, max) = (alpha.sequence().color_range != 0, alpha.max_value());
        for (x, y, px) in out.enumerate_pixels_mut() {
            let v = f32::from(alpha.sample(0, x as usize, y as usize));
            let a = luma(v, full, max).clamp(0.0, 1.0);
            if avif.premultiplied_alpha && a > 0.0 {
                px.0[..3]
                    .iter_mut()
                    .for_each(|c| *c = (f32::from(*c) / a).min(255.0) as u8);
            }
            px.0[3] = (a * 255.0 + 0.5) as u8;
        }
    }
    Ok(out)
}

/// Studio or full range luma to 0..1; `max` is the largest code of the bit depth.
fn luma(v: f32, full: bool, max: f32) -> f32 {
    let unit = (max + 1.0) / 256.0;
    if full {
        v / max
    } else {
        (v - 16.0 * unit) / (219.0 * unit)
    }
}

/// A decoded frame, released on drop.
struct Picture(Dav1dPicture);

impl Drop for Picture {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return; // the decoder panicked: leak instead of touching half-updated state
        }
        // SAFETY: a valid picture from `dav1d_get_picture` (or an empty one), released once.
        unsafe { dav1d_picture_unref(Some(NonNull::from(&mut self.0))) }
    }
}

struct Decoder(Option<Dav1dContext>);

impl Drop for Decoder {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return; // the decoder panicked: leak instead of touching half-updated state
        }
        // SAFETY: the context from `dav1d_open`, closed once.
        unsafe { dav1d_close(Some(NonNull::from(&mut self.0))) }
    }
}

struct Input(Dav1dData);

impl Drop for Input {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return; // the decoder panicked: leak instead of touching half-updated state
        }
        // SAFETY: empty or from `dav1d_data_create`; unref of consumed data is a no-op.
        unsafe { dav1d_data_unref(Some(NonNull::from(&mut self.0))) }
    }
}

impl Picture {
    /// The first frame of one AV1 item.
    fn decode(obu: &[u8]) -> Result<Self, MediaError> {
        let failed = MediaError::InvalidImage;
        if obu.is_empty() {
            return Err(failed);
        }
        let mut settings = MaybeUninit::<Dav1dSettings>::uninit();
        // SAFETY: `dav1d_default_settings` writes the whole struct.
        let mut settings = unsafe {
            dav1d_default_settings(NonNull::from(&mut settings).cast());
            settings.assume_init()
        };
        settings.n_threads = 1;
        settings.max_frame_delay = 1;
        settings.frame_size_limit = MAX_IMAGE_PIXELS as u32;
        let mut decoder = Decoder(None);
        // SAFETY: both pointers are live locals.
        if unsafe {
            dav1d_open(
                Some(NonNull::from(&mut decoder.0)),
                Some(NonNull::from(&mut settings)),
            )
        }
        .0 != 0
        {
            return Err(failed);
        }
        let mut input = Input(Dav1dData::default());
        // SAFETY: `dav1d_data_create` returns a buffer of `obu.len()` bytes, or null.
        unsafe {
            let buffer = dav1d_data_create(Some(NonNull::from(&mut input.0)), obu.len());
            if buffer.is_null() {
                return Err(failed);
            }
            std::ptr::copy_nonoverlapping(obu.as_ptr(), buffer, obu.len());
        }
        let mut picture = Self(Dav1dPicture::default());
        // A still needs a couple of rounds; the bound stops a stream that only ever asks for more.
        for _ in 0..64 {
            if input.0.sz > 0 {
                // SAFETY: context and data are valid.
                let sent =
                    unsafe { dav1d_send_data(decoder.0, Some(NonNull::from(&mut input.0))) }.0;
                if sent != 0 && sent != -libc::EAGAIN {
                    return Err(failed);
                }
            }
            // SAFETY: context is valid and the output picture is empty.
            match unsafe { dav1d_get_picture(decoder.0, Some(NonNull::from(&mut picture.0))) }.0 {
                0 => return Ok(picture),
                again if again == -libc::EAGAIN => {}
                _ => return Err(failed),
            }
        }
        Err(failed)
    }

    fn sequence(&self) -> &Dav1dSequenceHeader {
        // SAFETY: set on every decoded picture, alive as long as the picture.
        unsafe { self.0.seq_hdr.expect("decoded picture").as_ref() }
    }

    fn max_value(&self) -> f32 {
        f32::from((1u16 << self.0.p.bpc) - 1)
    }

    /// Sample `x`,`y` of a plane, in that plane's own coordinates.
    fn sample(&self, plane: usize, x: usize, y: usize) -> u16 {
        let start = self.0.data[plane]
            .expect("decoded plane")
            .as_ptr()
            .cast::<u8>()
            .cast_const();
        // SAFETY: the callers stay inside the plane's width and height; the stride is in bytes and may be negative.
        unsafe {
            let row = start.offset(y as isize * self.0.stride[usize::from(plane > 0)]);
            if self.0.p.bpc > 8 {
                row.cast::<u16>().add(x).read()
            } else {
                u16::from(row.add(x).read())
            }
        }
    }

    fn to_rgba(&self) -> Result<image::RgbaImage, MediaError> {
        let p = &self.0.p;
        if !matches!(p.bpc, 8 | 10 | 12)
            || p.w <= 0
            || p.h <= 0
            || p.w as u64 * p.h as u64 > MAX_IMAGE_PIXELS
        {
            return Err(MediaError::InvalidImage);
        }
        let seq = self.sequence();
        let (full, max) = (seq.color_range != 0, self.max_value());
        let grey = p.layout == DAV1D_PIXEL_LAYOUT_I400;
        let (sx, sy) = (
            usize::from(p.layout != DAV1D_PIXEL_LAYOUT_I444),
            usize::from(p.layout == DAV1D_PIXEL_LAYOUT_I420),
        );
        // Kr and Kb of the matrix; unspecified means BT.601 (MIAF).
        let (kr, kb) = match seq.mtrx {
            DAV1D_MC_BT709 => (0.2126, 0.0722),
            DAV1D_MC_BT2020_NCL | DAV1D_MC_BT2020_CL => (0.2627, 0.0593),
            _ => (0.299, 0.114),
        };
        let kg = 1.0 - kr - kb;
        let unit = (max + 1.0) / 256.0;
        let chroma = |v: u16| (f32::from(v) - 128.0 * unit) / if full { max } else { 224.0 * unit };
        Ok(image::RgbaImage::from_fn(p.w as u32, p.h as u32, |x, y| {
            let (x, y) = (x as usize, y as usize);
            let first = f32::from(self.sample(0, x, y));
            let [r, g, b] = if grey {
                [luma(first, full, max); 3]
            } else if seq.mtrx == DAV1D_MC_IDENTITY {
                // The planes are G, B, R.
                let at = |plane| luma(f32::from(self.sample(plane, x >> sx, y >> sy)), full, max);
                [at(2), luma(first, full, max), at(1)]
            } else {
                let l = luma(first, full, max);
                let cb = chroma(self.sample(1, x >> sx, y >> sy));
                let cr = chroma(self.sample(2, x >> sx, y >> sy));
                let r = l + 2.0 * (1.0 - kr) * cr;
                let b = l + 2.0 * (1.0 - kb) * cb;
                [r, (l - kr * r - kb * b) / kg, b]
            };
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            image::Rgba([byte(r), byte(g), byte(b), 255])
        }))
    }
}

#[cfg(test)]
mod tests {
    use crate::media_sdk::{decodable_mime, decode_png, mime_of};
    use matrix_domain::{AccountId, RoomId, RoomScope};

    const QUAD: &[u8] = include_bytes!("../tests/fixtures/quad.avif");
    const QUAD10: &[u8] = include_bytes!("../tests/fixtures/quad10.avif");
    const ALPHA: &[u8] = include_bytes!("../tests/fixtures/alpha.avif");
    const PREMUL: &[u8] = include_bytes!("../tests/fixtures/premul.avif");

    async fn decode(
        data: &[u8],
    ) -> Result<crate::media_sdk::Preview, crate::media_sdk::MediaError> {
        let mut views = crate::ViewRequests::new();
        let tag = views
            .start(RoomScope {
                account_id: AccountId::new(1),
                room_id: RoomId::new("!avif:fixture"),
            })
            .unwrap();
        decode_png(data.to_vec(), "image/avif", &tag).await
    }

    /// The four quadrants of the 64x48 fixture: red, green / blue, white.
    fn assert_quadrants(p: &crate::media_sdk::Preview, alpha_right: u8) {
        assert_eq!((p.width, p.height), (64, 48));
        for (x, y, rgb) in [
            (8, 8, [255, 0, 0]),
            (48, 8, [0, 255, 0]),
            (8, 36, [0, 0, 255]),
            (48, 36, [255, 255, 255]),
        ] {
            let px = &p.rgba[(y * 64 + x) * 4..][..4];
            let a = if x < 32 { 255 } else { alpha_right };
            assert!(px[3].abs_diff(a) <= 4, "alpha at {x},{y}: {px:?}");
            if a == 255 {
                assert!(
                    px.iter()
                        .zip(rgb)
                        .all(|(&c, want): (&u8, u8)| c.abs_diff(want) <= 8),
                    "colour at {x},{y}: {px:?} want {rgb:?}"
                );
            }
        }
    }

    #[test]
    fn avif_bytes_are_recognised_as_a_picture() {
        assert_eq!(mime_of(QUAD), Some("image/avif"));
        assert!(decodable_mime("image/avif"));
    }

    #[tokio::test]
    async fn eight_and_ten_bit_and_alpha_pictures_decode() {
        assert_quadrants(&decode(QUAD).await.unwrap(), 255);
        assert_quadrants(&decode(QUAD10).await.unwrap(), 255);
        assert_quadrants(&decode(ALPHA).await.unwrap(), 0);
        assert_quadrants(&decode(PREMUL).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn broken_avif_is_an_invalid_picture_never_a_crash() {
        use crate::media_sdk::MediaError;
        for cut in [0, 8, 12, 40, QUAD.len() / 2, QUAD.len() - 1] {
            assert_eq!(
                decode(&QUAD[..cut]).await.err(),
                Some(MediaError::InvalidImage),
                "cut at {cut}"
            );
        }
        for i in (0..QUAD.len()).step_by(3) {
            let mut bent = QUAD.to_vec();
            bent[i] ^= 0x5a;
            let _ = decode(&bent).await; // any answer, as long as the process survives
        }
        // Every byte of every fixture, several ways: this is what reaches the `unwrap`s inside the decoder.
        for good in [QUAD, QUAD10, ALPHA, PREMUL] {
            for i in 0..good.len() {
                for flip in [0x01, 0x80, 0xff] {
                    let mut bent = good.to_vec();
                    bent[i] ^= flip;
                    let _ = crate::avif::decode(&bent);
                }
            }
        }
    }
}
