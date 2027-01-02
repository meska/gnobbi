//! The controls over the media fade away after a few idle seconds, and the cases where they must not.
//! Child module of `viewer` (reads its private items).
use super::*;
use eframe::egui::{pos2, vec2, Event, Pos2, Rect};
use matrix_desktop::video_player::{FullscreenView, PlayerState};

/// One viewer on a clock: every `frame` is at the given second.
struct Rig {
    ctx: egui::Context,
    v: Viewer,
    size: egui::Vec2,
    items: Vec<Item>,
    now: f64,
    /// What the last frame asked: when to draw again, and the alphas of the dark discs painted.
    repaint: Duration,
    ink: Vec<u8>,
    cursor: egui::CursorIcon,
    controls: Vec<Control>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        crate::mobile::FORCE_TOUCH.set(false);
        crate::mobile::FORCE_REDUCE_MOTION.set(false);
    }
}

fn tex(ctx: &egui::Context) -> egui::TextureHandle {
    ctx.load_texture("idle-fixture", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default())
}

impl Rig {
    fn new(touch: bool, video: bool) -> Self {
        crate::mobile::FORCE_TOUCH.set(touch);
        let ctx = crate::icons::test_context();
        let items: Vec<Item> = ["$a", "$b"].into_iter().map(|id| Item { id: EventId::new(id), video, name: id.into() }).collect();
        let mut v = Viewer::new(items[0].id.clone(), video, "clip".into());
        v.original = Some(tex(&ctx));
        let size = if touch { vec2(436., 800.) } else { vec2(1280., 800.) };
        let mut rig = Self { ctx, v, size, items, now: 0., repaint: Duration::ZERO, ink: Vec::new(), cursor: Default::default(), controls: Vec::new() };
        if video { rig.state(PlayerState::Playing); }
        rig.at(0., vec![]);
        rig
    }

    fn state(&mut self, state: PlayerState) {
        self.v.set_video(Some((Some(tex(&self.ctx)), FullscreenView { state, muted: true, volume: 100, position: 1., duration: 10. })));
    }

    fn at(&mut self, secs: f64, events: Vec<Event>) -> &mut Self {
        self.now = secs;
        let raw = egui::RawInput { time: Some(secs), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)), events, ..Default::default() };
        let (v, items) = (&mut self.v, &self.items);
        let mut out = self.ctx.run_ui(raw, |ui| { v.show(ui.ctx(), None, items, None); });
        out.textures_delta.clear();
        self.controls.extend(self.v.take_controls());
        self.cursor = out.platform_output.cursor_icon;
        self.repaint = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        fn walk(s: &egui::Shape, into: &mut Vec<u8>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                egui::Shape::Rect(r) if [r.fill.r(), r.fill.g(), r.fill.b()] == [0; 3] && r.fill.a() > 0 => into.push(r.fill.a()),
                _ => {}
            }
        }
        self.ink.clear();
        out.shapes.iter().for_each(|s| walk(&s.shape, &mut self.ink));
        self
    }

    /// Frames every 100 ms up to `secs`, as a playing video or a running clock gives.
    fn until(&mut self, secs: f64) -> &mut Self {
        while self.now + 0.1 < secs {
            let next = self.now + 0.1;
            self.at(next, vec![]);
        }
        self.at(secs, vec![])
    }

    fn shown(&self) -> bool {
        !self.v.bare
    }

    /// A tap or click: press and release in two frames, 50 ms apart.
    fn tap(&mut self, secs: f64, at: Pos2) -> &mut Self {
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.at(secs, vec![Event::PointerMoved(at), button(true)]).at(secs + 0.05, vec![button(false)]);
        if crate::mobile::touch() { self.at(secs + 0.1, vec![Event::PointerGone]); }
        self
    }

    fn centre(&self) -> Pos2 {
        pos2(self.size.x / 2., self.size.y / 2.)
    }
}

