//! First frame of a video as a PNG, for the bubble's poster when the server sent no thumbnail.
//! Apple: AVFoundation decodes, Windows: Media Foundation, Android: MediaMetadataRetriever (the app ships no decoder). Elsewhere there is no frame and the tile stays.

#[cfg(any(target_os = "ios", target_os = "macos", windows, target_os = "android", target_os = "linux", test))]
use crate::video_play::Frame;

/// Longest side of the poster: the bubble draws at most 320 points.
#[cfg(any(target_os = "ios", target_os = "macos", windows, target_os = "android", target_os = "linux", test))]
const SIDE: usize = 640;
#[cfg(any(target_os = "ios", target_os = "macos", windows, target_os = "android", target_os = "linux", test))]
#[path = "video_brightness.rs"]
mod video_brightness;
#[cfg(any(target_os = "ios", target_os = "macos", windows, target_os = "android", target_os = "linux", test))]
use video_brightness::{mean_light, MIN_LIGHT};

/// The first candidate that is not a fade-in black, else the brightest, as a PNG; pictures over `SIDE` are skipped.
/// Candidates are taken one at a time, so the ones after a good picture are never decoded.
#[cfg(any(target_os = "ios", target_os = "macos", windows, target_os = "android", target_os = "linux", test))]
fn poster(frames: impl Iterator<Item = Frame>) -> Option<Vec<u8>> {
    let mut best: Option<(u64, Frame)> = None;
    for frame in frames {
        let (w, h) = (frame.width, frame.height);
        if w == 0 || h == 0 || w > SIDE || h > SIDE || frame.rgba.len() != w * h * 4 {
            continue;
        }
        let Some(light) = mean_light(&frame.rgba) else { continue };
        let enough = light >= MIN_LIGHT;
        if best.as_ref().is_none_or(|b| light > b.0) {
            best = Some((light, frame));
        }
        if enough {
            break;
        }
    }
    let (_, Frame { width, height, rgba }) = best?;
    let mut png = Vec::new();
    image::write_buffer_with_format(&mut std::io::Cursor::new(&mut png), &rgba, width as u32, height as u32, image::ColorType::Rgba8, image::ImageFormat::Png).ok()?;
    Some(png)
}

/// The picture scaled down to `SIDE` on its longest side (never up).
#[cfg(any(windows, target_os = "android", target_os = "linux", all(feature = "vp8", any(target_os = "ios", target_os = "macos"))))]
fn fit(frame: Frame) -> Frame {
    fit_to(frame, SIDE)
}

#[cfg(any(windows, target_os = "android", target_os = "linux", all(feature = "vp8", any(target_os = "ios", target_os = "macos"))))]
pub(crate) fn fit_to(frame: Frame, side: usize) -> Frame {
    let longest = frame.width.max(frame.height);
    if longest <= side {
        return frame;
    }
    let scale = |n: usize| ((n * side).div_ceil(longest)).max(1);
    let (width, height) = (scale(frame.width), scale(frame.height));
    let Some(image) = image::RgbaImage::from_raw(frame.width as u32, frame.height as u32, frame.rgba) else { return Frame { width: 0, height: 0, rgba: Vec::new() } };
    let small = image::imageops::thumbnail(&image, width as u32, height as u32);
    Frame { width, height, rgba: small.into_raw() }
}

/// Media Foundation reads the bytes from memory in a child process: no file, and a clip that crashes the parser only kills the child.
#[cfg(windows)]
pub(crate) fn first_frame(file: &[u8]) -> Option<Vec<u8>> {
    poster(crate::video_child::pictures(file, &[0.1, 1., 2., 4.]).map(fit))
}

#[cfg(not(any(target_os = "ios", target_os = "macos", windows, target_os = "android", target_os = "linux")))]
pub(crate) fn first_frame(_file: &[u8]) -> Option<Vec<u8>> {
    None
}

/// What decodes the first picture of a video on Linux: the app installs it (the optional helper process lives in
/// `matrix-desktop`, outside this crate's dependencies). Called on a blocking thread with the bytes in memory.
#[cfg(target_os = "linux")]
pub type PosterDecoder = fn(&[u8]) -> Option<Frame>;
#[cfg(target_os = "linux")]
static LINUX_DECODER: std::sync::OnceLock<PosterDecoder> = std::sync::OnceLock::new();

