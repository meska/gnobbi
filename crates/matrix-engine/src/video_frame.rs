//! First frame of a video as a PNG, for the bubble's poster when the server sent no thumbnail.
//! Apple: AVFoundation decodes (the app ships no decoder). Elsewhere there is no frame and the tile stays.

#[cfg(not(any(target_os = "ios", target_os = "macos")))]
pub(crate) fn first_frame(_file: &[u8]) -> Option<Vec<u8>> {
    None
}

/// AVAssetImageGenerator reads a file URL, not memory: the bytes go to a private temp file that is removed before this returns.
// shortcut: a plaintext file lives for the length of one decode; an AVAssetResourceLoader over the in-memory bytes would avoid it, do that if the no-plaintext rule must hold here too.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) fn first_frame(file: &[u8]) -> Option<Vec<u8>> {
    use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage};
    use objc2_core_media::CMTime;
    use objc2_foundation::{NSString, NSURL};
    use std::{io::Write, sync::atomic::{AtomicU64, Ordering}};

    static NAMES: AtomicU64 = AtomicU64::new(0);
    /// Longest side of the poster: the bubble draws at most 320 points.
    const SIDE: usize = 640;
    /// Mean 8-bit brightness under which a frame counts as black (a fade-in).
    const MIN_LIGHT: u64 = 32;
    // QuickTime brand «qt  » at byte 8, anything else MP4 (AVFoundation picks the container by the extension).
    let ext = if file.get(8..12) == Some(b"qt  ") { "mov" } else { "mp4" };
    let path = std::env::temp_dir().join(format!("poster-{}-{}.{ext}", std::process::id(), NAMES.fetch_add(1, Ordering::Relaxed)));
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _remove = Remove(path.clone());
    crate::fsx::private_file(std::fs::OpenOptions::new().write(true).create_new(true))
        .open(&path)
        .and_then(|mut f| f.write_all(file))
        .ok()?;

    unsafe {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(CGSize::new(SIDE as f64, SIDE as f64));
        // Exact times (the default tolerance snaps every request to the first keyframe) and the first one that is not a fade-in black.
        generator.setRequestedTimeToleranceBefore(CMTime::new(0, 1));
        generator.setRequestedTimeToleranceAfter(CMTime::new(0, 1));
        let mut best: Option<(u64, usize, usize, Vec<u8>)> = None;
        for tenths in [1, 10, 20, 40] {
            #[allow(deprecated)] // the async API needs a block and a runtime hop for one still
            let Ok(image) = generator.copyCGImageAtTime_actualTime_error(CMTime::new(tenths, 10), std::ptr::null_mut()) else { continue };
            let (w, h) = (CGImage::width(Some(&image)), CGImage::height(Some(&image)));
            if w == 0 || h == 0 || w > SIDE || h > SIDE {
                continue;
            }
            let mut rgba = vec![0u8; w * h * 4];
            let space = CGColorSpace::new_device_rgb()?;
            // premultiplied last = RGBA bytes; the frame is opaque, so premultiplying changes nothing.
            let context = CGBitmapContextCreate(rgba.as_mut_ptr().cast(), w, h, 8, w * 4, Some(&space), 1)?;
            CGContext::draw_image(Some(&context), CGRect::new(CGPoint::new(0., 0.), CGSize::new(w as f64, h as f64)), Some(&image));
            drop(context);
            let light = rgba.chunks_exact(4).map(|p| (p[0] as u64 + p[1] as u64 + p[2] as u64) / 3).sum::<u64>() / (w * h) as u64;
            let enough = light >= MIN_LIGHT;
            if best.as_ref().is_none_or(|b| light > b.0) {
                best = Some((light, w, h, rgba));
            }
            if enough {
                break;
            }
        }
        let (_, w, h, rgba) = best?;
        let mut png = Vec::new();
        image::write_buffer_with_format(&mut std::io::Cursor::new(&mut png), &rgba, w as u32, h as u32, image::ColorType::Rgba8, image::ImageFormat::Png).ok()?;
        Some(png)
    }
}

#[cfg(all(test, any(target_os = "ios", target_os = "macos")))]
mod tests {
    #[test]
    fn the_system_decodes_a_lit_first_frame_of_an_mp4_and_leaves_no_file() {
        let before = std::fs::read_dir(std::env::temp_dir()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("poster-")).count();
        let png = super::first_frame(include_bytes!("../tests/fixtures/red.mp4")).expect("a frame");
        let frame = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(frame.dimensions(), (64, 48));
        let [r, g, b, a] = frame.get_pixel(32, 24).0;
        assert!(r > 200 && g < 60 && b < 60 && a == 255, "red clip: {r} {g} {b} {a}");
        // one keyframe at 0 (black for 1 s), then red: the default generator tolerance returns the black keyframe for any time.
        let png = super::first_frame(include_bytes!("../tests/fixtures/fade.mp4")).expect("a frame");
        let [r, g, b, _] = image::load_from_memory(&png).unwrap().into_rgba8().get_pixel(32, 24).0;
        assert!(r > 200 && g < 60 && b < 60, "a clip fading in from black gets a lit frame: {r} {g} {b}");
        assert!(super::first_frame(b"not a video at all").is_none());
        let after = std::fs::read_dir(std::env::temp_dir()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("poster-")).count();
        assert_eq!(before, after, "the plaintext copy is removed");
    }
}
