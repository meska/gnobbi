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

    #[test]
    fn pixels_pass_untouched_and_a_wrong_length_is_refused() {
        let p = |width, height, len| Preview { width, height, rgba: vec![7; len], anim: None };
        assert_eq!(pixels(p(2, 1, 8)), Some((2, 1, vec![7; 8])));
        for (w, h, len) in [(2, 2, 8), (1, 1, 5), (0, 0, 0), (u32::MAX, u32::MAX, 4)] {
            assert_eq!(pixels(p(w, h, len)), None, "{w}x{h}, {len} bytes");
        }
    }
}