/// Installs the decoder once; a second call is ignored. Without one the bubble keeps its tile.
#[cfg(target_os = "linux")]
pub fn set_linux_decoder(decoder: PosterDecoder) {
    let _ = LINUX_DECODER.set(decoder);
}

#[cfg(target_os = "linux")]
pub(crate) fn first_frame(file: &[u8]) -> Option<Vec<u8>> {
    let decode = LINUX_DECODER.get()?;
    poster(std::iter::once(fit(decode(file)?)))
}

/// `MediaMetadataRetriever` reads the bytes from memory (`VideoFrames.java`): no file, no storage permission, and the system's media
/// processes parse the clip, so a malformed one is a Java exception caught there, a null here.
// shortcut: the clip is copied into a byte[]; use NewDirectByteBuffer over the Rust bytes if a big clip runs out of memory.
#[cfg(target_os = "android")]
pub(crate) fn first_frame(file: &[u8]) -> Option<Vec<u8>> {
    let mut seen = Vec::new();
    android_pictures(file, &[100_000, 1_000_000, 2_000_000, 4_000_000], &mut |frame| {
        let frame = fit(frame);
        let lit = mean_light(&frame.rgba).is_some_and(|l| l >= MIN_LIGHT);
        seen.push(frame);
        !lit
    });
    poster(seen.into_iter())
}

/// The pictures at `times_us`, one by one, until `take` answers `false`.
#[cfg(target_os = "android")]
pub(crate) fn android_pictures(file: &[u8], times_us: &[i64], take: &mut dyn FnMut(Frame) -> bool) {
    use jni::{errors::Error, jni_sig, jni_str, objects::{JObject, JValue}, JavaVM};

    let Ok(ctx) = std::panic::catch_unwind(ndk_context::android_context) else { return };
    // SAFETY: the VM pointer comes from android-activity; from_raw is idempotent.
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) };
    let _ = vm.attach_current_thread(|env| -> Result<(), Error> {
        // SAFETY: the context is a global ref owned by android-activity; JObject has no Drop and is not kept.
        let context = unsafe { JObject::from_raw(env, ctx.context().cast()) };
        // The app's classes are not visible to FindClass on a native thread: the context's class loader finds them.
        let loader = env.call_method(&context, jni_str!("getClassLoader"), jni_sig!("()Ljava/lang/ClassLoader;"), &[])?.l()?;
        let name = env.new_string("net.meskatech.gnobbi.VideoFrames")?;
        let class = env.call_method(&loader, jni_str!("loadClass"), jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"), &[JValue::from(&name)])?.l()?;
        let class = env.cast_local::<jni::objects::JClass>(class)?;
        let bytes = env.byte_array_from_slice(file)?;
        let frames = env.call_static_method(&class, jni_str!("open"), jni_sig!("([B)Lnet/meskatech/gnobbi/VideoFrames;"), &[JValue::from(&bytes)])?.l()?;
        if frames.is_null() {
            return Ok(());
        }
        for &us in times_us {
            // A local frame per picture: a hundred of them would fill the local reference table.
            let picture = env.with_local_frame(8, |env| -> Result<Option<Frame>, Error> { Ok((|| {
            let rgba = env.call_method(&frames, jni_str!("at"), jni_sig!("(J)[B"), &[JValue::from(us)]).ok()?.l().ok()?;
            if rgba.is_null() {
                return None;
            }
            let rgba = env.cast_local::<jni::objects::JByteArray>(rgba).ok()?;
            let rgba: Vec<u8> = env.convert_byte_array(&rgba).ok()?;
            let width = env.call_method(&frames, jni_str!("width"), jni_sig!("()I"), &[]).ok()?.i().ok()? as usize;
            let height = env.call_method(&frames, jni_str!("height"), jni_sig!("()I"), &[]).ok()?.i().ok()? as usize;
            Some(Frame { width, height, rgba })
            })()) })?;
            if picture.is_some_and(|frame| !take(frame)) {
                break;
            }
        }
        let _ = env.call_method(&frames, jni_str!("close"), jni_sig!("()V"), &[]);
        Ok(())
    });
}

