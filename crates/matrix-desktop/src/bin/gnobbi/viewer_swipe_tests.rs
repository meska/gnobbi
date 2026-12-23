//! Swipe in the media viewer on a 436 pt phone, frame by frame: a simulated finger (Touch + pointer events at 60 Hz)
//! drives the real `Viewer::show` over a chat-like ScrollArea, and every frame prints distance, speed, thresholds,
//! direction, index before/after, zoom/pan and what moved underneath. Run with `--nocapture` to read the table.
use super::*;
use eframe::egui::{pos2, vec2, Event, Pos2, TouchPhase};

const W: f32 = 436.;
const H: f32 = 900.;

struct Rig {
    ctx: egui::Context,
    v: Viewer,
    items: Vec<Item>,
    at: usize,
    tex: egui::TextureHandle,
    time: f64,
    frame_no: usize,
    gos: usize,
    closed: bool,
    under_scroll: f32,
    under_taps: usize,
    back: Vec<String>,
    origin: Pos2,
    /// Largest vertical offset the picture was drawn with on a phone, read from the painted mesh.
    drawn_dy: f32,
    /// Centre of the painted picture at rest, and its offset from there in the last frame.
    base: Pos2,
    drawn: egui::Vec2,
    painted: Option<Pos2>,
    /// Every item fails to open: no thumbnail, and each one the viewer lands on is marked failed.
    broken: bool,
}

/// Centre of the `swipe-fixture` picture in the shapes of a frame (the mesh `picture()` paints), if it is there.
fn painted_centre(shapes: &[egui::epaint::ClippedShape], tex: egui::TextureId) -> Option<Pos2> {
    shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Mesh(m) if m.texture_id == tex => Some(m.calc_bounds().center()),
        _ => None,
    })
}

impl Rig {
    /// Five synthetic items (photo, video, photo, photo, video) with the viewer on `at`.
    fn new(at: usize) -> Self { Self::with(at, false) }

    /// Like `new`, but no item can be opened: the viewer shows the placeholder on each.
    fn broken(at: usize) -> Self { Self::with(at, true) }

    fn with(at: usize, broken: bool) -> Self {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        let items: Vec<Item> = (0..5).map(|i| Item { id: EventId::new(format!("$m{i}")), video: i == 1 || i == 4, name: format!("m{i}") }).collect();
        let tex = ctx.load_texture("swipe-fixture", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default());
        let mut v = Viewer::new(items[at].id.clone(), items[at].video, items[at].name.clone());
        v.failed = broken;
        let mut r = Self { ctx, v, items, at, tex, time: 0., frame_no: 0, gos: 0, closed: false, under_scroll: 0., under_taps: 0, back: vec![], origin: Pos2::ZERO, drawn_dy: 0., base: Pos2::ZERO, drawn: egui::Vec2::ZERO, painted: None, broken };
        r.frame(vec![], "idle", Pos2::ZERO); // the Area is laid out invisibly on its first frame
        r.frame(vec![], "idle", Pos2::ZERO);
        if !broken { r.base = r.painted.expect("the picture is painted at rest"); }
        r.drawn_dy = 0.;
        r
    }

