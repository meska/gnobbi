//! Layout of the media viewer, read as the screen reader and the painter see it: no «Open» button, the «N / total» counter
//! bottom left on the same line as the download icon bottom right (same dark disc, white ink), nothing of the two over the
//! play disc, the transfer bar or the stepping buttons. Child module of `viewer` (reads its private items).
use super::*;
use eframe::egui::{pos2, vec2, Rect, Shape};

const SIZES: [(f32, f32); 3] = [(1280., 800.), (436., 800.), (320., 640.)];

/// One node of the viewer's accessibility tree: (role, name, rect), named or not.
type Node = (egui::accesskit::Role, String, Rect);

fn items() -> Vec<Item> {
    (0..5).map(|i| Item { id: EventId::new(format!("$m{i}")), video: i == 1 || i == 4, name: format!("m{i}") }).collect()
}

/// The viewer on item `at` of five, settled (the fade-in over) at `size`; `touch` picks phone or desktop, `transfer` the progress of an opening video.
/// Returns the accessibility nodes and the painted shapes (flattened) of the last frame.
fn draw(touch: bool, size: (f32, f32), at: usize, opening: bool) -> (Vec<Node>, Vec<Shape>) {
    crate::mobile::FORCE_TOUCH.set(touch);
    let ctx = crate::icons::test_context();
    ctx.enable_accesskit();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
    let items = items();
    let mut v = Viewer::new(items[at].id.clone(), items[at].video, items[at].name.clone());
    v.opening = opening;
    let mut last = None;
    for k in 0..6 {
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(size.0, size.1))), time: Some(k as f64 * 0.2), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), None, &items, opening.then_some((50, Some(100)))); });
        out.textures_delta.clear();
        last = Some(out);
    }
    crate::mobile::FORCE_TOUCH.set(false);
    let out = last.unwrap();
    let nodes = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter_map(|(_, n)| {
        let b = n.bounds()?;
        Some((n.role(), n.label().or(n.value()).unwrap_or_default().to_owned(), Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))))
    }).collect();
    fn flat(s: Shape, into: &mut Vec<Shape>) { if let Shape::Vec(v) = s { v.into_iter().for_each(|s| flat(s, into)); } else { into.push(s); } }
    let mut shapes = Vec::new();
    out.shapes.into_iter().for_each(|c| flat(c.shape, &mut shapes));
    (nodes, shapes)
}

fn named<'a>(nodes: &'a [Node], name: &str) -> Option<&'a Node> { nodes.iter().find(|n| n.1 == name) }

fn counter(nodes: &[Node], at: usize) -> Rect {
    named(nodes, &format!("{} / 5", at + 1)).unwrap_or_else(|| panic!("no «{} / 5» counter in {nodes:?}", at + 1)).2
}

/// The download icon: «Save as» on the desktop, «Share» on a phone.
fn download(nodes: &[Node], touch: bool) -> Rect {
    let name = i18n::t(if touch { "Share" } else { "Save as" });
    named(nodes, &name).unwrap_or_else(|| panic!("no «{name}» button in {nodes:?}")).2
}

#[test]
fn no_open_button_for_images_or_videos_on_any_screen() {
    for touch in [false, true] {
        for (size, at) in SIZES.into_iter().flat_map(|s| [(s, 0), (s, 1)]) {
            let (nodes, _) = draw(touch, size, at, false);
            let open: Vec<_> = nodes.iter().filter(|n| n.1 == i18n::t("Open")).collect();
            assert!(open.is_empty(), "«Open» present (touch={touch}, {size:?}, video={}): {open:?}", at == 1);
        }
    }
}

#[test]
fn the_counter_sits_bottom_left_level_with_the_download_icon_bottom_right() {
    for (size, at) in SIZES.into_iter().flat_map(|s| [(s, 0), (s, 2), (s, 4)]) {
        // The download icon is bottom right on the desktop; the counter is bottom left on both.
        let (nodes, _) = draw(false, size, at, false);
        let (c, d) = (counter(&nodes, at), download(&nodes, false));
        assert!(c.center().x < size.0 / 2., "counter not on the left at {size:?}: {c:?}");
        assert!(c.min.x <= 16., "counter not anchored to the left edge at {size:?}: {c:?}");
        assert!(c.center().y > size.1 * 0.8, "counter not at the bottom at {size:?}: {c:?} in a window {size:?}");
        assert!(d.center().x > size.0 / 2. && d.center().y > size.1 * 0.8, "download not bottom right at {size:?}: {d:?}");
        assert!((c.center().y - d.center().y).abs() <= 1.5, "counter {c:?} and download {d:?} not on one line at {size:?}");
    }
}