/// A decoded `CGImage` of at most `side` pixels as RGBA.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) fn picture_of(image: &objc2_core_graphics::CGImage, side: usize) -> Option<Frame> {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage};
    let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    if w == 0 || h == 0 || w > side || h > side {
        return None;
    }
    let mut rgba = vec![0u8; w * h * 4];
    let space = CGColorSpace::new_device_rgb()?;
    // premultiplied last = RGBA bytes; the frame is opaque, so premultiplying changes nothing.
    // SAFETY: the buffer is w*h*4 bytes and outlives the context.
    let context = unsafe { CGBitmapContextCreate(rgba.as_mut_ptr().cast(), w, h, 8, w * 4, Some(&space), 1) }?;
    CGContext::draw_image(Some(&context), CGRect::new(CGPoint::new(0., 0.), CGSize::new(w as f64, h as f64)), Some(image));
    drop(context);
    Some(Frame { width: w, height: h, rgba })
}

/// AVAssetImageGenerator reads a file URL, not memory: the bytes go to a private temp file that is removed before this returns.
// shortcut: a plaintext file lives for the length of one decode; an AVAssetResourceLoader over the in-memory bytes would avoid it, do that if the no-plaintext rule must hold here too.
#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) fn first_frame(file: &[u8], dir: &std::path::Path) -> Option<Vec<u8>> {
    use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
    use objc2_core_foundation::CGSize;
    use objc2_core_media::CMTime;
    use objc2_foundation::{NSString, NSURL};
    use std::{io::Write, sync::atomic::{AtomicU64, Ordering}};

    static NAMES: AtomicU64 = AtomicU64::new(0);
    // VP8 has no system decoder: its pictures come straight from libvpx.
    #[cfg(feature = "vp8")]
    if crate::video_webm::is_vp8(file) {
        return poster(crate::video_webm::vp8_pictures(file, &[0, 1_000_000_000, 2_000_000_000, 4_000_000_000]).into_iter().map(fit));
    }
    // A WebM is repacked as MP4 first (`video_webm`); what cannot be has no poster.
    let (file, _) = crate::video_webm::playable(file.into(), &Default::default(), false)?;
    // QuickTime brand «qt  » at byte 8, anything else MP4 (AVFoundation picks the container by the extension).
    let ext = if file.get(8..12) == Some(b"qt  ") { "mov" } else { "mp4" };
    let path = dir.join(format!("poster-{}-{}.{ext}", std::process::id(), NAMES.fetch_add(1, Ordering::Relaxed)));
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let mut temp = crate::fsx::private_file(std::fs::OpenOptions::new().write(true).create_new(true))
        .open(&path).ok()?;
    let _remove = Remove(path);
    temp.write_all(&file).ok()?;

    unsafe {
        let url = NSURL::fileURLWithPath(&NSString::from_str(_remove.0.to_str()?));
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(CGSize::new(SIDE as f64, SIDE as f64));
        // Exact times (the default tolerance snaps every request to the first keyframe) and the first one that is not a fade-in black.
        generator.setRequestedTimeToleranceBefore(CMTime::new(0, 1));
        generator.setRequestedTimeToleranceAfter(CMTime::new(0, 1));
        poster([1, 10, 20, 40].into_iter().filter_map(|tenths| {
            #[allow(deprecated)] // the async API needs a block and a runtime hop for one still
            let image = generator.copyCGImageAtTime_actualTime_error(CMTime::new(tenths, 10), std::ptr::null_mut()).ok()?;
            picture_of(&image, SIDE)
        }))
    }
}

#[cfg(all(test, any(target_os = "ios", target_os = "macos")))]
pub(crate) fn test_first_frame(file: &[u8]) -> Option<Vec<u8>> {
    let root = std::env::temp_dir().join(format!("gnobbi-poster-test-{}", std::process::id()));
    match crate::fsx::create_private_dir(&root) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(_) => return None,
    }
    let result = first_frame(file, &root);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    std::fs::remove_dir(&root).unwrap();
    result
}