    fn frame(&mut self, events: Vec<Event>, phase: &str, pos: Pos2) {
        self.time += 1. / 60.;
        self.frame_no += 1;
        let raw = egui::RawInput { time: Some(self.time), screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(W, H))), events, ..Default::default() };
        let (before, tex, items, broken) = (self.at, self.tex.clone(), self.items.clone(), self.broken);
        let (mut action, mut vel, mut offset, mut taps, mut back) = (Action::None, Vec2Pair::default(), 0., 0, None);
        let v = &mut self.v;
        let mut out = self.ctx.run_ui(raw, |ui| {
            // The chat or grid below: a tall ScrollArea whose rows take taps and drags, as bubbles and thumbnails do.
            let o = egui::ScrollArea::vertical().id_salt("under").show(ui, |ui| {
                for _ in 0..60 {
                    let (rect, r) = ui.allocate_exact_size(vec2(W, 60.), egui::Sense::click_and_drag());
                    taps += r.clicked() as usize;
                    ui.painter().rect_stroke(rect, 0., egui::Stroke::new(1., egui::Color32::DARK_GRAY), egui::StrokeKind::Inside);
                }
            });
            offset = o.state.offset().y;
            let ctx = ui.ctx().clone();
            vel = Vec2Pair(ctx.input(|i| i.pointer.velocity()));
            back = crate::mobile::back_drag(&ctx); // the app asks for the left-edge back swipe on every frame of a phone chat
            action = v.show(&ctx, if broken { None } else { Some(&tex) }, &items, None);
        });
        out.textures_delta.clear();
        match &action {
            Action::Go(item) => { self.at = self.items.iter().position(|i| i.id == item.id).unwrap(); self.gos += 1; self.v.go(item); self.v.failed = self.broken; }
            Action::Close => self.closed = true,
            _ => {}
        }
        self.painted = painted_centre(&out.shapes, self.tex.id());
        if let Some(c) = self.painted.filter(|_| self.base != Pos2::ZERO) {
            self.drawn = c - self.base;
            self.drawn_dy = self.drawn_dy.max(self.drawn.y.abs());
        }
        self.under_taps += taps;
        self.under_scroll = offset;
        if let Some(b) = &back { self.back.push(format!("{b:?}")); }
        let (dx, dy) = if phase == "idle" { (0., 0.) } else { (pos.x - self.origin.x, pos.y - self.origin.y) };
        let act = match &action { Action::Go(i) => format!("Go({})", i.name), Action::Close => "Close".into(), _ => "-".into() };
        println!(
            "f{:03} {:<5} d=({:>6.1},{:>6.1}) v=({:>7.1},{:>7.1})pt/s thr={SWIPE}/{SWIPE_CLOSE} dir={} drag=({:>6.1},{:>6.1}) zoom={:.2} pan=({:>5.1},{:>5.1}) idx {}->{} act={} under_scroll={:.1} under_taps={} back={:?}",
            self.frame_no, phase, dx, dy, vel.0.x, vel.0.y,
            if dx.abs() > dy.abs() { if dx < 0. { "H<-" } else { "H->" } } else if dy != 0. { "V" } else { "." },
            self.v.drag.x, self.v.drag.y, self.v.zoom, self.v.pan.x, self.v.pan.y, before, self.at, act, offset, self.under_taps, back,
        );
    }

    fn touch(&mut self, phase: TouchPhase, p: Pos2, pressed: Option<bool>, label: &str) {
        let mut ev = vec![Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(0), phase, pos: p, force: None }, Event::PointerMoved(p)];
        ev.extend(pressed.map(|pressed| Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }));
        self.frame(ev, label, p);
    }

    /// A finger from `from` to `to` in `frames` equal steps of `dt` seconds each, then lifted; four idle frames follow.
    fn swipe(&mut self, from: Pos2, to: Pos2, frames: usize, dt: f64) {
        self.origin = from;
        self.touch(TouchPhase::Start, from, None, "hover");
        self.touch(TouchPhase::Start, from, Some(true), "down");
        for k in 1..=frames {
            self.time += dt - 1. / 60.;
            self.touch(TouchPhase::Move, from + (to - from) * (k as f32 / frames as f32), None, "move");
        }
        self.time += dt - 1. / 60.;
        self.touch(TouchPhase::End, to, Some(false), "up");
        for _ in 0..4 { self.frame(vec![], "rest", to); }
    }

    /// Two fingers as egui-winit sends them: A is the emulated pointer, B only a `Touch`; the release carries `PointerGone`.
    fn pinch(&mut self, (a0, a1): (Pos2, Pos2), (b0, b1): (Pos2, Pos2), frames: usize, dt: f64) {
        let t = |id, phase, p| Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(id), phase, pos: p, force: None };
        let btn = |p, pressed| Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut step = |r: &mut Self, ev, label, p| { r.time += dt - 1. / 60.; r.frame(ev, label, p); };
        self.origin = a0;
        step(self, vec![t(0, TouchPhase::Start, a0), Event::PointerMoved(a0), btn(a0, true)], "downA", a0);
        step(self, vec![t(1, TouchPhase::Start, b0)], "downB", a0);
        for k in 1..=frames {
            let f = k as f32 / frames as f32;
            let (a, b) = (a0 + (a1 - a0) * f, b0 + (b1 - b0) * f);
            step(self, vec![t(0, TouchPhase::Move, a), Event::PointerMoved(a), t(1, TouchPhase::Move, b)], "pinch", a);
        }
        step(self, vec![t(1, TouchPhase::End, b1)], "upB", a1);
        step(self, vec![t(0, TouchPhase::End, a1), btn(a1, false), Event::PointerGone], "upA", a1);
        for _ in 0..4 { self.frame(vec![], "rest", a1); }
    }

    /// A mouse drag on desktop: press, `frames` moves of `dt` seconds, release.
    fn mouse(&mut self, from: Pos2, to: Pos2, frames: usize, dt: f64) {
        crate::mobile::FORCE_TOUCH.set(false);
        let btn = |p, pressed| Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.origin = from;
        self.frame(vec![Event::PointerMoved(from), btn(from, true)], "down", from);
        for k in 1..=frames {
            let p = from + (to - from) * (k as f32 / frames as f32);
            self.time += dt - 1. / 60.;
            self.frame(vec![Event::PointerMoved(p)], "move", p);
        }
        self.time += dt - 1. / 60.;
        self.frame(vec![btn(to, false)], "up", to);
        for _ in 0..4 { self.frame(vec![], "rest", to); }
    }

    fn from_middle(&self, dx: f32, dy: f32) -> (Pos2, Pos2) {
        let from = pos2(W / 2. - dx / 2., 450. - dy / 2.);
        (from, from + vec2(dx, dy))
    }
}

