use super::*;
use egui::{Event, PointerButton, Pos2, RawInput, Rect, Shape, accesskit::{Action, Role}, vec2};

const SENDER_ID: &str = "@alice:example.invalid";

fn bounds(width: f32, scale: f32, touch: bool, label: &str, elided: Option<bool>) {
    crate::mobile::FORCE_TOUCH.set(touch);
    let ctx = crate::icons::test_context();
    ctx.enable_accesskit();
    let (name, _) = split_id(label, SENDER_ID);
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), scale);
    let mut e = test_media("$synthetic", matrix_engine::history::MediaKind::Image, "Image", None);
    e.media = None;
    e.outgoing = false;
    e.sender = Some(matrix_engine::history::HistorySender { id: SENDER_ID.into(), name: Some(name.into()), avatar: None });
    e.text = "Ciao".into();
    e.time = "12:34".into();
    let viewport = Rect::from_min_size(Pos2::ZERO, vec2(width, 580.));
    let mut pos = Pos2::ZERO;
    for frame in 0..4 {
        let events = if elided == Some(true) && frame >= 2 {
            vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: frame == 2, modifiers: Default::default() }]
        } else { Vec::new() };
        let mut acts = Acts { lift: Some((e.id.clone(), 0.)), ..Default::default() };
        let mut out = ctx.run_ui(RawInput { screen_rect: Some(viewport), events, ..Default::default() }, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, _| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.set_max_width(ui.clip_rect().width().min(ui.available_width()));
                row(ui, &e, &Pictures::new(), &Default::default(), &mut acts, Some(label), (false, false), true, None, &[], &[], &matrix_desktop::LIGHT);
            });
        });
        let bubble = acts.lift_rect.expect("bubble");
        let times: Vec<_> = out.shapes.iter().filter_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == "12:34" => Some((t.galley.rect.translate(t.pos.to_vec2()), s.clip_rect)),
            _ => None,
        }).collect();
        out.textures_delta.clear();
        let sender = out.shapes.iter().find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == name => Some(t),
            _ => None,
        });
        if frame == 1 && let Some(sender) = sender {
            pos = sender.galley.rect.translate(sender.pos.to_vec2()).center();
        }
        if frame < 3 { continue; }
        println!("width={width} scale={scale} touch={touch} name={name:?} bubble={bubble:?} times={times:?} viewport={viewport:?}");
        assert!(viewport.contains_rect(bubble), "bubble {bubble:?} outside viewport {viewport:?}");
        assert_eq!(times.len(), 1, "time not uniquely painted");
        let (time, clip) = times[0];
        assert!(viewport.contains_rect(time) && clip.contains_rect(time), "time {time:?} clipped by viewport {viewport:?} or clip {clip:?}");
        assert!(bubble.contains_rect(time), "time {time:?} outside bubble {bubble:?}");
        assert!((bubble.right() - time.right() - PAD_X).abs() <= 1., "time not aligned with the bubble padding");
        if let Some(elided) = elided {
            let sender = sender.expect("painted sender");
            assert_eq!(sender.galley.rows.len(), 1);
            assert_eq!(sender.galley.elided, elided, "sender truncation");
            assert!(bubble.contains_rect(sender.galley.rect.translate(sender.pos.to_vec2())));
            if label != name {
                assert!(out.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == SENDER_ID && !t.galley.rows[0].glyphs.is_empty() && bubble.contains_rect(t.galley.rect.translate(t.pos.to_vec2())))), "duplicate sender must keep a visible ID");
            }
            if elided {
                assert_eq!(sender.galley.rows[0].glyphs.last().map(|g| g.chr), Some('…'));
                assert_eq!(acts.profile.as_deref(), Some(SENDER_ID), "tap opens the sender profile");
            }
            let nodes = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes);
            assert!(nodes.into_iter().any(|(_, n)| n.role() == Role::Button && n.label() == Some(label) && n.supports_action(Action::Click)), "no sender button with the full accessible label");
        }
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

const LONG: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZABCDEFGHIJKLMNOPQRSTUVWXYZ";
const UNICODE: &str = "東京🌻長い名前東京🌻長い名前東京🌻長い名前東京🌻長い名前";
#[test]
fn phone_long_normal() { bounds(432., 1., true, LONG, Some(true)); }
#[test]
fn phone_long_large() { bounds(288., 1.5, true, LONG, Some(true)); }
#[test]
fn phone_unicode_normal() { bounds(432., 1., true, UNICODE, None); }
#[test]
fn phone_unicode_large() { bounds(288., 1.5, true, UNICODE, None); }

#[test]
fn long_unicode_sender_with_duplicate_name() {
    let label = format!("{} ({SENDER_ID})", UNICODE.repeat(3));
    bounds(432., 1., true, &label, Some(true));
    bounds(288., 1.5, true, &label, Some(true));
}

#[test]
fn received_sender_bounds_controls() {
    bounds(432., 1., true, "Alice", Some(false));
    bounds(1280., 1., false, "Alice", Some(false));
}