/// The tests that run the system decoder use one isolated directory at a time.
#[cfg(test)]
pub(crate) static REAL_DECODER: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, light: u8) -> Frame {
        Frame { width: w, height: h, rgba: [light, light, light, 255].repeat(w * h) }
    }

    fn lit(png: &[u8]) -> u8 {
        image::load_from_memory(png).unwrap().into_rgba8().get_pixel(0, 0).0[0]
    }

    #[test]
    fn the_poster_is_the_first_lit_picture_else_the_brightest_and_decoding_stops_there() {
        let seen = std::cell::Cell::new(0);
        let frames = [10u8, 20, 100, 200].map(|l| flat(4, 4, l)).into_iter().inspect(|_| seen.set(seen.get() + 1));
        assert_eq!(lit(&poster(frames).unwrap()), 100);
        assert_eq!(seen.get(), 3, "the picture after the lit one is never taken");
        assert_eq!(lit(&poster([5u8, 20, 9].map(|l| flat(2, 2, l)).into_iter()).unwrap()), 20, "all dark: the brightest");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_installed_linux_decoder_gives_a_poster_scaled_to_the_bubble() {
        // Only the clip this test names decodes: the junk other tests feed `first_frame` stays `None` whatever runs first.
        set_linux_decoder(|file| (file == b"clip").then(|| flat(1280, 640, 90)));
        assert!(first_frame(b"junk").is_none());
        let png = first_frame(b"clip").unwrap();
        assert_eq!(image::load_from_memory(&png).unwrap().into_rgba8().dimensions(), (SIDE as u32, SIDE as u32 / 2));
    }

    #[test]
    fn a_poster_needs_a_picture_of_a_usable_size() {
        assert!(poster(std::iter::empty()).is_none());
        let bad = [flat(0, 4, 90), flat(SIDE + 1, 2, 90), Frame { width: 2, height: 2, rgba: vec![0; 3] }];
        assert!(poster(bad.into_iter()).is_none());
        let big = poster([flat(SIDE, 2, 0), flat(2, SIDE, 90)].into_iter()).unwrap();
        assert_eq!(image::load_from_memory(&big).unwrap().into_rgba8().dimensions(), (2, SIDE as u32));
    }
}

#[cfg(all(test, any(target_os = "ios", target_os = "macos")))]
mod apple_tests {
    #[test]
    fn the_system_decodes_a_lit_first_frame_of_an_mp4_and_leaves_no_file() {
        let _one = super::REAL_DECODER.lock().unwrap_or_else(|e| e.into_inner());
        let png = super::test_first_frame(include_bytes!("../tests/fixtures/red.mp4")).expect("a frame");
        let frame = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(frame.dimensions(), (64, 48));
        let [r, g, b, a] = frame.get_pixel(32, 24).0;
        assert!(r > 200 && g < 60 && b < 60 && a == 255, "red clip: {r} {g} {b} {a}");
        // one keyframe at 0 (black for 1 s), then red: the default generator tolerance returns the black keyframe for any time.
        let png = super::test_first_frame(include_bytes!("../tests/fixtures/fade.mp4")).expect("a frame");
        let [r, g, b, _] = image::load_from_memory(&png).unwrap().into_rgba8().get_pixel(32, 24).0;
        assert!(r > 200 && g < 60 && b < 60, "a clip fading in from black gets a lit frame: {r} {g} {b}");
        assert!(super::test_first_frame(b"not a video at all").is_none());
        // WebM: repacked for AVFoundation; a codec without a system decoder has no poster.
        let webm = super::test_first_frame(include_bytes!("../tests/fixtures/vp9_opus.webm"));
        if cfg!(target_abi = "sim") {
            assert!(webm.is_none());
        } else {
            let [r, g, b, _] = image::load_from_memory(&webm.expect("a VP9 frame")).unwrap().into_rgba8().get_pixel(160, 120).0;
            assert!(r > 200 && g < 60 && b < 60, "red webm: {r} {g} {b}");
        }
        let vp8 = super::test_first_frame(include_bytes!("../tests/fixtures/vp8_alpha.webm"));
        if cfg!(feature = "vp8") {
            let [r, g, b, _] = image::load_from_memory(&vp8.expect("a VP8 frame")).unwrap().into_rgba8().get_pixel(80, 60).0;
            assert!(r > 200 && g < 60 && b < 60, "red VP8: {r} {g} {b}");
        } else {
            assert!(vp8.is_none());
        }
    }
}