#[test]
fn the_controls_leave_after_three_idle_seconds_on_every_screen() {
    for touch in [true, false] {
        for video in [false, true] {
            let mut r = Rig::new(touch, video);
            r.until(2.8);
            assert!(r.shown(), "touch={touch} video={video}: too early");
            r.until(3.3);
            assert!(!r.shown(), "touch={touch} video={video}: still there");
        }
    }
    // Sideways, and in the narrow separate window: the same code.
    for (touch, size) in [(true, vec2(800., 436.)), (false, vec2(500., 700.))] {
        let mut r = Rig::new(touch, false);
        r.size = size;
        r.until(3.3);
        assert!(!r.shown(), "{size:?}");
    }
}

#[test]
fn they_fade_out_and_back_and_then_nothing_redraws() {
    let mut r = Rig::new(true, false);
    r.until(2.8);
    assert!(!r.ink.is_empty() && r.ink.iter().all(|a| *a == OVERLAY_ALPHA), "{:?}", r.ink);
    r.until(3.1);
    assert!(!r.shown() && r.ink.iter().any(|a| (1..OVERLAY_ALPHA).contains(a)), "half way out: {:?}", r.ink);
    r.until(4.);
    assert!(r.ink.is_empty(), "gone: {:?}", r.ink);
    assert_eq!(r.repaint, Duration::MAX, "nothing left to draw");
}

#[test]
fn an_idle_picture_wakes_the_app_once_when_the_time_is_up() {
    let mut r = Rig::new(false, false);
    r.until(1.);
    assert!(r.repaint > Duration::from_millis(1500) && r.repaint <= Duration::from_secs(2), "{:?}", r.repaint);
}

#[test]
fn reduce_motion_removes_them_with_no_fade() {
    let mut r = Rig::new(true, false);
    crate::mobile::FORCE_REDUCE_MOTION.set(true);
    r.until(2.9).at(3.01, vec![]).at(3.02, vec![]);
    assert!(!r.shown() && r.ink.is_empty(), "{:?}", r.ink);
}

#[test]
fn a_tap_brings_them_back_and_restarts_the_count() {
    let mut r = Rig::new(true, false);
    r.until(4.);
    let at = r.centre();
    r.tap(4., at);
    assert!(r.shown());
    r.until(6.8);
    assert!(r.shown(), "the count restarted at the tap");
    r.until(7.4);
    assert!(!r.shown());
}

#[test]
fn a_tap_on_a_visible_control_acts_and_restarts_the_count() {
    let mut r = Rig::new(true, true);
    r.until(2.);
    // Play/pause, bottom left above the counter row.
    let side = crate::mobile::target(TOUCH_CONTROL);
    let at = pos2(OVERLAY_INSET + side / 2., r.size.y - crate::metrics::button() - 8. - OVERLAY_INSET - side / 2.);
    r.tap(2., at);
    assert_eq!(r.controls, vec![Control::TogglePlay]);
    r.until(4.8);
    assert!(r.shown());
    r.until(5.4);
    assert!(!r.shown());
}

#[test]
fn on_a_tablet_the_tap_that_brings_them_back_does_not_pause() {
    let mut r = Rig::new(true, true);
    r.size = vec2(1024., 768.);
    r.until(4.);
    let at = r.centre();
    r.tap(4., at);
    assert!(r.shown() && r.controls.is_empty(), "{:?}", r.controls);
}

#[test]
fn a_paused_finished_loading_or_broken_video_keeps_them() {
    for state in [PlayerState::Paused, PlayerState::Loading, PlayerState::Error, PlayerState::Idle] {
        let mut r = Rig::new(true, true);
        r.state(state);
        r.until(8.);
        assert!(r.shown(), "{state:?}");
    }
    // No player at all: the video is being fetched, or waits on its Play disc.
    let mut r = Rig::new(true, true);
    r.v.set_video(None);
    r.until(8.);
    assert!(r.shown());
}

