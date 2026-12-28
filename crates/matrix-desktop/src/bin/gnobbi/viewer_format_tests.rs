//! The debug label of the viewer: format, codecs, pixels and weight under the top right buttons.
use super::*;
use eframe::egui::{Rect, Shape, pos2, vec2};

const WINDOWS: [(f32, f32, bool); 2] = [(436., 800., true), (1280., 800., false)];

fn jpeg() -> MediaFormat { MediaFormat { mime: Some("image/jpeg"), size: Some((1920, 1080)), bytes: 250_880, ..Default::default() } }
fn mp4() -> MediaFormat { MediaFormat { mime: Some("video/mp4"), video: Some("H.264".into()), audio: Some("mp4a".into()), size: Some((1280, 720)), bytes: 3_355_443 } }

/// The texts painted by the viewer after a few frames, with where they are.
fn painted(v: &mut Viewer, (w, h, touch): (f32, f32, bool)) -> Vec<(String, Rect)> {
    crate::mobile::FORCE_TOUCH.set(touch);
    let ctx = crate::icons::test_context();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
    let tex = ctx.load_texture("media", egui::ColorImage::filled([160, 90], egui::Color32::GRAY), Default::default());
    let mut shapes = Vec::new();
    for time in 0..3 {
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(w, h))), time: Some(f64::from(time)), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), Some(&tex), &[], None); });
        out.textures_delta.clear();
        shapes = out.shapes;
    }
    crate::mobile::FORCE_TOUCH.set(false);
    fn texts(s: Shape, into: &mut Vec<(String, Rect)>) {
        match s {
            Shape::Vec(v) => v.into_iter().for_each(|s| texts(s, into)),
            Shape::Text(t) => into.push((t.galley.text().to_owned(), t.visual_bounding_rect())),
            _ => {}
        }
    }
    let mut out = Vec::new();
    shapes.into_iter().for_each(|c| texts(c.shape, &mut out));
    out
}

fn label(painted: &[(String, Rect)]) -> Option<&(String, Rect)> {
    painted.iter().find(|(t, _)| ["image/", "video/", "application/"].iter().any(|k| t.starts_with(k)))
}

fn viewer(video: bool, debug: Option<Option<MediaFormat>>) -> Viewer {
    let mut v = Viewer::new(EventId::new("$secret-id"), video, "private-name.png".into());
    v.set_debug(debug);
    v
}

#[test]
fn with_debug_off_there_is_no_label() {
    for window in WINDOWS {
        let mut v = viewer(false, None);
        v.failed = true;
        let out = painted(&mut v, window);
        assert!(label(&out).is_none(), "{out:?}");
    }
}

#[test]
fn a_picture_says_its_mime_pixels_and_weight_under_the_top_right_buttons() {
    for window in WINDOWS {
        let out = painted(&mut viewer(false, Some(Some(jpeg()))), window);
        let (text, rect) = label(&out).unwrap_or_else(|| panic!("no label at {window:?}: {out:?}"));
        assert_eq!(text, "image/jpeg\n1920×1080 · 245 KB");
        assert!(rect.right() > window.0 - 24. && rect.right() <= window.0, "{rect:?}");
        assert!(rect.top() > crate::metrics::button() + 8. && rect.top() < 140., "{rect:?}");
    }
}

#[test]
fn a_video_says_its_container_and_codecs() {
    for window in WINDOWS {
        let out = painted(&mut viewer(true, Some(Some(mp4()))), window);
        let (text, _) = label(&out).unwrap_or_else(|| panic!("no label at {window:?}: {out:?}"));
        assert_eq!(text, "video/mp4\nH.264 · mp4a\n1280×720 · 3.2 MB");
    }
}

/// A failed item keeps what was recognised, below the error line; bytes of no known kind say so. No name, no id.
#[test]
fn a_failed_open_keeps_the_label() {
    for window in WINDOWS {
        for (format, expected) in [(Some(jpeg()), "image/jpeg\n1920×1080 · 245 KB"), (Some(MediaFormat { bytes: 20, ..Default::default() }), "application/octet-stream\n20 B")] {
            let mut v = viewer(false, Some(format));
            v.failed = true;
            let out = painted(&mut v, window);
            let (text, rect) = label(&out).unwrap_or_else(|| panic!("no label at {window:?}: {out:?}"));
            assert_eq!(text, expected);
            let (_, error) = out.iter().find(|(t, _)| t.contains("Cannot open")).expect("error line");
            assert!(!rect.expand(4.).intersects(*error), "label {rect:?} over the error {error:?}");
            assert!(!text.contains("secret") && !text.contains("private"));
        }
    }
}

/// No byte came (the download failed or was refused): there is no format to say.
#[test]
fn a_failure_with_no_bytes_has_no_label() {
    let mut v = viewer(false, Some(None));
    v.failed = true;
    let out = painted(&mut v, WINDOWS[0]);
    assert!(label(&out).is_none(), "{out:?}");
}

/// The label is for diagnosis: it stays when the controls put themselves away.
#[test]
fn the_label_stays_with_the_controls_hidden() {
    for window in WINDOWS {
        let mut v = viewer(false, Some(Some(jpeg())));
        v.bare = true;
        let out = painted(&mut v, window);
        assert!(v.bare, "{out:?}");
        assert!(label(&out).is_some(), "no label at {window:?}: {out:?}");
    }
}

/// Nothing known yet (still loading): no label rather than a wrong one.
#[test]
fn while_loading_there_is_no_label() {
    let out = painted(&mut viewer(false, Some(None)), WINDOWS[1]);
    assert!(label(&out).is_none(), "{out:?}");
}