#[test]
fn the_counter_is_bottom_left_on_a_phone_too() {
    for (size, at) in SIZES.into_iter().flat_map(|s| [(s, 0), (s, 2)]) {
        let (nodes, _) = draw(true, size, at, false);
        let c = counter(&nodes, at);
        assert!(c.center().x < size.0 / 2. && c.min.x <= 16., "counter not bottom left on a phone at {size:?}: {c:?}");
        assert!(c.center().y > size.1 * 0.8, "counter not at the bottom on a phone at {size:?}: {c:?}");
    }
}

#[test]
fn the_counter_has_the_same_discreet_dark_disc_as_the_download_icon() {
    let (nodes, shapes) = draw(false, (1280., 800.), 2, false);
    let (c, d) = (counter(&nodes, 2), download(&nodes, false));
    // The download disc: a black translucent rounded rect around its icon; the counter must sit on one of the same kind and fill.
    let disc = |around: Rect| shapes.iter().find_map(|s| match s {
        Shape::Rect(r) if r.rect.contains_rect(around.shrink(1.)) && r.fill.r() == 0 && r.fill.a() > 0 && r.fill.a() < 255 => Some((r.rect, r.fill, r.corner_radius)),
        _ => None,
    });
    let (dd, cd) = (disc(d).expect("download disc"), disc(c).unwrap_or_else(|| panic!("no translucent dark disc behind the counter {c:?}")));
    assert_eq!(cd.1, dd.1, "counter disc fill differs from the download disc");
    assert_eq!(cd.2, dd.2, "counter disc rounding differs from the download disc");
    assert!((cd.0.height() - dd.0.height()).abs() <= 1., "counter disc {:?} not as tall as the download disc {:?}", cd.0, dd.0);
    let ink = shapes.iter().find_map(|s| match s { Shape::Text(t) if t.galley.text() == "3 / 5" => Some(t.override_text_color.unwrap_or(t.fallback_color)), _ => None }).expect("painted counter text");
    assert_eq!(ink, egui::Color32::WHITE, "counter ink is not white like the download icon");
}

#[test]
fn counter_and_download_never_cover_the_video_controls_or_each_other() {
    for touch in [false, true] {
        for size in SIZES {
            // A video being opened: play disc gone, transfer bar showing, stepping buttons both sides.
            let (nodes, _) = draw(touch, size, 1, true);
            let (c, d) = (counter(&nodes, 1), download(&nodes, touch));
            assert!(!c.intersects(d), "counter {c:?} over download {d:?} (touch={touch}, {size:?})");
            let controls: Vec<_> = nodes.iter()
                .filter(|n| n.0 == egui::accesskit::Role::ProgressIndicator || n.0 == egui::accesskit::Role::Slider || n.1 == i18n::t("Previous") || n.1 == i18n::t("Next"))
                .collect();
            assert!(controls.iter().any(|n| n.0 == egui::accesskit::Role::ProgressIndicator), "no transfer bar while opening, to test against: {nodes:?}");
            for n in controls {
                assert!(!c.intersects(n.2) && !(touch == false && d.intersects(n.2)), "{n:?} overlapped by counter {c:?} / download {d:?} (touch={touch}, {size:?})");
            }
            // And when the video waits for a tap, not over the play disc in the middle.
            let (nodes, _) = draw(touch, size, 1, false);
            let (c, d) = (counter(&nodes, 1), download(&nodes, touch));
            let play = Rect::from_center_size(pos2(size.0 / 2., size.1 / 2.), vec2(crate::mobile::target(56.), crate::mobile::target(56.)));
            assert!(!c.intersects(play) && !d.intersects(play), "play disc {play:?} overlapped by counter {c:?} / download {d:?} (touch={touch}, {size:?})");
        }
    }
}

#[test]
fn playing_controls_do_not_overlap_counter() {
    for touch in [false, true] {
        crate::mobile::FORCE_TOUCH.set(touch);
        for size in SIZES {
            for state in [PlayerState::Playing, PlayerState::Paused] {
                let ctx = crate::icons::test_context();
                ctx.enable_accesskit();
                let items = items();
                let mut v = Viewer::new(items[1].id.clone(), true, "video".into());
                v.apple_controls = true;
                v.set_video(Some((None, matrix_desktop::video_player::FullscreenView { state, muted: false, volume: 100, position: 2., duration: 10. })));
                let mut out = None;
                for k in 0..3 {
                    let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(size.0, size.1))), time: Some(k as f64 * 0.05), ..Default::default() };
                    let mut frame = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), None, &items, None); });
                    frame.textures_delta.clear();
                    out = Some(frame);
                }
                let nodes: Vec<Node> = out.unwrap().platform_output.accesskit_update.unwrap().nodes.into_iter().filter_map(|(_, n)| {
                    let b = n.bounds()?;
                    Some((n.role(), n.label().or(n.value()).unwrap_or_default().to_owned(), Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))))
                }).collect();
                let c = counter(&nodes, 1);
                for label in [if state == PlayerState::Playing { "Pause" } else { "Play" }, "Mute", "Fullscreen"] {
                    let rect = named(&nodes, i18n::t(label)).expect(label).2;
                    assert!(!c.intersects(rect), "{state:?} {size:?} touch={touch}: counter {c:?} overlaps {label} {rect:?}");
                }
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }
}