#[derive(Default, Clone, Copy)]
struct Vec2Pair(egui::Vec2);

#[test]
fn flick_forward_steps_to_the_next_item() {
    // 45 pt in 80 ms (≈560 pt/s): a flick, short of the 60 pt distance threshold.
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(-45., 4.);
    r.swipe(a, b, 5, 0.016);
    assert_eq!((r.at, r.gos), (3, 1), "a fast flick of 45 pt must step forward once");
}

#[test]
fn flick_back_steps_to_the_previous_item() {
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(45., -4.);
    r.swipe(a, b, 5, 0.016);
    assert_eq!((r.at, r.gos), (1, 1), "a fast flick of 45 pt must step back once");
}

#[test]
fn finger_travel_just_over_the_threshold_steps() {
    // The finger travels 66 pt in 6 pt steps, 0.3 s: more than SWIPE, whatever the first frames of the drag swallow.
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(-66., 0.);
    r.swipe(a, b, 11, 0.027);
    assert_eq!((r.at, r.gos), (3, 1), "66 pt of finger travel must pass the 60 pt threshold");
}

#[test]
fn slow_short_drag_returns_to_the_current_item() {
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(-40., 3.);
    r.swipe(a, b, 20, 0.05);
    assert_eq!((r.at, r.gos, r.closed), (2, 0, false));
    assert_eq!(r.v.drag, egui::Vec2::ZERO, "the picture is back in place");
}

#[test]
fn slow_long_drag_steps_once() {
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(-120., 6.);
    r.swipe(a, b, 24, 0.05);
    assert_eq!((r.at, r.gos), (3, 1));
}

#[test]
fn one_long_fast_gesture_steps_exactly_one_item() {
    let mut r = Rig::new(1);
    let (a, b) = r.from_middle(-320., 0.);
    r.swipe(a, b, 6, 0.016);
    assert_eq!((r.at, r.gos), (2, 1), "one gesture, one step, no duplicate in the frames after the release");
}

#[test]
fn the_ends_of_the_list_bounce_without_changing() {
    let mut r = Rig::new(0);
    let (a, b) = r.from_middle(120., 0.);
    r.swipe(a, b, 12, 0.03);
    assert_eq!((r.at, r.gos, r.v.drag), (0, 0, egui::Vec2::ZERO), "first item: previous does nothing");
    let mut r = Rig::new(4);
    let (a, b) = r.from_middle(-120., 0.);
    r.swipe(a, b, 12, 0.03);
    assert_eq!((r.at, r.gos, r.v.drag), (4, 0, egui::Vec2::ZERO), "last item: next does nothing");
}

