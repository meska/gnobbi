use super::*;
use egui::{ColorImage, Pos2, RawInput, Rect, Shape, vec2};

fn photo_rows(width: f32, scale: f32, touch: bool) -> Vec<(Rect, Rect, Rect)> {
    crate::mobile::FORCE_TOUCH.set(touch);
    let ctx = crate::icons::test_context();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), scale);
    let mut pictures = Pictures::new();
    let events = ["$one", "$two"].map(|id| {
        let mut e = test_media(id, matrix_engine::history::MediaKind::Image, "Image", None);
        e.outgoing = true;
        e.text = "didascalia dell album".into();
        e.attachment_name = Some("uno.png".into());
        e.media.as_mut().unwrap().dims = Some((400, 300));
        pictures.insert(matrix_domain::EventId::new(id), ctx.load_texture(id, ColorImage::filled([400, 300], Color32::GRAY), Default::default()));
        e
    });
    let mut previous = Vec::new();
    for frame in 0..5 {
        let mut bubbles = Vec::new();
        let mut output = ctx.run_ui(RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 580.))), ..Default::default() }, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, _| {
                bubbles.clear();
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.set_max_width(ui.clip_rect().width().min(ui.available_width()));
                ui.allocate_exact_size(vec2(ui.available_width(), TOP), egui::Sense::hover());
                for (i, e) in events.iter().enumerate() {
                    let mut acts = Acts { lift: Some((e.id.clone(), 0.)), ..Default::default() };
                    row(ui, e, &pictures, &Default::default(), &mut acts, None, (i == 1, i == 0), true, None, &[], &[], &matrix_desktop::LIGHT);
                    bubbles.push(acts.lift_rect.unwrap());
                }
            });
        });
        let photos: Vec<_> = output.shapes.iter().filter_map(|s| match &s.shape {
            Shape::Rect(r) if r.corner_radius == CornerRadius::same(8) && r.rect.height() > 100. => Some(r.rect), _ => None,
        }).collect();
        let discs: Vec<_> = output.shapes.iter().filter_map(|s| match &s.shape {
            Shape::Circle(c) if c.radius == 14. => Some(Rect::from_center_size(c.center, Vec2::splat(c.radius * 2.))), _ => None,
        }).collect();
        output.textures_delta.clear();
        assert_eq!((photos.len(), bubbles.len(), discs.len()), (2, 2, 2));
        let values: Vec<_> = (0..2).map(|i| (bubbles[i], photos[i], discs[i])).collect();
        if frame > 1 { assert_eq!(values, previous, "layout did not settle"); }
        previous = values;
    }
    previous
}

#[test]
fn photos_and_save_discs_stay_inside_phone_viewport() {
    // 436 px outer window, less 4 px decorations, at system scale 1.5.
    let width = 432. / 1.5;
    for (i, (bubble, photo, disc)) in photo_rows(width, 1.5, true).into_iter().enumerate() {
        assert!(bubble.contains_rect(photo), "row {i}: photo {photo:?} outside bubble {bubble:?}");
        assert!(photo.left() >= 0. && photo.right() <= width, "row {i}: photo {photo:?} outside viewport 0..{width}");
        assert!(disc.left() >= 0. && disc.right() <= width, "row {i}: save disc {disc:?} outside viewport 0..{width}");
    }
}

#[test]
fn desktop_photo_dimensions_remain_unchanged() {
    for (_, photo, _) in photo_rows(1280., 1., false) {
        assert_eq!(photo.size(), vec2(320., 240.));
    }
}