#[test]
fn player_buttons_and_seek_work_with_counter_present() {
    for touch in [false, true] {
        crate::mobile::FORCE_TOUCH.set(touch);
        for size in SIZES {
            for state in [PlayerState::Playing, PlayerState::Paused] {
                let items = items();
                let make = || {
                    let mut v = Viewer::new(items[1].id.clone(), true, "video".into());
                    v.apple_controls = true;
                    v.set_video(Some((None, matrix_desktop::video_player::FullscreenView { state, muted: false, volume: 100, position: 2., duration: 10. })));
                    v
                };
                for (label, expected) in [(if state == PlayerState::Playing { "Pause" } else { "Play" }, Control::TogglePlay), ("Mute", Control::ToggleMute)] {
                    let mut v = make();
                    let mut got = Vec::new();
                    crate::media_cards::probe::press(vec2(size.0, size.1), Some(i18n::t(label)), |ui| {
                        v.show(ui.ctx(), None, &items, None);
                        got.extend(v.take_controls());
                    });
                    assert_eq!(got, vec![expected], "{size:?} {state:?} {label}");
                }
                let mut v = make();
                let bounds = crate::media_cards::probe::bounds(vec2(size.0, size.1), |ui| { v.show(ui.ctx(), None, &items, None); });
                let toggle = bounds.iter().find(|b| b.1 == i18n::t(if state == PlayerState::Playing { "Pause" } else { "Play" })).unwrap().2;
                let mute = bounds.iter().find(|b| b.1 == i18n::t("Mute")).unwrap().2;
                let at = pos2((toggle.right() + mute.left()) / 2., toggle.center().y);
                let ctx = crate::icons::test_context();
                for (step, events) in [vec![], vec![], vec![egui::Event::PointerMoved(at)], vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }], vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]].into_iter().enumerate() {
                    let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(size.0, size.1))), time: Some(step as f64 * 0.1), events, ..Default::default() };
                    let mut out = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), None, &items, None); });
                    out.textures_delta.clear();
                }
                assert!(v.take_controls().iter().any(|c| matches!(c, Control::Seek(s) if *s > 0. && *s < 10.)), "seek {size:?} {state:?}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }
}

// Non-regression: stepping, closing and downloading keep answering as before.

/// The actions `show` returns while the button called `label` is pressed (desktop or phone), the viewer being on item 2 of 5.
fn pressed(touch: bool, label: &str) -> Vec<&'static str> {
    crate::mobile::FORCE_TOUCH.set(touch);
    let items = items();
    let mut v = Viewer::new(items[2].id.clone(), false, "m2".into());
    v.original = Some(crate::icons::test_context().load_texture("full", egui::ColorImage::filled([4, 4], egui::Color32::GRAY), Default::default())); // Share needs the full picture
    let mut got = Vec::new();
    crate::media_cards::probe::press(vec2(1280., 800.), Some(label), |ui| {
        got.push(match v.show(ui.ctx(), None, &items, None) {
            Action::Go(i) if i.id == items[1].id => "previous",
            Action::Go(i) if i.id == items[3].id => "next",
            Action::Go(_) => "go-elsewhere",
            Action::Close => "close",
            Action::Open => "open",
            Action::Origin => "origin",
            Action::Retry => "retry",
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            Action::SaveAs(n) if n == "m2" => "save-m2",
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            Action::SaveAs(_) => "save-other",
            Action::None => "none",
        });
    });
    crate::mobile::FORCE_TOUCH.set(false);
    got.retain(|a| *a != "none");
    got
}

#[test]
fn previous_next_close_and_download_still_answer() {
    for touch in [false, true] {
        assert_eq!(pressed(touch, &i18n::t("Previous")), ["previous"], "touch={touch}");
        assert_eq!(pressed(touch, &i18n::t("Next")), ["next"], "touch={touch}");
        assert_eq!(pressed(touch, &i18n::t("Close")), ["close"], "touch={touch}");
    }
    assert_eq!(pressed(false, &i18n::t("Save as")), ["save-m2"]);
    assert_eq!(pressed(true, &i18n::t("Share")), ["open"]);
}