#[test]
fn a_long_vertical_swipe_closes_and_does_not_step() {
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(6., 150.);
    r.swipe(a, b, 12, 0.03);
    assert_eq!((r.closed, r.gos), (true, 0), "vertical closes");
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(-150., 10.);
    r.swipe(a, b, 12, 0.03);
    assert_eq!((r.closed, r.at), (false, 3), "horizontal does not close");
}

#[test]
fn a_dragged_zoomed_photo_pans_and_does_not_change_item() {
    let mut r = Rig::new(2);
    let c = pos2(W / 2., 450.);
    r.frame(vec![Event::PointerMoved(c), Event::Zoom(3.)], "zoom", c);
    assert!(r.v.zoom > 2.9, "zoom {}", r.v.zoom);
    let (a, b) = r.from_middle(-100., 0.);
    r.swipe(a, b, 10, 0.03);
    assert_eq!((r.at, r.gos, r.closed), (2, 0, false));
    assert!(r.v.pan.x < -1., "the photo moved with the finger: pan {:?}", r.v.pan);
}

#[test]
fn nothing_underneath_scrolls_or_takes_a_tap() {
    for (dx, dy) in [(-120., 0.), (0., 150.), (45., 0.), (-60., 5.)] {
        let mut r = Rig::new(2);
        let (a, b) = r.from_middle(dx, dy);
        r.swipe(a, b, 8, 0.03);
        assert_eq!((r.under_scroll, r.under_taps), (0., 0), "swipe ({dx},{dy}): the chat or grid below reacted");
    }
}

#[test]
fn a_back_step_started_at_the_left_edge_does_not_also_leave_the_chat() {
    // The app asks `back_drag` on every frame of a phone chat; the viewer is drawn above it.
    let mut r = Rig::new(2);
    r.swipe(pos2(10., 450.), pos2(130., 452.), 12, 0.03);
    println!("edge swipe: at={} gos={} back={:?}", r.at, r.gos, r.back);
    assert!(r.back.is_empty(), "the left-edge back gesture fired under the open viewer: {:?}", r.back);
}

#[test]
fn a_drag_just_over_the_threshold_is_not_cut_short_by_the_first_frame() {
    // 63 pt of finger travel in 12 steps of 5.25 pt over 0.3 s: the steps that only start the drag are not counted.
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(-63., 0.);
    r.swipe(a, b, 12, 0.025);
    assert_eq!((r.at, r.gos), (3, 1), "63 pt of finger travel is more than the 60 pt threshold");
}

#[test]
fn arrow_keys_step_once_each_way() {
    let key = |k| vec![Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }];
    let mut r = Rig::new(2);
    r.frame(key(egui::Key::ArrowRight), "key", Pos2::ZERO);
    assert_eq!((r.at, r.gos), (3, 1));
    r.frame(key(egui::Key::ArrowLeft), "key", Pos2::ZERO);
    r.frame(key(egui::Key::ArrowLeft), "key", Pos2::ZERO);
    assert_eq!((r.at, r.gos), (1, 3));
}

#[test]
fn pinching_a_zoomed_photo_back_to_normal_does_not_change_item() {
    for (frames, dt) in [(12, 0.03), (5, 0.016)] {
        let mut r = Rig::new(2);
        let c = pos2(W / 2., 450.);
        r.frame(vec![Event::PointerMoved(c), Event::Zoom(2.5)], "zoom", c);
        r.pinch((pos2(120., 450.), pos2(190., 452.)), (pos2(320., 450.), pos2(250., 448.)), frames, dt);
        assert_eq!((r.at, r.gos, r.closed), (2, 0, false), "pinch back from 2.5 ({frames} frames)");
    }
}

#[test]
fn a_fast_pinch_at_normal_size_does_not_change_item() {
    let mut r = Rig::new(2);
    r.pinch((pos2(150., 450.), pos2(180., 452.)), (pos2(290., 450.), pos2(260., 448.)), 4, 0.016);
    assert_eq!((r.at, r.gos, r.closed), (2, 0, false));
}

#[test]
fn a_quick_mouse_drag_is_not_a_flick() {
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(-24., 2.);
    r.mouse(a, b, 3, 0.016);
    assert_eq!((r.at, r.gos), (2, 0), "24 pt with a mouse stays short of the distance threshold");
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(-80., 2.);
    r.mouse(a, b, 10, 0.02);
    assert_eq!((r.at, r.gos), (3, 1), "80 pt with a mouse steps");
}

