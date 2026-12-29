//! Controls put away while the media comes down: a thin bar with the share of the bytes received, never two bars.
//! Child module of `viewer` (reads its private items).
use super::*;
use eframe::egui::{pos2, vec2, Rect};

#[derive(Clone, Copy)]
struct Case { touch: bool, video: bool, bare: bool, opening: bool, failed: bool, transfer: Option<(u64, Option<u64>)>, thumbnail: bool, zoom: f32, insets: (f32, f32) }

const LOADING: Case = Case { touch: true, video: true, bare: true, opening: true, failed: false, transfer: Some((25, Some(100))), thumbnail: true, zoom: 1., insets: (0., 0.) };

/// The progress indicators of the settled viewer in a `size` window with `insets` (top, bottom) of safe area: (rect, percent).
fn indicators(case: Case, size: (f32, f32)) -> Vec<(Rect, f64)> {
    crate::mobile::FORCE_TOUCH.set(case.touch);
    let ctx = crate::icons::test_context();
    ctx.enable_accesskit();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
    let mut v = Viewer::new(EventId::new("$a"), case.video, "clip".into());
    (v.bare, v.opening, v.failed, v.zoom) = (case.bare, case.opening, case.failed, case.zoom);
    let thumbnail = case.thumbnail.then(|| ctx.load_texture("download-fixture", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default()));
    let mut last = None;
    for k in 0..6 {
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(size.0, size.1))), time: Some(k as f64 * 0.5), safe_area_insets: Some(egui::SafeAreaInsets(egui::epaint::MarginF32 { top: case.insets.0, bottom: case.insets.1, ..Default::default() })), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), thumbnail.as_ref(), &[], case.transfer); });
        out.textures_delta.clear();
        last = Some(out);
    }
    crate::mobile::FORCE_TOUCH.set(false);
    last.unwrap().platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes)
        .filter(|(_, n)| n.role() == egui::accesskit::Role::ProgressIndicator && n.bounds().is_some())
        .map(|(_, n)| {
            let b = n.bounds().unwrap();
            (Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)), n.numeric_value().unwrap_or(-1.))
        })
        .collect()
}

/// The spinner is a progress indicator too, but square.
fn is_bar(rect: &Rect) -> bool { rect.width() > 2. * rect.height() }

fn bars(case: Case, size: (f32, f32)) -> Vec<(Rect, f64)> { indicators(case, size).into_iter().filter(|(r, _)| is_bar(r)).collect() }

fn spinners(case: Case, size: (f32, f32)) -> usize { indicators(case, size).iter().filter(|(r, _)| !is_bar(r)).count() }

const SIZES: [(f32, f32); 2] = [(436., 800.), (1280., 800.)];

#[test]
fn hidden_controls_keep_one_thin_bar_under_the_picture() {
    for size in SIZES {
        let found = bars(Case { touch: size.0 < 500., ..LOADING }, size);
        assert_eq!(found.len(), 1, "one bar at {size:?}: {found:?}");
        let (rect, percent) = found[0];
        assert!(rect.height() <= 4., "thin at {size:?}: {rect:?}");
        assert_eq!(percent.round(), 25., "the bytes received at {size:?}");
        assert!(rect.center().y > size.1 / 2. && rect.bottom() <= size.1 && rect.left() >= 0. && rect.right() <= size.0, "below the middle, on screen at {size:?}: {rect:?}");
    }
    // 400×300 in a 436×800 window: 327 tall around the middle, the bar just under it.
    let (rect, _) = bars(LOADING, (436., 800.))[0];
    assert!((rect.top() - (400. + 163.5)).abs() <= 8., "under the picture: {rect:?}");
    // Enlarged past the screen (as a picture that covers it): the bottom edge, not where it would fit.
    let (rect, _) = bars(Case { zoom: 3., ..LOADING }, (436., 800.))[0];
    assert!(rect.bottom() >= 800. - 12., "bottom edge under a picture that covers the screen: {rect:?}");
    // It fills the screen sideways: the bar stays at the bottom edge, inside.
    let (rect, _) = bars(LOADING, (800., 436.))[0];
    assert!(rect.bottom() <= 436. && rect.bottom() >= 436. - 8., "bottom edge: {rect:?}");
}

#[test]
fn a_picture_still_coming_has_the_bar_too_with_or_without_thumbnail() {
    for thumbnail in [true, false] {
        let found = bars(Case { video: false, opening: false, thumbnail, ..LOADING }, (436., 800.));
        assert_eq!(found.len(), 1, "thumbnail={thumbnail}: {found:?}");
        assert!(found[0].0.height() <= 4.);
    }
}

#[test]
fn shown_controls_have_their_own_bar_and_only_that_one() {
    for size in SIZES {
        let found = bars(Case { touch: size.0 < 500., bare: false, ..LOADING }, size);
        assert_eq!(found.len(), 1, "one bar at {size:?}: {found:?}");
        assert!(found[0].0.center().y < size.1 / 2., "the top one at {size:?}: {found:?}");
    }
}

#[test]
fn unknown_total_finished_download_and_error_leave_no_thin_bar() {
    for (name, case) in [
        ("unknown total", Case { transfer: Some((25, None)), ..LOADING }),
        ("zero total", Case { transfer: Some((25, Some(0))), ..LOADING }),
        ("nothing received yet", Case { transfer: None, ..LOADING }),
        ("video done", Case { opening: false, ..LOADING }),
        ("video failed", Case { failed: true, opening: false, ..LOADING }),
        ("picture failed", Case { video: false, opening: false, failed: true, thumbnail: false, ..LOADING }),
    ] {
        let found = bars(case, (436., 800.));
        assert!(found.iter().all(|(r, _)| r.height() > 4.), "{name}: {found:?}");
    }
}

#[test]
fn the_thin_bar_stays_inside_the_safe_area() {
    let (rect, _) = bars(Case { zoom: 3., insets: (59., 34.), ..LOADING }, (436., 800.))[0];
    assert!(rect.bottom() <= 800. - 34. && rect.bottom() >= 800. - 34. - 12., "above the home indicator: {rect:?}");
}

#[test]
fn a_picture_of_unknown_size_coming_behind_its_thumbnail_has_the_spinner_when_the_controls_are_away() {
    let unknown = Case { video: false, opening: false, transfer: Some((25, None)), ..LOADING };
    for size in SIZES {
        for transfer in [Some((25, None)), Some((25, Some(0)))] {
            assert_eq!(spinners(Case { touch: size.0 < 500., transfer, ..unknown }, size), 1, "{transfer:?} at {size:?}");
        }
    }
    for (name, case, wanted) in [
        ("controls shown", Case { bare: false, ..unknown }, 0),
        ("known total", Case { transfer: Some((25, Some(100))), ..unknown }, 0),
        ("nothing received yet", Case { transfer: None, ..unknown }, 0),
        ("failed", Case { failed: true, ..unknown }, 0),
        ("no thumbnail: still the one it had", Case { thumbnail: false, ..unknown }, 1),
        ("being shared: still only one", Case { opening: true, ..unknown }, 1),
    ] {
        assert_eq!(spinners(case, (436., 800.)), wanted, "{name}");
    }
}