#[test]
fn the_stepping_buttons_stay_at_the_middle_of_the_sides_and_off_the_counter() {
    let (nodes, _) = draw(false, (1280., 800.), 2, false);
    let (p, n, c) = (named(&nodes, &i18n::t("Previous")).unwrap().2, named(&nodes, &i18n::t("Next")).unwrap().2, counter(&nodes, 2));
    assert!(p.center().x < 100. && n.center().x > 1180., "{p:?} {n:?}");
    assert!((p.center().y - 400.).abs() < 40. && (n.center().y - 400.).abs() < 40., "{p:?} {n:?}");
    assert!(!c.intersects(p) && !c.intersects(n));
}

// Phone turned sideways: the media takes the whole height, the controls float over it inside the safe area and a tap hides them.

const WIDE: (f32, f32) = (874., 402.);

fn safe() -> Rect { Rect::from_min_max(pos2(62., 0.), pos2(874. - 62., 402. - 21.)) }

/// A viewer on a touch screen, driven frame by frame; `size` of the window, `media` the pixels of the picture.
struct Phone { ctx: egui::Context, v: Viewer, size: (f32, f32), tex: egui::TextureHandle, time: f64, last: Vec<egui::epaint::ClippedShape> }

impl Phone {
    fn new(size: (f32, f32), at: usize, media: [usize; 2]) -> Self {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let items = items();
        let tex = ctx.load_texture("media", egui::ColorImage::filled(media, egui::Color32::GRAY), Default::default());
        let v = Viewer::new(items[at].id.clone(), items[at].video, items[at].name.clone());
        let mut p = Self { ctx, v, size, tex, time: 0., last: Vec::new() };
        p.frame(vec![]);
        p.frame(vec![]);
        p
    }

    fn playing(mut self) -> Self {
        self.v.apple_controls = true;
        self.v.set_video(Some((None, matrix_desktop::video_player::FullscreenView { state: PlayerState::Playing, muted: false, volume: 100, position: 2., duration: 10. })));
        self.frame(vec![]);
        self
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> (Vec<Node>, Vec<Shape>) {
        self.time += 0.1;
        let turned = self.size.0 > self.size.1;
        let insets = egui::epaint::MarginF32 { left: if turned { 62. } else { 0. }, right: if turned { 62. } else { 0. }, top: if turned { 0. } else { 62. }, bottom: if turned { 21. } else { 34. } };
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(self.size.0, self.size.1))), safe_area_insets: Some(egui::SafeAreaInsets(insets)), time: Some(self.time), events, ..Default::default() };
        let (v, tex, items) = (&mut self.v, &self.tex, items());
        let mut out = self.ctx.run_ui(raw, |ui| { v.show(ui.ctx(), Some(tex), &items, None); });
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter_map(|(_, n)| {
            let b = n.bounds()?;
            Some((n.role(), n.label().or(n.value()).unwrap_or_default().to_owned(), Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))))
        }).collect();
        fn flat(s: Shape, into: &mut Vec<Shape>) { if let Shape::Vec(v) = s { v.into_iter().for_each(|s| flat(s, into)); } else { into.push(s); } }
        let mut shapes = Vec::new();
        self.last = out.shapes.clone();
        out.shapes.into_iter().for_each(|c| flat(c.shape, &mut shapes));
        (nodes, shapes)
    }

    /// The last frame's top-level shapes with their clip.
    fn clipped(&mut self) -> Vec<egui::epaint::ClippedShape> {
        self.frame(vec![]);
        self.last.clone()
    }

    /// A tap on an empty spot of the picture, long after the last one (never a double tap).
    fn tap(&mut self) -> (Vec<Node>, Vec<Shape>) {
        let at = pos2(self.size.0 * 0.3, self.size.1 * 0.4);
        self.time += 1.;
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(at), button(true)]);
        self.frame(vec![button(false)]);
        self.frame(vec![egui::Event::PointerGone]);
        self.frame(vec![])
    }

    fn picture(&mut self) -> Rect {
        let id = self.tex.id();
        self.frame(vec![]).1.iter().find(|s| s.texture_id() == id).expect("picture painted").visual_bounding_rect()
    }
}

impl Drop for Phone {
    fn drop(&mut self) { crate::mobile::FORCE_TOUCH.set(false); }
}

const CONTROLS: [&str; 8] = ["Close", "Share", "Message", "Previous", "Next", "Pause", "Mute", "Fullscreen"];

fn close_to(a: Rect, b: Rect) -> bool { (a.min - b.min).length() < 1.5 && (a.max - b.max).length() < 1.5 }

