//! The debug label of the viewer: format, codecs, pixels and weight at the top right, on the buttons' row; it fades with them.
use super::*;
use eframe::egui::{Rect, Shape, pos2, vec2};

const WINDOWS: [(f32, f32, bool); 2] = [(436., 800., true), (1280., 800., false)];

fn jpeg() -> MediaFormat { MediaFormat { mime: Some("image/jpeg"), size: Some((1920, 1080)), bytes: 250_880, ..Default::default() } }
fn mp4() -> MediaFormat { MediaFormat { mime: Some("video/mp4"), video: Some("H.264".into()), audio: Some("mp4a".into()), size: Some((1280, 720)), bytes: 3_355_443 } }

/// What a frame painted: the texts, and the black boxes (the label's and the discs') with their opacity.
#[derive(Default)]
struct Painted { texts: Vec<(String, Rect)>, boxes: Vec<(Rect, u8)> }

/// A viewer window driven frame by frame.
struct Stage { ctx: egui::Context, tex: egui::TextureHandle, size: (f32, f32), touch: bool }

impl Stage {
    fn new((w, h, touch): (f32, f32, bool)) -> Self {
        let ctx = crate::icons::test_context();
        crate::mobile::FORCE_TOUCH.set(touch);
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let tex = ctx.load_texture("media", egui::ColorImage::filled([160, 90], egui::Color32::GRAY), Default::default());
        Self { ctx, tex, size: (w, h), touch }
    }

    fn frame(&self, v: &mut Viewer, time: f64) -> Painted {
        crate::mobile::FORCE_TOUCH.set(self.touch);
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(self.size.0, self.size.1))), time: Some(time), ..Default::default() };
        let mut out = self.ctx.run_ui(raw, |ui| { v.show(ui.ctx(), Some(&self.tex), &[], None); });
        out.textures_delta.clear();
        crate::mobile::FORCE_TOUCH.set(false);
        fn walk(s: Shape, into: &mut Painted) {
            match s {
                Shape::Vec(v) => v.into_iter().for_each(|s| walk(s, into)),
                Shape::Text(t) => into.texts.push((t.galley.text().to_owned(), t.visual_bounding_rect())),
                Shape::Rect(r) if r.fill.r() == 0 && r.fill.g() == 0 && r.fill.b() == 0 && r.fill.a() > 0 => into.boxes.push((r.rect, r.fill.a())),
                _ => {}
            }
        }
        let mut painted = Painted::default();
        out.shapes.into_iter().for_each(|c| walk(c.shape, &mut painted));
        painted
    }

    /// Frames at 0, 1 and 2 s: everything faded in, nothing idle yet.
    fn settle(&self, v: &mut Viewer) -> Painted {
        self.frame(v, 0.);
        self.frame(v, 1.);
        self.frame(v, 2.)
    }
}

impl Painted {
    /// The box behind the label and its opacity.
    fn tag(&self) -> Option<(Rect, u8)> {
        let (_, text) = label(&self.texts)?;
        self.boxes.iter().find(|(r, _)| r.expand(1.).contains_rect(*text)).copied()
    }

    /// The buttons' dark discs, the ones in the top `below` points.
    fn discs(&self, below: f32) -> Vec<(Rect, u8)> {
        let side = self.boxes.iter().filter(|(r, _)| r.top() < below && (r.width() - r.height()).abs() < 0.5).copied();
        side.collect()
    }
}