#[test]
fn at_normal_size_a_phone_swipe_has_no_vertical_offset_and_still_steps() {
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(-120., 60.);
    r.swipe(a, b, 12, 0.03);
    assert_eq!((r.at, r.gos), (3, 1), "horizontal swipe still steps");
    assert_eq!(r.drawn_dy, 0., "the picture never moved up or down at 1x");
    let mut r = Rig::new(2);
    let (a, b) = r.from_middle(6., 150.);
    r.swipe(a, b, 12, 0.03);
    assert_eq!((r.closed, r.drawn_dy), (true, 0.), "drag down still closes, without moving the picture");
}

#[test]
fn zoomed_the_pan_is_free_inside_the_borders_and_normal_size_resets_both_axes() {
    let mut r = Rig::new(2);
    let c = pos2(W / 2., 450.);
    r.frame(vec![Event::PointerMoved(c), Event::Zoom(3.)], "zoom", c);
    let (a, b) = r.from_middle(-60., 80.);
    r.swipe(a, b, 10, 0.03);
    assert!(r.v.pan.x < -1. && r.v.pan.y > 1., "pan on both axes: {:?}", r.v.pan);
    assert!((r.drawn - r.v.pan).length() < 0.5, "the picture is painted at the pan: drawn {:?}, pan {:?}", r.drawn, r.v.pan);
    r.swipe(pos2(300., 100.), pos2(-3000., 3000.), 10, 0.03);
    let shown = fit(r.tex.size_vec2(), vec2(W, H)) * r.v.zoom;
    let room = ((shown - vec2(W, H - 60.)) / 2.).max(egui::Vec2::ZERO);
    assert!(r.v.pan.x.abs() <= room.x + 0.5 && r.v.pan.y.abs() <= room.y + 0.5, "pan {:?} within {room:?}", r.v.pan);
    assert!((r.drawn - r.v.pan).length() < 0.5, "the clamped pan is what is painted: drawn {:?}, pan {:?}", r.drawn, r.v.pan);
    r.frame(vec![Event::PointerMoved(c), Event::Zoom(0.1)], "zoom", c);
    assert_eq!((r.v.zoom, r.v.pan), (1., egui::Vec2::ZERO));
    assert!(r.drawn.length() < 0.5, "back at normal size the picture is painted in the middle: {:?}", r.drawn);
}

#[test]
fn a_swipe_steps_over_an_item_that_cannot_be_opened() {
    // Marco: with the content missing the swipe died and only «close» was left.
    for (dx, expect) in [(-120., 3), (120., 1)] {
        let mut r = Rig::broken(2);
        let (a, b) = r.from_middle(dx, 0.);
        r.swipe(a, b, 12, 0.03);
        assert_eq!((r.at, r.gos), (expect, 1), "swipe {dx} on a failed item");
    }
}

#[test]
fn several_items_that_cannot_be_opened_in_a_row_each_step_on() {
    let mut r = Rig::broken(0);
    for want in 1..=4 {
        let (a, b) = r.from_middle(-120., 0.);
        r.swipe(a, b, 12, 0.03);
        assert_eq!((r.at, r.gos), (want, want), "forward over failed items");
    }
    for want in (0..4).rev() {
        let (a, b) = r.from_middle(120., 0.);
        r.swipe(a, b, 12, 0.03);
        assert_eq!(r.at, want, "back over failed items");
    }
}

#[test]
fn failed_items_bounce_at_both_ends_and_arrows_step() {
    let key = |k| vec![Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }];
    let mut r = Rig::broken(0);
    let (a, b) = r.from_middle(120., 0.);
    r.swipe(a, b, 12, 0.03);
    assert_eq!((r.at, r.gos), (0, 0), "first item: previous does nothing");
    r.frame(key(egui::Key::ArrowRight), "key", Pos2::ZERO);
    r.frame(key(egui::Key::ArrowLeft), "key", Pos2::ZERO);
    assert_eq!((r.at, r.gos), (0, 2));
    let mut r = Rig::broken(4);
    let (a, b) = r.from_middle(-120., 0.);
    r.swipe(a, b, 12, 0.03);
    assert_eq!((r.at, r.gos), (4, 0), "last item: next does nothing");
}