#[test]
fn a_sideways_phone_gives_the_media_the_whole_height_without_cropping() {
    for at in [0, 1] {
        // 16:9, 4:3 and tall media fill the height; a very wide one fills the width between the notch sides.
        for (media, expected) in [
            ([1600, 900], vec2(402. * 16. / 9., 402.)),
            ([800, 600], vec2(536., 402.)),
            ([900, 1600], vec2(402. * 9. / 16., 402.)),
            ([2000, 600], vec2(750., 225.)),
        ] {
            let got = Phone::new(WIDE, at, media).picture();
            let want = Rect::from_center_size(pos2(437., 201.), expected);
            assert!(close_to(got, want), "item {at} {media:?}: {got:?}, want {want:?}");
        }
    }
}

#[test]
fn nothing_clips_the_media_or_the_backdrop_to_the_safe_area_sideways() {
    let mut p = Phone::new(WIDE, 0, [800, 600]);
    let window = Rect::from_min_size(pos2(0., 0.), vec2(WIDE.0, WIDE.1));
    let (id, picture) = (p.tex.id(), p.picture());
    let shapes = p.clipped();
    let clip = shapes.iter().find(|s| s.shape.texture_id() == id).expect("picture painted").clip_rect;
    assert!(clip.expand(0.5).contains_rect(picture), "picture {picture:?} cut by {clip:?}");
    let fill = p.ctx.global_style().visuals.panel_fill;
    assert!(shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.fill == fill && r.rect.contains_rect(window) && s.clip_rect.contains_rect(window))), "backdrop does not cover the screen");
}

#[test]
fn the_controls_float_over_the_media_inside_the_safe_area_on_dark_discs() {
    let mut p = Phone::new(WIDE, 1, [1600, 900]).playing();
    let (nodes, shapes) = p.frame(vec![]);
    for label in CONTROLS {
        let r = named(&nodes, i18n::t(label)).unwrap_or_else(|| panic!("no «{label}»: {nodes:?}")).2;
        assert!(safe().expand(0.5).contains_rect(r), "{label} {r:?} outside the safe area");
        assert!(r.width() >= 43.5 && r.height() >= 43.5, "{label} {r:?} too small for a finger");
        if !matches!(label, "Previous" | "Next") {
            assert!(shapes.iter().any(|s| matches!(s, Shape::Rect(d) if d.fill.r() == 0 && d.fill.a() >= OVERLAY_ALPHA && close_to(d.rect, r))), "no dark disc under {label}");
        }
    }
    let c = counter(&nodes, 1);
    assert!(safe().contains_rect(c), "counter {c:?}");
}

/// WCAG contrast of two opaque grays.
fn contrast(a: f32, b: f32) -> f32 {
    let l = |v: f32| { let c = v / 255.; if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) } };
    (l(a.max(b)) + 0.05) / (l(a.min(b)) + 0.05)
}

#[test]
fn the_position_bar_reads_on_light_and_dark_video() {
    let mut p = Phone::new(WIDE, 1, [1600, 900]).playing();
    let (_, shapes) = p.frame(vec![]);
    // The 6 px bars in paint order: what is left to play, then what was played.
    let bars: Vec<_> = shapes.iter().filter_map(|s| match s { Shape::Rect(r) if r.rect.height() == 6. => Some(r), _ => None }).collect();
    let [track, filled] = bars[..] else { panic!("expected the track and its filled part: {bars:?}") };
    let veil = shapes.iter().find_map(|s| match s {
        Shape::Rect(r) if r.rect.height() > 6. && r.rect.contains_rect(track.rect.expand(2.)) && r.fill.r() == 0 && r.fill.a() > 0 => Some(r.fill),
        _ => None,
    }).expect("no dark veil under the position bar");
    // Premultiplied colour over an opaque gray.
    let over = |top: egui::Color32, under: f32| f32::from(top.r()) + under * (1. - f32::from(top.a()) / 255.);
    for video in [0., 245., 255.] {
        let ground = over(veil, video);
        let (rest, done) = (over(track.fill, ground), over(filled.fill, over(track.fill, ground)));
        assert!(contrast(rest, ground) >= 3., "video {video}: bar left to play {:.2}:1", contrast(rest, ground));
        assert!(contrast(done, rest) >= 3., "video {video}: played part {:.2}:1", contrast(done, rest));
    }
}