#[test]
fn a_video_that_stops_while_they_are_away_brings_them_back() {
    for state in [PlayerState::Paused, PlayerState::Error] {
        let mut r = Rig::new(true, true);
        r.until(4.);
        assert!(!r.shown());
        r.state(state);
        r.until(4.2);
        assert!(r.shown(), "{state:?}");
    }
    // A tap still puts them away from a paused video, as before.
    let mut r = Rig::new(true, true);
    r.state(PlayerState::Paused);
    r.until(1.);
    let at = pos2(r.size.x / 2., r.size.y / 4.);
    r.tap(1., at);
    r.until(2.);
    assert!(!r.shown());
}

#[test]
fn a_picture_still_coming_or_failed_or_being_opened_keeps_them() {
    let mut r = Rig::new(true, false);
    r.v.original = None;
    r.until(8.);
    assert!(r.shown(), "loading");
    r.v.original = Some(tex(&r.ctx));
    r.until(10.8);
    assert!(r.shown(), "the count starts when it has arrived");
    r.until(11.4);
    assert!(!r.shown());
    r.v.failed = true;
    r.until(16.);
    assert!(r.shown(), "failed");
    let mut r = Rig::new(true, false);
    r.v.opening = true;
    r.until(8.);
    assert!(r.shown(), "opening");
}

#[test]
fn zoom_and_a_finger_held_down_keep_them() {
    let mut r = Rig::new(true, false);
    r.v.zoom = 2.;
    r.until(8.);
    assert!(r.shown(), "zoomed");

    // Dragging the position bar, or anything else: the finger is down.
    let mut r = Rig::new(true, true);
    let at = r.centre();
    r.at(1., vec![Event::PointerMoved(at), Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
    r.until(8.);
    assert!(r.shown(), "pressed");
}

#[test]
fn an_open_menu_keeps_them() {
    let mut r = Rig::new(true, false);
    egui::Popup::open_id(&r.ctx, egui::Id::new("some-menu"));
    // An open popup is kept alive only while it is drawn: draw it beside the viewer.
    for k in 1..80 {
        let raw = egui::RawInput { time: Some(f64::from(k) * 0.1), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, r.size)), ..Default::default() };
        let v = &mut r.v;
        let mut out = r.ctx.run_ui(raw, |ui| {
            v.show(ui.ctx(), None, &[], None);
            let anchor = ui.label("menu");
            egui::Popup::from_response(&anchor).id(egui::Id::new("some-menu")).open_memory(None).show(|ui| { ui.label("entry"); });
        });
        out.textures_delta.clear();
    }
    assert!(r.shown(), "menu open");
}

#[test]
fn a_dialog_over_the_viewer_keeps_them() {
    let mut r = Rig::new(true, false);
    for k in 1..80 {
        let raw = egui::RawInput { time: Some(f64::from(k) * 0.1), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, r.size)), ..Default::default() };
        let v = &mut r.v;
        let mut out = r.ctx.run_ui(raw, |ui| {
            v.show(ui.ctx(), None, &[], None);
            egui::Modal::new(egui::Id::new("some-dialog")).show(ui.ctx(), |ui| { ui.label("sure?"); });
        });
        out.textures_delta.clear();
    }
    assert!(r.shown());
}

#[test]
fn keyboard_focus_on_a_control_keeps_them() {
    let tab = || vec![Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }];
    let mut r = Rig::new(false, false);
    // The first stop is the picture itself; a control comes a few Tabs later.
    let small = |r: &Rig| r.ctx.memory(|m| m.focused()).and_then(|id| r.ctx.read_response(id)).is_some_and(|x| x.rect.width() < 100.);
    for _ in 0..8 {
        if small(&r) { break; }
        let t = r.now;
        r.at(t + 0.1, tab()).at(t + 0.2, vec![]);
    }
    assert!(small(&r), "Tab reaches a control");
    r.until(12.);
    assert!(r.shown());
    let focused = r.ctx.memory(|m| m.focused()).unwrap();
    r.ctx.memory_mut(|m| m.surrender_focus(focused));
    r.until(16.);
    assert!(!r.shown());
}