#[test]
fn a_long_vertical_swipe_closes_a_failed_item_and_a_pinch_does_not_step() {
    let mut r = Rig::broken(2);
    let (a, b) = r.from_middle(0., 300.);
    r.swipe(a, b, 12, 0.03);
    assert!(r.closed && r.gos == 0);
    let mut r = Rig::broken(2);
    r.pinch((pos2(150., 450.), pos2(100., 450.)), (pos2(290., 450.), pos2(340., 450.)), 10, 0.03);
    assert_eq!((r.at, r.gos, r.v.zoom), (2, 0, 1.), "no zoom on a placeholder");
}

#[test]
fn a_swipe_steps_while_the_content_is_still_loading() {
    // No thumbnail, nothing failed yet: a photo waiting for its original (spinner), a video with only the play disc, a video opening.
    for (start, opening, what) in [(2, false, "photo loading"), (1, false, "video without poster"), (1, true, "video opening")] {
        for (dx, expect) in [(-120., start + 1), (120., start - 1)] {
            let mut r = Rig::broken(start);
            r.v.failed = false;
            r.v.opening = opening;
            let (a, b) = r.from_middle(dx, 0.);
            r.swipe(a, b, 12, 0.03);
            assert_eq!((r.at, r.gos), (expect, 1), "{what}: swipe {dx}");
        }
    }
}

#[test]
fn an_item_that_fails_in_the_middle_of_a_swipe_still_steps_on_release() {
    let mut r = Rig::broken(2);
    r.v.failed = false;
    let (a, b) = r.from_middle(-120., 0.);
    r.origin = a;
    r.touch(TouchPhase::Start, a, None, "hover");
    r.touch(TouchPhase::Start, a, Some(true), "down");
    for k in 1..=12 {
        if k == 7 { r.v.failed = true; }
        r.time += 0.03 - 1. / 60.;
        r.touch(TouchPhase::Move, a + (b - a) * (k as f32 / 12.), None, "move");
    }
    r.touch(TouchPhase::End, b, Some(false), "up");
    for _ in 0..4 { r.frame(vec![], "rest", b); }
    assert_eq!((r.at, r.gos), (3, 1));
}

/// How many times pressing Share asks to open, for photo 2 (or video 1) with `failed` and an original on screen or not.
fn share_presses(at: usize, failed: bool, original: bool, tries: u8) -> usize {
    crate::mobile::FORCE_TOUCH.set(true);
    let items: Vec<Item> = (0..5).map(|i| Item { id: EventId::new(format!("$m{i}")), video: i == 1 || i == 4, name: format!("m{i}") }).collect();
    let mut v = Viewer::new(items[at].id.clone(), items[at].video, items[at].name.clone());
    let mut opens = 0;
    let label = i18n::t("Share");
    crate::media_cards::probe::press(vec2(436., 800.), Some(&label), |ui| {
        if original && v.original.is_none() {
            v.original = Some(ui.ctx().load_texture("share-fixture", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default()));
        }
        v.failed = failed;
        v.tries = tries;
        v.opening = false;
        if matches!(v.show(ui.ctx(), None, &items, None), Action::Open) { opens += 1; }
    });
    crate::mobile::FORCE_TOUCH.set(false);
    opens
}

#[test]
fn share_is_off_without_content_and_can_be_retried_with_the_original_on_screen() {
    assert_eq!(share_presses(2, true, false, 0), 0, "failed photo, nothing to share");
    assert_eq!(share_presses(2, true, true, 0), 1, "the original is on screen: a failed share can be tried again");
    assert_eq!(share_presses(2, false, true, 0), 1, "healthy photo");
    assert_eq!(share_presses(2, false, false, 1), 0, "being asked again: nothing to share yet");
    assert_eq!(share_presses(2, false, true, 1), 1, "asked again and it came");
}

fn ok_preview() -> Preview { Preview { width: 1, height: 1, rgba: vec![0, 0, 0, 255], anim: None } }