#[test]
fn a_tap_hides_the_controls_of_a_sideways_phone_and_the_next_one_brings_them_back() {
    let mut p = Phone::new(WIDE, 1, [1600, 900]).playing();
    let before = p.picture();
    let (nodes, _) = p.tap();
    for label in CONTROLS {
        assert!(named(&nodes, i18n::t(label)).is_none(), "«{label}» still there: {nodes:?}");
    }
    assert!(named(&nodes, "2 / 5").is_none(), "counter still there");
    assert!(p.v.take_controls().is_empty(), "the tap that hides does not pause");
    assert!(close_to(p.picture(), before), "the media does not move");
    // The next item keeps them hidden, as Telegram does.
    p.v.go(&items()[2]);
    p.frame(vec![]);
    assert!(named(&p.frame(vec![]).0, i18n::t("Close")).is_none(), "stepping must not bring the controls back");
    let (nodes, _) = p.tap();
    for label in ["Close", "Share", "Previous", "Next"] {
        assert!(named(&nodes, i18n::t(label)).is_some(), "«{label}» not back: {nodes:?}");
    }
    assert!(named(&nodes, "3 / 5").is_some());
}

#[test]
fn a_paused_video_still_resumes_from_the_play_disc_sideways() {
    let mut p = Phone::new(WIDE, 1, [1600, 900]).playing();
    p.v.set_video(Some((None, matrix_desktop::video_player::FullscreenView { state: PlayerState::Paused, muted: false, volume: 100, position: 2., duration: 10. })));
    p.frame(vec![]);
    let at = pos2(437., 201.);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    p.frame(vec![egui::Event::PointerMoved(at), button(true)]);
    let (nodes, _) = p.frame(vec![button(false)]);
    assert_eq!(p.v.take_controls(), vec![Control::TogglePlay]);
    assert!(named(&nodes, i18n::t("Close")).is_some(), "resuming does not hide the controls");
}

// Upright too the media takes all the room it can, with the controls over it and a tap hiding them.
#[test]
fn an_upright_phone_floats_the_controls_over_the_media_and_a_tap_hides_them() {
    let mut p = Phone::new((402., 874.), 0, [900, 1950]);
    let picture = p.picture();
    let close = named(&p.frame(vec![]).0, i18n::t("Close")).expect("close").2;
    assert!(picture.top() < close.bottom() && picture.width() >= 401., "bar takes its own strip: picture {picture:?}, close {close:?}");
    let (nodes, _) = p.tap();
    assert!(named(&nodes, i18n::t("Close")).is_none(), "a tap does not hide the controls");
}

#[test]
fn the_autoplay_switch_sits_bottom_right_inside_the_safe_area_and_hides_with_the_controls() {
    for (size, right, bottom) in [((436., 900.), 436., 900. - 34.), ((900., 436.), 900. - 62., 436. - 21.)] {
        let mut p = Phone::new(size, 1, [64, 36]).playing();
        let none = p.frame(vec![]).0;
        assert!(none.iter().all(|n| n.1 != i18n::t("Autoplay")), "no switch outside the Videos tab");
        p.v.set_autoplay(Some(false));
        let nodes = p.frame(vec![]).0;
        let switch = nodes.iter().find(|n| n.1 == i18n::t("Autoplay")).unwrap_or_else(|| panic!("no switch at {size:?}: {nodes:?}")).2;
        assert!(right - switch.right() >= 0. && right - switch.right() <= 16., "{switch:?} {size:?}");
        assert!(bottom - switch.bottom() >= 0. && bottom - switch.bottom() <= 16., "{switch:?} {size:?}");
        assert!(switch.height() >= crate::mobile::target(0.), "touch target {switch:?}");
        for n in nodes.iter().filter(|n| n.1 != i18n::t("Autoplay") && [i18n::t("Pause"), i18n::t("Mute"), "2 / 5"].contains(&n.1.as_str())) {
            assert!(!switch.intersects(n.2), "{switch:?} over {n:?}");
        }
        let hidden = p.tap().0;
        assert!(hidden.iter().all(|n| n.1 != i18n::t("Autoplay")), "hidden with the other controls");
    }
}

#[test]
fn a_long_autoplay_label_never_covers_the_counter() {
    // A 436 pt phone at zoom 150.
    for lang in ["ru", "es", "el", "ar"] {
        i18n::apply(i18n::Preference::Fixed(lang), None);
        let mut p = Phone::new((291., 600.), 1, [64, 36]).playing();
        p.v.set_autoplay(Some(false));
        p.frame(vec![]);
        let nodes = p.frame(vec![]).0;
        let switch = named(&nodes, i18n::t("Autoplay")).expect("the whole name for a screen reader").2;
        let counter = counter(&nodes, 1);
        assert!(switch.left() >= counter.right() && switch.right() <= 291., "{lang}: {switch:?} over {counter:?}");
        assert!(switch.height() >= crate::mobile::target(0.), "{lang}: touch target {switch:?}");
    }
    i18n::apply(i18n::Preference::Fixed("en"), None);
}