fn painted(v: &mut Viewer, window: (f32, f32, bool)) -> Vec<(String, Rect)> {
    Stage::new(window).settle(v).texts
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
fn a_picture_says_its_mime_pixels_and_weight_at_the_top_right() {
    for window in WINDOWS {
        let out = painted(&mut viewer(false, Some(Some(jpeg()))), window);
        let (text, rect) = label(&out).unwrap_or_else(|| panic!("no label at {window:?}: {out:?}"));
        assert_eq!(text, "image/jpeg\n1920×1080 · 245 KB");
        assert!(rect.right() > window.0 - 24. && rect.right() <= window.0 && rect.top() < 140., "{rect:?}");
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

/// A touch screen keeps its buttons on the left: the label takes the same row, top with top, as far from the right edge as
/// the first button is from the left one. Upright, sideways and tablet, photo and video.
#[test]
fn with_room_the_label_is_on_the_buttons_row() {
    for window in [(436., 800., true), (800., 436., true), (834., 1112., true)] {
        for (video, format) in [(false, jpeg()), (true, mp4())] {
            let stage = Stage::new(window);
            let out = stage.settle(&mut viewer(video, Some(Some(format))));
            let (tag, _) = out.tag().unwrap_or_else(|| panic!("no label at {window:?}"));
            let mut discs = out.discs(100.);
            discs.sort_by(|a, b| a.0.left().total_cmp(&b.0.left()));
            let first = discs.first().map(|d| d.0);
            // A tablet's bar is themed, not on discs: its close icon stands at the same margin.
            let (top, margin) = first.map_or((0., 8.), |d| (d.top(), d.left()));
            assert!((tag.top() - top).abs() < 1., "video {video} at {window:?}: label {tag:?}, buttons {discs:?}");
            assert!((window.0 - tag.right() - margin).abs() < 1. && margin >= 8., "video {video} at {window:?}: label {tag:?}, margin {margin}");
            assert!(discs.iter().all(|d| !d.0.intersects(tag)), "{tag:?} over {discs:?}");
        }
    }
}

/// The close disc holds the desktop's corner, and a narrow (or zoomed) phone has no room left on the row: under them.
#[test]
fn with_no_room_the_label_is_under_the_buttons() {
    for window in [(1280., 800., false), (640., 480., false), (260., 600., true)] {
        for (video, format) in [(false, jpeg()), (true, mp4())] {
            let out = Stage::new(window).settle(&mut viewer(video, Some(Some(format))));
            let (tag, _) = out.tag().unwrap_or_else(|| panic!("no label at {window:?}"));
            let discs: Vec<_> = out.discs(100.).into_iter().filter(|d| d.0 != tag).collect();
            assert!(!discs.is_empty(), "no buttons at {window:?}");
            assert!(discs.iter().all(|d| tag.top() >= d.0.bottom()), "video {video} at {window:?}: label {tag:?}, buttons {discs:?}");
            assert!((window.0 - tag.right() - 8.).abs() < 1. && tag.left() >= 0., "{tag:?} at {window:?}");
        }
    }
}

/// Same timer, same opacity as the other controls: half way both ways, gone when they are.
#[test]
fn the_label_fades_with_the_controls() {
    for window in WINDOWS {
        let stage = Stage::new(window);
        let mut v = viewer(false, Some(Some(jpeg())));
        let full = stage.settle(&mut v);
        let ((tag, tag_full), disc_full) = (full.tag().expect("label"), full.discs(100.)[0].1);
        let ratio = |out: &Painted| {
            let tag = out.tag().expect("label while fading").1;
            let disc = out.discs(100.).into_iter().find(|d| d.0.width() < 100.).expect("a disc while fading").1;
            (f32::from(tag) / f32::from(tag_full), f32::from(disc) / f32::from(disc_full))
        };
        for (bare, from) in [(true, 2.), (false, 6.)] {
            // A frame just before: the fade runs on the frames' clock. The idle count starts over, as after a tap.
            stage.frame(&mut v, from);
            (v.bare, v.active_at) = (bare, None);
            let (t, d) = ratio(&stage.frame(&mut v, from + 0.1));
            assert!(t > 0.02 && t < 0.98 && (t - d).abs() < 0.02, "bare {bare} at {window:?}: label {t}, disc {d} ({tag:?})");
            let end = stage.frame(&mut v, from + 1.);
            assert_eq!(end.tag().map(|t| t.1), (!bare).then_some(tag_full), "bare {bare} at {window:?}");
            assert_eq!(label(&end.texts).is_some(), !bare, "bare {bare} at {window:?}");
        }
    }
}

/// An item that would not open keeps its controls, and so the label.
#[test]
fn a_failed_open_keeps_the_label_with_the_controls_put_away() {
    for window in WINDOWS {
        let mut v = viewer(false, Some(Some(jpeg())));
        (v.bare, v.failed) = (true, true);
        assert!(label(&painted(&mut v, window)).is_some(), "no label at {window:?}");
    }
}

/// Nothing known yet (still loading): no label rather than a wrong one.
#[test]
fn while_loading_there_is_no_label() {
    let out = painted(&mut viewer(false, Some(None)), WINDOWS[1]);
    assert!(label(&out).is_none(), "{out:?}");
}
