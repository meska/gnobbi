//! A decoded picture onto the system clipboard. Android would need a plaintext file behind a provider: not offered there.

use matrix_engine::media::Preview;

pub const SUPPORTED: bool = !cfg!(target_os = "android");

/// Width, height and straight-alpha RGBA rows; `None` when the bytes do not match the size.
pub fn pixels(p: Preview) -> Option<(usize, usize, Vec<u8>)> {
    let (w, h) = (p.width as usize, p.height as usize);
    let len = w.checked_mul(h)?.checked_mul(4)?;
    (len > 0 && p.rgba.len() == len).then_some((w, h, p.rgba))
}

/// False when the picture or the clipboard cannot be used.
pub fn copy(p: Preview) -> bool {
    pixels(p).is_some_and(|(w, h, rgba)| write(w, h, rgba))
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn write(width: usize, height: usize, rgba: Vec<u8>) -> bool {
    // Kept alive: on Linux the content goes away with the clipboard object that offers it.
    thread_local! { static BOARD: std::cell::RefCell<Option<arboard::Clipboard>> = const { std::cell::RefCell::new(None) }; }
    BOARD.with_borrow_mut(|board| {
        if board.is_none() {
            *board = arboard::Clipboard::new().ok();
        }
        board.as_mut().is_some_and(|b| b.set_image(arboard::ImageData { width, height, bytes: rgba.into() }).is_ok())
    })
}

#[cfg(target_os = "ios")]
fn write(width: usize, height: usize, rgba: Vec<u8>) -> bool {
    use image::ImageEncoder as _;
    let mut png = Vec::new();
    if image::codecs::png::PngEncoder::new(&mut png).write_image(&rgba, width as u32, height as u32, image::ExtendedColorType::Rgba8).is_err() {
        return false;
    }
    let data = objc2_foundation::NSData::with_bytes(&png);
    let kind = objc2_foundation::NSString::from_str("public.png");
    objc2_ui_kit::UIPasteboard::generalPasteboard().setData_forPasteboardType(&data, &kind);
    true
}

#[cfg(target_os = "android")]
fn write(_: usize, _: usize, _: Vec<u8>) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_engine::media::MediaError;

    #[test]
    fn pixels_pass_untouched_and_a_wrong_length_is_refused() {
        let p = |width, height, len| Preview { width, height, rgba: vec![7; len], anim: None };
        assert_eq!(pixels(p(2, 1, 8)), Some((2, 1, vec![7; 8])));
        for (w, h, len) in [(2, 2, 8), (1, 1, 5), (0, 0, 0), (u32::MAX, u32::MAX, 4)] {
            assert_eq!(pixels(p(w, h, len)), None, "{w}x{h}, {len} bytes");
        }
    }

    use image::ImageFormat::{Gif, Jpeg, Png, WebP};

    fn file(format: image::ImageFormat, width: u32, height: u32) -> Vec<u8> {
        let rgba = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 0, 0, 255]));
        let image = image::DynamicImage::ImageRgba8(rgba);
        let image = if format == Jpeg { image.into_rgb8().into() } else { image };
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    /// The original's bytes as the engine decodes them for the large view and «Copy».
    async fn decode(data: Vec<u8>, mime: &str) -> Result<Preview, MediaError> {
        use matrix_engine::media_sdk::{LARGE_VIEW_SIDE, decode_within};
        let scope = matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:fixture.invalid") };
        let mut views = matrix_engine::ViewRequests::new(); // dropping it cancels the tag
        let tag = views.start(scope).unwrap();
        decode_within(data, mime, &tag, (LARGE_VIEW_SIDE, LARGE_VIEW_SIDE)).await
    }

    #[tokio::test]
    async fn every_picture_format_reaches_the_clipboard_as_rgba() {
        for (format, mime) in [(Png, "image/png"), (Jpeg, "image/jpeg"), (Gif, "image/gif"), (WebP, "image/webp")] {
            // Wider than the bubble's 320x240: the clipboard must get the original size.
            let (w, h, rgba) = pixels(decode(file(format, 640, 480), mime).await.unwrap()).unwrap();
            assert_eq!((w, h, rgba.len()), (640, 480, 640 * 480 * 4), "{mime}");
            let [r, g, b, a] = [rgba[0], rgba[1], rgba[2], rgba[3]];
            assert!(r > 250 && g < 5 && b < 5 && a == 255, "{mime}: {:?}", [r, g, b, a]);
        }
    }

    #[tokio::test]
    async fn transparency_is_kept_and_a_huge_side_is_bounded() {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 40])).write_to(&mut out, Png).unwrap();
        assert_eq!(pixels(decode(out.into_inner(), "image/png").await.unwrap()).unwrap().2[..4], [10, 20, 30, 40]);
        let (w, h, _) = pixels(decode(file(Png, 5000, 10), "image/png").await.unwrap()).unwrap();
        assert_eq!((w, h), (4096, 8));
    }

    #[tokio::test]
    async fn broken_empty_or_oversized_bytes_never_become_a_bitmap() {
        use matrix_engine::media::{MAX_IMAGE_PIXELS, MAX_MEDIA_BYTES};
        let png = file(Png, 64, 64);
        assert!(8001 * 5000 > MAX_IMAGE_PIXELS);
        for (case, data, mime, expected) in [
            ("empty", Vec::new(), "image/png", MediaError::InvalidImage),
            ("garbage", vec![0x5a; 4096], "image/png", MediaError::InvalidImage),
            ("truncated", png[..png.len() / 2].to_vec(), "image/png", MediaError::InvalidImage),
            ("wrong mime", png.clone(), "image/jpeg", MediaError::InvalidImage),
            ("not a picture type", png.clone(), "application/pdf", MediaError::UnsupportedType),
            ("not an SVG", png, "image/svg+xml", MediaError::InvalidImage),
            ("too many pixels", file(Png, 8001, 5000), "image/png", MediaError::TooLarge),
            ("too many bytes", vec![0; MAX_MEDIA_BYTES + 1], "image/png", MediaError::TooLarge),
        ] {
            assert_eq!(decode(data, mime).await.err(), Some(expected), "{case}");
        }
    }

    #[test]
    fn copy_labels_and_toasts_are_translated() {
        for lang in ["it", "vec", "la", "tlh"] {
            for text in ["Copy image", "Image copied", "Copy failed", "Image cannot be used"] {
                assert_ne!(crate::i18n::tr(lang, "", text), text, "{lang}: {text}");
            }
        }
    }

    /// Run under `xvfb-run`: another process (xclip) reads what «Copy» put on the clipboard.
    #[test]
    #[cfg(target_os = "linux")]
    #[ignore = "requires private display"]
    fn another_program_reads_the_copied_picture() {
        let rgba = [[255, 0, 0, 255], [0, 255, 0, 128]].concat();
        assert!(copy(Preview { width: 2, height: 1, rgba: rgba.clone(), anim: None }));
        let out = std::process::Command::new("xclip").args(["-selection", "clipboard", "-t", "image/png", "-o"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(image::load_from_memory(&out.stdout).unwrap().into_rgba8().into_raw(), rgba);
    }
}