#[test]
fn on_the_desktop_the_autoplay_switch_sits_beside_the_download_disc() {
    let mut p = Phone::new((1280., 800.), 1, [64, 36]).playing();
    crate::mobile::FORCE_TOUCH.set(false);
    p.v.set_autoplay(Some(false));
    p.frame(vec![]);
    let nodes = p.frame(vec![]).0;
    let switch = named(&nodes, i18n::t("Autoplay")).expect("switch").2;
    let save = download(&nodes, false);
    assert!(!switch.intersects(save) && switch.right() <= save.left(), "{switch:?} {save:?}");
}

#[test]
fn on_the_desktop_the_video_controls_reach_the_right_margin_unless_they_share_the_download_line() {
    // Windowed and fullscreen (the separate window draws with the same `show`), with and without a fullscreen button.
    for (size, fullscreen, apple) in [((1280., 800.), false, true), ((1280., 800.), true, true), ((1280., 800.), false, false), ((772., 600.), false, true)] {
        let mut p = Phone::new(size, 1, [64, 36]).playing();
        crate::mobile::FORCE_TOUCH.set(false);
        (p.v.apple_controls, p.v.fullscreen) = (apple, fullscreen);
        p.v.set_autoplay(Some(false));
        let last = if !apple { "Mute" } else if fullscreen { "Exit fullscreen" } else { "Fullscreen" };
        let rect = |nodes: &[Node], name: &str| named(nodes, i18n::t(name)).unwrap_or_else(|| panic!("no «{name}»: {nodes:?}")).2;
        // In the list the row is lifted above the download's line: the same margin on both sides.
        p.frame(vec![]);
        let nodes = p.frame(vec![]).0;
        let (pause, end, save, switch) = (rect(&nodes, "Pause"), rect(&nodes, last), download(&nodes, false), rect(&nodes, "Autoplay"));
        assert!((size.0 - end.right() - pause.left()).abs() <= 0.5, "{size:?} fullscreen={fullscreen} apple={apple}: {end:?} short of the margin, left is {pause:?}");
        for other in [save, pause, rect(&nodes, "Mute"), end] {
            assert!(!switch.intersects(other), "{size:?}: switch {switch:?} over {other:?}");
        }
        assert!(!save.intersects(end), "{size:?}: download {save:?} over {end:?}");
        // Outside the list the row shares the download's line and stops before it.
        p.v.id = EventId::new("$gone");
        p.v.set_autoplay(None);
        p.frame(vec![]);
        let nodes = p.frame(vec![]).0;
        let (end, save) = (rect(&nodes, last), download(&nodes, false));
        assert!(end.y_range().intersects(save.y_range()), "{size:?}: not on one line, {end:?} {save:?}");
        assert!(end.right() <= save.left() - 7.5, "{size:?} apple={apple}: {end:?} over the download {save:?}");
    }
}

/// The picture of a `w`x`h` video as painted on a `size` screen: (its rect, the clip that crops it).
fn painted(touch: bool, size: (f32, f32), (w, h): (usize, usize), video: bool, fill: bool) -> (Rect, Rect) {
    crate::mobile::FORCE_TOUCH.set(touch);
    let ctx = crate::icons::test_context();
    let tex = ctx.load_texture("crop-fixture", egui::ColorImage::filled([w, h], egui::Color32::GRAY), Default::default());
    let mut v = Viewer::new(EventId::new("$v"), video, "clip".into());
    v.set_fill(fill);
    let mut found = None;
    for _ in 0..3 {
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(size.0, size.1))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), Some(&tex), &[], None); });
        out.textures_delta.clear();
        found = out.shapes.iter().find_map(|c| match &c.shape { Shape::Mesh(m) if m.texture_id == tex.id() => Some((m.calc_bounds(), c.clip_rect)), _ => None });
    }
    crate::mobile::FORCE_TOUCH.set(false);
    found.expect("the picture is painted")
}

/// Upright phone, sideways phone, desktop window; a wide and a tall video.
const CROPS: [(bool, (f32, f32)); 3] = [(true, (436., 900.)), (true, (900., 436.)), (false, (1280., 800.))];

#[test]
fn fill_covers_the_whole_area_with_a_centred_crop_and_no_distortion() {
    for (touch, size) in CROPS {
        for video in [(160, 90), (90, 160)] {
            let (rect, clip) = painted(touch, size, video, true, true);
            let case = format!("{size:?} {video:?}: picture {rect:?} in {clip:?}");
            assert!(rect.expand(0.5).contains_rect(clip), "bands left: {case}");
            assert!((rect.width() - clip.width()).abs() < 0.5 || (rect.height() - clip.height()).abs() < 0.5, "larger than needed: {case}");
            assert!((rect.center() - clip.center()).length() < 0.5, "crop not centred: {case}");
            assert!((rect.width() / rect.height() - video.0 as f32 / video.1 as f32).abs() < 0.001, "distorted: {case}");
            // Edge to edge: no bar above the picture, no safe area around it.
            assert_eq!(clip, Rect::from_min_size(pos2(0., 0.), vec2(size.0, size.1)), "{case}");
        }
    }
}

