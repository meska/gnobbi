use super::*;
use egui::{Pos2, RawInput, Rect, Shape, vec2};

fn bounds(width: f32, scale: f32, touch: bool, name: &str) {
    crate::mobile::FORCE_TOUCH.set(touch);
    let ctx = crate::icons::test_context();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), scale);
    let mut e = test_media("$synthetic", matrix_engine::history::MediaKind::Image, "Image", None);
    e.media = None;
    e.outgoing = false;
    e.sender = Some(matrix_engine::history::HistorySender { id: "@alice:example.invalid".into(), name: Some(name.into()), avatar: None });
    e.text = "Ciao".into();
    e.time = "12:34".into();
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(width, 580.));
    for frame in 0..4 {
        let mut acts = Acts { lift: Some((e.id.clone(), 0.)), ..Default::default() };
        let mut out = ctx.run_ui(RawInput { screen_rect: Some(viewport), ..Default::default() }, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, _| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.set_max_width(ui.clip_rect().width().min(ui.available_width()));
                row(ui, &e, &Pictures::new(), &Default::default(), &mut acts, Some(name), (false, false), true, None, &[], &[], &matrix_desktop::LIGHT);
            });
        });
        let bubble = acts.lift_rect.expect("bubble");
        let times: Vec<_> = out.shapes.iter().filter_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == "12:34" => Some((t.galley.rect.translate(t.pos.to_vec2()), s.clip_rect)),
            _ => None,
        }).collect();
        out.textures_delta.clear();
        if frame < 3 { continue; }
        println!("width={width} scale={scale} touch={touch} name={name:?} bubble={bubble:?} times={times:?} viewport={viewport:?}");
        assert!(viewport.contains_rect(bubble), "bubble {bubble:?} outside viewport {viewport:?}");
        assert_eq!(times.len(), 1, "time not uniquely painted");
        let (time, clip) = times[0];
        assert!(viewport.contains_rect(time) && clip.contains_rect(time), "time {time:?} clipped by viewport {viewport:?} or clip {clip:?}");
        assert!(bubble.contains_rect(time), "time {time:?} outside bubble {bubble:?}");
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

const LONG: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZ";
const UNICODE: &str = "東京🌻長い名前東京🌻長い名前東京🌻長い名前東京🌻長い名前";
#[test]
fn phone_long_normal() { bounds(432., 1., true, LONG); }
#[test]
fn phone_long_large() { bounds(288., 1.5, true, LONG); }
#[test]
fn phone_unicode_normal() { bounds(432., 1., true, UNICODE); }
#[test]
fn phone_unicode_large() { bounds(288., 1.5, true, UNICODE); }

#[test]
fn received_sender_bounds_controls() {
    bounds(432., 1., true, "Alice");
    bounds(1280., 1., false, "Alice");
}