#[test]
fn an_original_that_fails_is_asked_again_after_one_and_three_seconds_then_the_error_stays() {
    let ctx = crate::icons::test_context();
    let mut v = Viewer::new(EventId::new("$p"), false, "p".into());
    let t0 = Instant::now();
    v.set_original(&ctx, Err(MediaError::Failed));
    assert!(!v.failed, "first failure: still on its way");
    assert!(!v.retry_due(t0) && v.retry_due(t0 + Duration::from_millis(1500)), "first retry after 1 s");
    assert!(!v.retry_due(t0 + Duration::from_secs(60)), "once only");
    v.set_original(&ctx, Err(MediaError::Deadline));
    assert!(!v.failed, "second failure: one more try");
    assert!(!v.retry_due(t0 + Duration::from_secs(2)) && v.retry_due(t0 + Duration::from_secs(4)), "second retry after 3 s");
    v.set_original(&ctx, Err(MediaError::Failed));
    assert!(v.failed && !v.retry_due(t0 + Duration::from_secs(600)), "after two retries the error stays and nothing else is asked");
}

#[test]
fn the_third_attempt_replaces_the_placeholder_and_a_gone_original_is_not_asked_again() {
    let ctx = crate::icons::test_context();
    let mut v = Viewer::new(EventId::new("$p"), false, "p".into());
    v.set_original(&ctx, Err(MediaError::Failed));
    v.set_original(&ctx, Err(MediaError::Failed));
    v.set_original(&ctx, Ok(ok_preview()));
    assert!(v.original.is_some() && !v.failed);
    let mut gone = Viewer::new(EventId::new("$q"), false, "q".into());
    gone.set_original(&ctx, Err(MediaError::NotFound));
    assert!(gone.failed && !gone.retry_due(Instant::now() + Duration::from_secs(600)));
}

#[test]
fn stepping_to_another_item_drops_the_pending_retry() {
    let ctx = crate::icons::test_context();
    let mut v = Viewer::new(EventId::new("$p"), false, "p".into());
    v.set_original(&ctx, Err(MediaError::Failed));
    v.go(&Item { id: EventId::new("$q"), video: false, name: "q".into() });
    assert!(!v.retry_due(Instant::now() + Duration::from_secs(600)) && v.retry_wait(Instant::now()).is_none());
}

#[test]
fn a_swipe_steps_while_the_original_is_asked_again() {
    for (dx, expect) in [(-120., 3), (120., 1)] {
        let mut r = Rig::broken(2);
        r.v.failed = false;
        r.v.tries = 1;
        r.v.retry_at = Some(Instant::now() + Duration::from_secs(1));
        let (a, b) = r.from_middle(dx, 0.);
        r.swipe(a, b, 12, 0.03);
        assert_eq!((r.at, r.gos), (expect, 1), "swipe {dx} while retrying");
    }
}

/// (the error label is drawn, a picture is painted) in a photo or video viewer in the given state.
fn drawn(video: bool, failed: bool, thumbnail: bool, original: bool) -> (bool, bool) {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let tex = ctx.load_texture("thumb-fixture", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default());
    let items = [Item { id: EventId::new("$m"), video, name: "m".into() }];
    let mut v = Viewer::new(items[0].id.clone(), video, "m".into());
    v.failed = failed;
    v.original = original.then(|| tex.clone());
    let mut seen = (false, false);
    for n in 0..3 {
        let raw = egui::RawInput { time: Some(f64::from(n) / 60.), screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(W, H))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), thumbnail.then_some(&tex), &items, None); });
        out.textures_delta.clear();
        let label = i18n::t("Cannot open the content");
        seen = (out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains(label))), painted_centre(&out.shapes, tex.id()).is_some());
    }
    crate::mobile::FORCE_TOUCH.set(false);
    seen
}

#[test]
fn a_photo_that_does_not_open_shows_its_thumbnail_with_the_error_and_the_placeholder_only_without_one() {
    assert_eq!(drawn(false, true, true, false), (true, true), "thumbnail, no original: the thumbnail and the error (with its Retry)");
    assert_eq!(drawn(false, true, false, false), (true, false), "neither: the placeholder with the error");
    assert_eq!(drawn(false, false, true, true), (false, true), "the original replaces the thumbnail");
    assert_eq!(drawn(true, true, true, false), (true, true), "a video that failed to play still says so");
}