#[test]
fn fit_keeps_the_whole_video_and_a_photo_is_never_cropped() {
    for (touch, size) in CROPS {
        for (video, fill) in [(true, false), (false, true), (false, false)] {
            for shape in [(160, 90), (90, 160)] {
                let (rect, clip) = painted(touch, size, shape, video, fill);
                assert!(clip.expand(0.5).contains_rect(rect), "{size:?} {shape:?} video={video} fill={fill}: {rect:?} cut by {clip:?}");
            }
        }
    }
}

#[test]
fn the_media_runs_under_the_buttons_and_the_macos_titlebar_still_moves_the_window() {
    let window = Rect::from_min_size(pos2(0., 0.), vec2(1280., 800.));
    for (mac, fill) in [(false, true), (true, true), (false, false), (true, false)] {
        let mut p = Phone::new((1280., 800.), 1, [64, 36]).playing();
        crate::mobile::FORCE_TOUCH.set(false);
        p.v.mac_titlebar = mac;
        p.v.set_fill(fill);
        p.frame(vec![]);
        let nodes = p.frame(vec![]).0;
        assert!((p.picture().center() - window.center()).length() < 0.5, "mac={mac}: {:?}", p.picture());
        let message = named(&nodes, i18n::t("Message")).expect("top row").2;
        let top = if mac { TITLEBAR } else { 0. };
        assert!(message.top() >= top + OVERLAY_INSET && message.bottom() < 100., "mac={mac}: {message:?}");
        // A drag on the titlebar moves the window, with the controls shown or put away.
        for bare in [false, true] {
            p.v.bare = bare;
            let at = pos2(640., TITLEBAR / 2.);
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let mut sent = false;
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![egui::Event::PointerMoved(at + vec2(40., 0.))], vec![egui::Event::PointerButton { pos: at + vec2(40., 0.), button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]] {
                let raw = egui::RawInput { screen_rect: Some(window), events, ..Default::default() };
                let mut out = p.ctx.run_ui(raw, |ui| { p.v.show(ui.ctx(), None, &items(), None); });
                out.textures_delta.clear();
                sent |= out.viewport_output.values().any(|v| v.commands.contains(&egui::ViewportCommand::StartDrag));
            }
            assert_eq!(sent, mac, "mac={mac} bare={bare}");
        }
    }
}

#[test]
fn a_fitted_media_is_centred_on_the_whole_window() {
    // Phones both ways up, a tablet (asymmetric safe area) and desktop windows.
    for (touch, size) in [(true, (436., 900.)), (true, (900., 436.)), (true, (1024., 1366.)), (false, (1280., 800.))] {
        let window = Rect::from_min_size(pos2(0., 0.), vec2(size.0, size.1));
        // Items 0 (photo) and 1 (video), tall and wide.
        for (at, media) in [(0, [900, 1600]), (0, [1600, 900]), (1, [900, 1600]), (1, [1600, 900])] {
            for (mac, fullscreen) in [(false, false), (true, false), (true, true)] {
                let mut p = Phone::new(size, at, media);
                crate::mobile::FORCE_TOUCH.set(touch);
                (p.v.mac_titlebar, p.v.fullscreen) = (mac, fullscreen);
                p.frame(vec![]);
                let got = p.picture();
                let case = format!("touch={touch} {size:?} item {at} {media:?} mac={mac} fullscreen={fullscreen}: {got:?}");
                assert!((got.center() - window.center()).length() < 0.5, "not centred: {case}");
                assert!(window.expand(0.5).contains_rect(got), "cut: {case}");
                // The backdrop is one colour up to the very top, under the macOS titlebar too.
                let fill = p.ctx.global_style().visuals.panel_fill;
                assert!(p.clipped().iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.fill == fill && r.rect.contains_rect(window) && s.clip_rect.contains_rect(window))), "backdrop short: {case}");
            }
        }
    }
}

// No strip is kept for any bar: on a desktop window the fitted media reaches two opposite edges.
#[test]
fn a_fitted_media_on_the_desktop_reaches_two_edges_of_the_window() {
    for video in [false, true] {
        for shape in [(90, 160), (160, 90), (400, 90)] {
            let (rect, _) = painted(false, (1280., 800.), shape, video, false);
            assert!((rect.width() - 1280.).abs() < 0.5 || (rect.height() - 800.).abs() < 0.5, "video={video} {shape:?}: {rect:?}");
        }
    }
}