#[test]
fn a_screen_reader_keeps_them() {
    let mut r = Rig::new(true, false);
    r.ctx.enable_accesskit();
    r.until(12.);
    assert!(r.shown());
}

#[test]
fn moving_the_mouse_brings_them_back_and_resting_on_a_control_keeps_them() {
    let mut r = Rig::new(false, false);
    r.until(4.);
    assert!(!r.shown());
    r.at(4.1, vec![Event::PointerMoved(r.centre())]);
    assert!(r.shown());
    r.until(7.6);
    assert!(!r.shown());

    // On the close disc, top right.
    let top = if cfg!(target_os = "macos") { TITLEBAR } else { 0. };
    let half = OVERLAY_INSET + crate::metrics::button() / 2.;
    let close = pos2(r.size.x - half, top + half);
    r.at(8., vec![Event::PointerMoved(close)]);
    r.until(14.);
    assert!(r.shown(), "resting on a control");
    r.at(14.1, vec![Event::PointerMoved(r.centre())]);
    r.until(16.9);
    assert!(r.shown());
    r.until(17.6);
    assert!(!r.shown());
}

#[test]
fn a_click_with_the_mouse_at_rest_brings_them_back() {
    let mut r = Rig::new(false, false);
    r.until(4.);
    let at = r.centre();
    let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    r.at(4.1, vec![button(true)]).at(4.15, vec![button(false)]);
    assert!(r.shown());
}

#[test]
fn a_finger_that_moves_does_not_bring_them_back_and_tab_does() {
    let mut r = Rig::new(true, false);
    r.until(4.);
    r.at(4.1, vec![Event::PointerMoved(r.centre())]).at(4.2, vec![Event::PointerGone]);
    assert!(!r.shown());
    r.at(4.3, vec![Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
    assert!(r.shown());
}

#[test]
fn stepping_and_autoplay_do_not_bring_them_back() {
    let mut r = Rig::new(true, true);
    r.until(4.);
    let next = r.items[1].clone();
    r.v.go(&next);
    r.state(PlayerState::Loading);
    r.until(5.);
    assert!(!r.shown(), "the next video, loading");
    r.state(PlayerState::Playing);
    r.until(6.);
    assert!(!r.shown(), "playing");

    // The end of a video that autoplay is about to leave.
    let mut r = Rig::new(true, true);
    r.v.set_autoplay(Some(true));
    r.until(4.);
    r.state(PlayerState::Paused);
    r.until(5.);
    assert!(!r.shown(), "autoplay goes on");
    // The last one has nowhere to go: it is simply finished.
    let last = r.items[1].clone();
    r.v.go(&last);
    r.v.set_autoplay(Some(true));
    r.state(PlayerState::Playing);
    r.until(9.);
    assert!(!r.shown());
    r.state(PlayerState::Paused);
    r.until(9.2);
    assert!(r.shown());
}

#[test]
fn on_the_desktop_any_key_brings_them_back() {
    let key = |key| vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }];
    for events in [key(egui::Key::ArrowRight), key(egui::Key::Space), key(egui::Key::A), key(egui::Key::ShiftLeft), vec![Event::Text("?".into())], vec![Event::Copy]] {
        let mut r = Rig::new(false, false);
        r.until(4.);
        assert!(!r.shown());
        r.at(4.1, events.clone());
        assert!(r.shown(), "{events:?}");
    }
    // A hardware keyboard on a touch screen: only Tab, as before.
    let mut r = Rig::new(true, false);
    r.until(4.);
    r.at(4.1, key(egui::Key::A));
    assert!(!r.shown());
}

