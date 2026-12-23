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
                v.set_video(Some((None, matrix_desktop::video_player::FullscreenView { state, muted: false, position: 2., duration: 10. })));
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
                    v.set_video(Some((None, matrix_desktop::video_player::FullscreenView { state, muted: false, position: 2., duration: 10. })));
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