#[test]
fn the_pointer_over_the_media_leaves_with_the_controls_on_the_desktop_only() {
    use egui::CursorIcon;
    let mut r = Rig::new(false, false);
    let at = pos2(r.size.x / 2., r.size.y / 3.);
    r.at(0.1, vec![Event::PointerMoved(at)]).until(1.);
    assert_ne!(r.cursor, CursorIcon::None, "with the controls");
    r.until(5.);
    assert!(!r.shown());
    assert_eq!(r.cursor, CursorIcon::None);
    r.at(5.1, vec![Event::PointerMoved(at + vec2(5., 0.))]);
    assert_ne!(r.cursor, CursorIcon::None, "back with them");
    // Where the top row was: the media runs under it, so the pointer leaves there too.
    r.until(9.);
    r.at(9.1, vec![Event::PointerMoved(pos2(r.size.x / 2., 4.))]).until(13.);
    r.v.bare = true;
    r.at(13.1, vec![]).at(13.2, vec![]);
    assert_eq!(r.cursor, CursorIcon::None, "the media is the whole window");

    let mut r = Rig::new(true, false);
    let at = r.centre();
    r.at(0.1, vec![Event::PointerMoved(at)]).until(5.);
    assert!(!r.shown());
    assert_ne!(r.cursor, CursorIcon::None, "never on touch");
}

/// The disc alphas of the first frames of a viewer opened again after one closed with its controls on screen.
fn second_opening(r: &mut Rig) -> Vec<Vec<u8>> {
    r.until(1.);
    r.v = Viewer::new(r.items[0].id.clone(), false, "clip".into());
    r.v.original = Some(tex(&r.ctx));
    [1.05, 1.1, 1.15, 1.2, 1.5].into_iter().map(|t| r.at(t, vec![]).ink.clone()).collect()
}

#[test]
fn the_controls_fade_in_at_every_opening() {
    for touch in [true, false] {
        let mut r = Rig::new(touch, false);
        let frames = second_opening(&mut r);
        assert!(frames[1].iter().any(|a| (1..OVERLAY_ALPHA).contains(a)), "touch={touch}: half way in: {frames:?}");
        assert!(frames[4].iter().all(|a| *a == OVERLAY_ALPHA) && !frames[4].is_empty(), "touch={touch}: {frames:?}");
        // Stepping is not an opening.
        let next = r.items[1].clone();
        r.v.go(&next);
        r.v.original = Some(tex(&r.ctx));
        r.at(1.55, vec![]);
        assert_eq!(r.ink, frames[4], "touch={touch}: stepping");

        let mut r = Rig::new(touch, false);
        crate::mobile::FORCE_REDUCE_MOTION.set(true);
        let frames = second_opening(&mut r);
        assert_eq!(frames[0], frames[4], "touch={touch}: reduce motion");
    }
}

#[test]
fn two_viewers_in_one_context_fade_on_their_own() {
    let mut r = Rig::new(false, false);
    let mut other = Viewer::new(r.items[1].id.clone(), false, "b".into());
    other.original = Some(tex(&r.ctx));
    // Zoomed: it keeps its controls while the first one loses its own.
    other.zoom = 2.;
    let mut ink = Vec::new();
    for k in 1..80 {
        let raw = egui::RawInput { time: Some(f64::from(k) * 0.1), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, r.size)), ..Default::default() };
        let (v, items, o) = (&mut r.v, &r.items, &mut other);
        let mut out = r.ctx.run_ui(raw, |ui| {
            v.show(ui.ctx(), None, items, None);
            o.show(ui.ctx(), None, items, None);
        });
        out.textures_delta.clear();
        ink = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if [r.fill.r(), r.fill.g(), r.fill.b()] == [0; 3] && r.fill.a() > 0 => Some(r.fill.a()),
            _ => None,
        }).collect();
    }
    assert!(r.v.bare && !other.bare);
    assert!(!ink.is_empty() && ink.iter().all(|a| *a == OVERLAY_ALPHA), "{ink:?}");
}
