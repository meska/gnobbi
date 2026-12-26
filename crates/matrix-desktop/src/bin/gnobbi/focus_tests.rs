//! Focus of the composers after the message menu's «Reply», «Reply in thread», «Edit» (and the entries that must not touch it).
//! Frames are driven headless in the order `shell` draws them (thread panel, chat composer, overlays) and the entry is applied
//! through `touch_menu::apply`, the call both the desktop menu and the phone sheet end in.
use super::*;
use crate::touch_menu::{apply, Action};
use matrix_domain::{AccountId, RoomId, RoomScope, ScopedTimelineId};

#[test]
fn phone_jump_remains_visible_above_composer_at_each_zoom() {
    crate::mobile::FORCE_TOUCH.set(true);
    for zoom in [1., 1.2, 1.25, 1.5] {
        let ctx = crate::icons::test_context();
        let mut app = app();
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!room:t.invalid") };
        app.session.as_mut().unwrap().messages = Some(matrix_desktop::DemoHistory::new(scope, 50));
        app.session.as_mut().unwrap().draft = "1\n2\n3\n4\n5\n6".into();
        app.list_open = false;
        let t = app.tokens.clone();
        let mut tray = crate::composer_state::Tray::default();
        tray.toggle(0., 0.);
        ctx.data_mut(|d| d.insert_temp(id(composer::TRAY_ID), tray));
        for frame in 0..40 {
            if frame == 12 || frame == 28 {
                let session = app.session.as_mut().unwrap();
                let matrix_domain::TimelineId::Server(event) = session.messages.as_ref().unwrap().events()[20].id.id.clone() else { panic!() };
                session.search_jump = Some((event, false));
            }
            if frame == 24 {
                ctx.data_mut(|d| d.insert_temp(id(composer::TRAY_ID), crate::composer_state::Tray::default()));
            }
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.) / zoom)),
                safe_area_insets: Some(egui::SafeAreaInsets(egui::epaint::MarginF32 { top: 59. / zoom, bottom: 34. / zoom, ..Default::default() })),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let ui = &mut crate::mobile::safe_ui(ui, egui::Color32::BLACK);
                egui::Panel::top("header").exact_size(64.).show(ui, |_| {});
                app.composer_bar(ui, &t, false);
                app.timeline_panel(ui, &t, false);
            });
            out.textures_delta.clear();
            if frame == 23 || frame == 39 {
                let visible = &app.session.as_ref().unwrap().heights.visible;
                assert!(visible.iter().any(|(i, _)| *i == 20), "zoom {zoom}, frame {frame}: destination obscured, visible {visible:?}");
            }
        }
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

/// Turned on its side the phone draws the composer inline; upright again its layer is new, and must not land over what covers the screen.
#[test]
fn phone_composer_stays_under_full_screen_overlays_after_a_rotation() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    app.session.as_mut().unwrap().viewer = Some(viewer::Viewer::new(matrix_domain::EventId::new("$photo"), false, "a.png".into()));
    let t = app.tokens.clone();
    let upright = egui::vec2(440., 956.);
    for size in [upright, egui::vec2(956., 440.), upright] {
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                app.composer_bar(ui, &t, false);
                app.session.as_mut().unwrap().show_viewer(ui.ctx());
            });
            out.textures_delta.clear();
        }
    }
    let at = egui::pos2(220., 930.);
    let covered = ctx.layer_id_at(at).map(|l| l.id);
    app.session.as_mut().unwrap().viewer = None;
    for _ in 0..4 {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, upright)), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| { app.composer_bar(ui, &t, false); app.timeline_panel(ui, &t, false); });
        out.textures_delta.clear();
    }
    let closed = ctx.layer_id_at(at).map(|l| l.id);
    crate::mobile::FORCE_TOUCH.set(false);
    assert_eq!(covered, Some(id("viewer-full")), "the composer covers the bottom of the viewer");
    assert_eq!(closed, Some(id("phone-composer-overlay")), "the composer is under the timeline");
}

const CHAT: &str = "composer-text";
const THREAD_FIELD: &str = "composer-text-thread";

#[test]
fn wide_touch_composer_keeps_legacy_bottom_geometry() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    let t = app.tokens.clone();
    for _ in 0..4 {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 900.))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| app.composer_bar(ui, &t, false));
        out.textures_delta.clear();
    }
    let bottom = ctx.read_response(id("composer-voice")).expect("voice button").rect.bottom();
    crate::mobile::FORCE_TOUCH.set(false);
    assert!((bottom - 897.).abs() < 0.1, "wide touch bottom {bottom}, expected legacy 897");
}

#[test]
fn phone_emoji_tray_drag_does_not_dismiss() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    app.list_open = false;
    let mut tray = crate::composer_state::Tray::default();
    tray.toggle(0., 0.);
    ctx.data_mut(|d| d.insert_temp(id(composer::TRAY_ID), tray));
    let t = app.tokens.clone();
    let mut frame = |events| {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| { app.composer_bar(ui, &t, false); app.timeline_panel(ui, &t, false); });
        out.textures_delta.clear();
    };
    for _ in 0..12 { frame(vec![]); }
    let from = egui::pos2(200., 700.);
    frame(vec![egui::Event::PointerMoved(from)]);
    frame(vec![egui::Event::PointerButton { pos: from, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }]);
    frame(vec![egui::Event::PointerMoved(egui::pos2(205., 760.))]);
    assert!(panel_open(&ctx), "drag inside emoji tray closed it");
    frame(vec![egui::Event::PointerButton { pos: egui::pos2(205., 760.), button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }]);
    let above = egui::pos2(200., 300.);
    frame(vec![egui::Event::PointerMoved(above)]);
    frame(vec![egui::Event::PointerButton { pos: above, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }]);
    frame(vec![egui::Event::PointerMoved(egui::pos2(205., 360.))]);
    assert!(!panel_open(&ctx), "pull above composer did not close tray");
    crate::mobile::FORCE_TOUCH.set(false);
}

#[test]
fn phone_composer_stays_at_safe_bottom_on_every_emitted_frame() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!room:t.invalid") };
    app.session.as_mut().unwrap().messages = Some(matrix_desktop::DemoHistory::new(scope, 50));
    let t = app.tokens.clone();
    for state in 0..9 {
        let s = app.session.as_mut().unwrap();
        match state {
            1 => s.draft = "1\n2\n3\n4\n5\n6".into(),
            2 => s.draft.clear(),
            3 => s.begin(composer::Mode::Reply),
            4 => s.cancel_target(),
            5 => s.attachment = Some(crate::attach::Pending::single("file.png".into(), vec![1], None)),
            6 => s.attachment = None,
            7 => {
                let scope = s.messages.as_ref().unwrap().scope().clone();
                let member = matrix_engine::operations::Member { user_id: "@marco:fixture.invalid".into(), name: "Marco".into(), avatar: None, role: matrix_domain::role::MemberRole::Member };
                s.members = Some(crate::members::MemberList::new(scope, vec![member], "@me:fixture.invalid", &Default::default(), (0, 0, 0)));
                s.draft = "@Mar".into();
                ctx.memory_mut(|m| m.request_focus(id(CHAT)));
            }
            8 => s.draft = "@Mar\none\ntwo\nthree\nfour\nfive".into(),
            _ => {}
        }
        for frame in 0..8 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), safe_area_insets: Some(egui::SafeAreaInsets(egui::epaint::MarginF32 { top: 59., bottom: 300., ..Default::default() })), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let ui = &mut crate::mobile::safe_ui(ui, egui::Color32::BLACK);
                app.composer_bar(ui, &t, false);
                app.timeline_panel(ui, &t, false);
            });
            let bar = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill.a() == 204 && r.rect.width() > 430. => Some((r.rect, s.clip_rect)),
                _ => None,
            });
            out.textures_delta.clear();
            if state == 0 && frame == 0 && bar.is_none() { continue; }
            let (bar, clip) = bar.expect("composer must paint on every emitted frame");
            assert!((bar.bottom() - 600.).abs() < 1., "composer detached: {bar:?}");
            assert!(clip.contains_rect(bar.shrink(1.)), "composer clipped: {bar:?} vs {clip:?}");
            if state == 7 && frame == 7 {
                assert!(ctx.data(|d| d.get_temp::<egui::Rect>(id(CHAT).with("rect"))).is_some(), "mention popup did not open");
            }
        }
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

#[test]
fn phone_composer_resizes_without_a_detached_frame_at_each_zoom() {
    crate::mobile::FORCE_TOUCH.set(true);
    for zoom in [1., 1.2, 1.25, 1.5] {
        let ctx = crate::icons::test_context();
        let mut app = app();
        let t = app.tokens.clone();
        for draft in ["", "one\ntwo\nthree\nfour\nfive", ""] {
            app.session.as_mut().unwrap().draft = draft.into();
            for frame in 0..5 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.) / zoom)),
                    safe_area_insets: Some(egui::SafeAreaInsets(egui::epaint::MarginF32 { top: 59. / zoom, bottom: 300. / zoom, ..Default::default() })),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    let ui = &mut crate::mobile::safe_ui(ui, egui::Color32::BLACK);
                    app.composer_bar(ui, &t, false);
                    app.timeline_panel(ui, &t, false);
                });
                let bar = out.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.fill.a() == 204 && r.rect.width() > 430. / zoom => Some((r.rect, s.clip_rect)),
                    _ => None,
                });
                out.textures_delta.clear();
                if draft.is_empty() && frame == 0 && bar.is_none() { continue; }
                let (bar, clip) = bar.expect("composer must paint");
                assert!((bar.bottom() - 600. / zoom).abs() < 1., "zoom {zoom}: detached {bar:?}");
                assert!(clip.contains_rect(bar.shrink(1.)), "zoom {zoom}: clipped {bar:?} vs {clip:?}");
            }
        }
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

#[test]
fn phone_real_composer_background_is_translucent() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    let t = app.tokens.clone();
    let mut out = egui::FullOutput::default();
    for _ in 0..4 {
        out.textures_delta.clear();
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), ..Default::default() };
        out = ctx.run_ui(input, |ui| app.composer_bar(ui, &t, false));
    }
    out.textures_delta.clear();
    crate::mobile::FORCE_TOUCH.set(false);
    let alpha = out.shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Rect(r) if r.rect.width() >= 435. && (r.rect.bottom() - 900.).abs() < 1. => Some(r.fill.a()),
        _ => None,
    }).expect("real composer background painted");
    assert!((179..=217).contains(&alpha), "real phone composer alpha {alpha}, expected 179..=217");
}

#[test]
fn phone_overlay_tracks_multiline_height_and_returns_to_bottom() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    let t = app.tokens.clone();
    let mut heights = Vec::new();
    for draft in ["", "one\ntwo\nthree\nfour", ""] {
        app.session.as_mut().unwrap().draft = draft.into();
        let mut bar = None;
        for _ in 0..8 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.composer_bar(ui, &t, false));
            bar = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.rect.width() >= 435. && r.fill.a() == 204 => Some(r.rect),
                _ => None,
            });
            out.textures_delta.clear();
        }
        let bar = bar.expect("composer background");
        assert!(bar.right() <= 436., "composer exceeds viewport: {bar:?}");
        assert!((bar.bottom() - 900.).abs() < 1., "composer not at bottom: {bar:?}; cached={:?}", ctx.data(|d| d.get_temp::<f32>(egui::Id::new("phone-composer-height"))));
        heights.push(bar.height());
    }
    crate::mobile::FORCE_TOUCH.set(false);
    assert!(heights[1] > heights[0] + 10., "composer did not grow: {heights:?}");
    assert!((heights[2] - heights[0]).abs() < 1., "composer did not shrink: {heights:?}");
}

#[test]
fn phone_overlay_accepts_composer_click_and_timeline_scroll() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!room:t.invalid") };
    app.session.as_mut().unwrap().messages = Some(matrix_desktop::DemoHistory::new(scope, 50));
    let t = app.tokens.clone();
    let at_bottom = std::cell::Cell::new(true);
    let mut frame = |events: Vec<egui::Event>| {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| { app.composer_bar(ui, &t, false); app.timeline_panel(ui, &t, false); });
        at_bottom.set(app.session.as_ref().unwrap().heights.at_bottom);
        out.textures_delta.clear();
    };
    for _ in 0..12 { frame(vec![]); }
    let height = ctx.data(|d| d.get_temp::<f32>(egui::Id::new("phone-composer-height"))).unwrap();
    let bar = egui::Rect::from_min_max(egui::pos2(0., 900. - height), egui::pos2(436., 900.));
    for id in [CHAT, "composer-emoji-button", "composer-voice", "composer-attach"] {
        let response = ctx.read_response(egui::Id::new(id)).expect(id);
        assert!(bar.contains_rect(response.rect), "{id} hit target outside visible composer: {:?} vs {bar:?}", response.rect);
    }
    let field = ctx.read_response(egui::Id::new(CHAT)).expect("composer field").rect.center();
    let button = |pressed| egui::Event::PointerButton { pos: field, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(vec![egui::Event::PointerMoved(field)]);
    frame(vec![button(true)]);
    frame(vec![button(false)]);
    assert!(ctx.memory(|m| m.has_focus(egui::Id::new(CHAT))), "composer did not receive click");
    let at = egui::pos2(200., 400.);
    frame(vec![egui::Event::PointerMoved(at)]);
    frame(vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., 300.), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }]);
    for _ in 0..8 { frame(vec![]); }
    assert!(!at_bottom.get(), "timeline did not receive scroll");
    let height = ctx.data(|d| d.get_temp::<f32>(egui::Id::new("phone-composer-height"))).unwrap();
    let down = egui::pos2(400., 900. - height - 36.);
    let click_down = |pressed| egui::Event::PointerButton { pos: down, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(vec![egui::Event::PointerMoved(down)]);
    frame(vec![click_down(true)]);
    frame(vec![click_down(false)]);
    for _ in 0..20 { frame(vec![]); }
    assert!(at_bottom.get(), "timeline button above composer did not receive click");
    drop(frame);
    crate::mobile::FORCE_TOUCH.set(false);
}

#[test]
fn phone_timeline_extends_under_the_real_composer() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    let t = app.tokens.clone();
    let mut room_bottom = 0.;
    let mut timeline_bottom = 0.;
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| {
        room_bottom = ui.available_rect_before_wrap().bottom();
        app.composer_bar(ui, &t, false);
        timeline_bottom = ui.available_rect_before_wrap().bottom();
        app.timeline_panel(ui, &t, false);
    });
    out.textures_delta.clear();
    crate::mobile::FORCE_TOUCH.set(false);
    assert!((room_bottom - timeline_bottom).abs() < 1., "timeline stops at {timeline_bottom}, room bottom {room_bottom}; composer is not an overlay");
}

#[test]
fn phone_timeline_tail_leaves_room_for_the_composer() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!room:t.invalid") };
    app.session.as_mut().unwrap().messages = Some(matrix_desktop::DemoHistory::new(scope, 50));
    let t = app.tokens.clone();
    let mut bar_height = 0.;
    let mut bubble_bottom = None::<f32>;
    for _ in 0..10 {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            app.composer_bar(ui, &t, false);
            crate::layout_boxes::set(ui.ctx(), true);
            app.timeline_panel(ui, &t, false);
        });
        bar_height = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.rect.width() >= 435. && (r.rect.bottom() - 900.).abs() < 1. && r.fill.a() == 204 => Some(r.rect.height()),
            _ => None,
        }).unwrap_or(0.);
        bubble_bottom = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.stroke.color == egui::Color32::from_rgb(255, 64, 64) => Some(r.rect.bottom()),
            _ => None,
        }).reduce(f32::max);
        out.textures_delta.clear();
    }
    crate::mobile::FORCE_TOUCH.set(false);
    let last = bubble_bottom.expect("last message bubble painted");
    assert!(bar_height > 0. && 900. - last >= bar_height - 1., "tail {} is less than measured composer height {bar_height}", 900. - last);
}

fn id(name: &str) -> egui::Id { egui::Id::new(name) }
fn has_focus(ctx: &egui::Context, name: &str) -> bool { ctx.memory(|m| m.has_focus(id(name))) }

/// A real app (no network) with an open room of three messages, the first one selected as a click on its menu leaves it.
fn app() -> App {
    let dir = std::env::temp_dir().join(format!("gnobbi-focus-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut app = App::new(Some(&dirs), dir.join("root"), None, None, false);
    let _ = std::fs::remove_dir_all(&dir);
    let s = app.session.as_mut().expect("session");
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!room:t.invalid") };
    s.messages = Some(matrix_desktop::DemoHistory::new(scope.clone(), 3));
    let target = ScopedTimelineId { scope, id: matrix_domain::TimelineId::Server(matrix_domain::EventId::new("$demo-1:fixture.invalid")) };
    assert!(s.ops.select(target), "selecting the message");
    app
}

/// One frame at 1280 pt: `before` is applied ahead of the panels (the thread opens in the frame it is drawn), `after` where the menu draws.
fn frame(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>, before: Option<Action>, after: Option<Action>) {
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))), events, ..Default::default() };
    let t = app.tokens.clone();
    let mut out = ctx.run_ui(input, |ui| {
        if let Some(a) = before { apply(ui.ctx(), app.session.as_mut().unwrap(), a); }
        app.thread_panel(ui, &t, false, None);
        app.composer_bar(ui, &t, false);
        if let Some(a) = after { apply(ui.ctx(), app.session.as_mut().unwrap(), a); }
    });
    out.textures_delta.clear();
}

/// A window with the text focus, both composers laid out, nothing focused.
fn ready() -> (egui::Context, App) {
    let ctx = crate::icons::test_context();
    let mut app = app();
    frame(&ctx, &mut app, vec![egui::Event::WindowFocused(true)], None, None);
    for _ in 0..3 { frame(&ctx, &mut app, vec![], None, None); }
    assert!(!has_focus(&ctx, CHAT) && !has_focus(&ctx, THREAD_FIELD), "nothing is focused before the action");
    (ctx, app)
}

fn settle(ctx: &egui::Context, app: &mut App) { for _ in 0..3 { frame(ctx, app, vec![], None, None); } }

/// Types «ciao» as the platform does: one text event.
fn type_ciao(ctx: &egui::Context, app: &mut App) { frame(ctx, app, vec![egui::Event::Text("ciao".into())], None, None); }

fn thread_draft(app: &App) -> String { app.session.as_ref().unwrap().thread.as_ref().map(|t| t.draft.clone()).unwrap_or_default() }
fn chat_draft(app: &App) -> String { app.session.as_ref().unwrap().draft.clone() }

#[test]
fn reply_focuses_the_chat_composer_and_typing_lands_there() {
    let (ctx, mut app) = ready();
    frame(&ctx, &mut app, vec![], None, Some(Action::Reply));
    settle(&ctx, &mut app);
    assert!(app.session.as_ref().unwrap().target.as_ref().is_some_and(|(_, m)| *m == composer::Mode::Reply), "reply mode");
    assert!(has_focus(&ctx, CHAT), "the chat composer has the focus");
    type_ciao(&ctx, &mut app);
    assert_eq!(chat_draft(&app), "ciao");
}

#[test]
fn edit_focuses_the_chat_composer_and_typing_lands_there() {
    let (ctx, mut app) = ready();
    frame(&ctx, &mut app, vec![], None, Some(Action::Edit));
    settle(&ctx, &mut app);
    assert!(app.session.as_ref().unwrap().target.as_ref().is_some_and(|(_, m)| *m == composer::Mode::Edit), "edit mode");
    assert!(has_focus(&ctx, CHAT), "the chat composer has the focus");
    type_ciao(&ctx, &mut app);
    assert!(chat_draft(&app).ends_with("ciao"), "{:?}", chat_draft(&app));
}

#[test]
fn reply_in_thread_focuses_the_thread_composer_not_the_chat_one() {
    // The menu draws after the panels: the thread opens in the next frame. Or the thread opens ahead of the panels, in the same frame.
    for (before, after) in [(None, Some(Action::Thread)), (Some(Action::Thread), None)] {
        let (ctx, mut app) = ready();
        frame(&ctx, &mut app, vec![], before, after);
        settle(&ctx, &mut app);
        assert!(app.session.as_ref().unwrap().thread.is_some(), "the thread is open");
        assert!(has_focus(&ctx, THREAD_FIELD), "the thread composer has the focus (before: {before:?})", before = before.is_some());
        assert!(!has_focus(&ctx, CHAT), "the chat composer does not");
        type_ciao(&ctx, &mut app);
        assert_eq!((thread_draft(&app).as_str(), chat_draft(&app).as_str()), ("ciao", ""));
    }
}

#[test]
fn the_focus_is_asked_once_and_the_user_can_move_it() {
    let (ctx, mut app) = ready();
    frame(&ctx, &mut app, vec![], None, Some(Action::Thread));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, THREAD_FIELD));
    // The user clicks into the chat composer: it keeps the focus in the following frames.
    ctx.memory_mut(|m| m.request_focus(id(CHAT)));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, CHAT) && !has_focus(&ctx, THREAD_FIELD), "the old request is not applied again");
    // And again for the other way: Reply, then the user leaves the field.
    frame(&ctx, &mut app, vec![], None, Some(Action::Reply));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, CHAT));
    ctx.memory_mut(|m| m.request_focus(id(THREAD_FIELD)));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, THREAD_FIELD) && !has_focus(&ctx, CHAT), "the reply's request is not applied again");
    ctx.memory_mut(|m| m.surrender_focus(id(THREAD_FIELD)));
    settle(&ctx, &mut app);
    assert!(!has_focus(&ctx, CHAT) && !has_focus(&ctx, THREAD_FIELD), "nobody takes the focus back");
}

#[test]
fn other_entries_leave_the_focus_alone() {
    for action in [Action::Copy, Action::Forward] {
        let (ctx, mut app) = ready();
        frame(&ctx, &mut app, vec![], None, Some(action));
        settle(&ctx, &mut app);
        assert!(!has_focus(&ctx, CHAT) && !has_focus(&ctx, THREAD_FIELD), "{action:?} must not focus a composer");
    }
    // The composer the user is in keeps it when an unrelated entry is chosen.
    let (ctx, mut app) = ready();
    ctx.memory_mut(|m| m.request_focus(id(CHAT)));
    settle(&ctx, &mut app);
    frame(&ctx, &mut app, vec![], None, Some(Action::Copy));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, CHAT));
}

/// Control: the harness itself sees a focus and delivers the text, so a red test above means the app, not the frames.
#[test]
fn harness_control_a_plain_focus_request_takes_the_text() {
    let (ctx, mut app) = ready();
    frame(&ctx, &mut app, vec![], Some(Action::Thread), None);
    ctx.memory_mut(|m| m.request_focus(id(THREAD_FIELD)));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, THREAD_FIELD) && !has_focus(&ctx, CHAT));
    type_ciao(&ctx, &mut app);
    assert_eq!((thread_draft(&app).as_str(), chat_draft(&app).as_str()), ("ciao", ""));
    ctx.memory_mut(|m| m.request_focus(id(CHAT)));
    settle(&ctx, &mut app);
    type_ciao(&ctx, &mut app);
    assert_eq!(chat_draft(&app), "ciao");
}

/// One frame at phone width: the panel's bar counts as drawn in the frame before.
fn phone_frame<R>(ctx: &egui::Context, events: Vec<egui::Event>, f: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(id("composer-tray-seen"), frame));
    let (mut got, mut f) = (None, Some(f));
    let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), events, ..Default::default() }, |ui| got = Some(f.take().unwrap()(ui)));
    out.textures_delta.clear();
    got.unwrap()
}

fn back_key() -> Vec<egui::Event> {
    // The release too: a key still down would not count as pressed again.
    [true, false].map(|pressed| egui::Event::Key { key: egui::Key::BrowserBack, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }).into()
}

fn panel_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<crate::composer_state::Tray>(id(composer::TRAY_ID))).unwrap_or_default().open()
}

/// Android's Back through the app: the viewer first, then the message menu, then the panel, then the chat.
#[test]
fn back_closes_the_topmost_thing_first() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    app.list_open = false;
    let mut tray = crate::composer_state::Tray::default();
    tray.toggle(0., 0.);
    ctx.data_mut(|d| d.insert_temp(id(composer::TRAY_ID), tray));
    let s = app.session.as_mut().unwrap();
    s.viewer = Some(crate::viewer::Viewer::new(matrix_domain::EventId::new("$photo:t.invalid"), false, "photo".into()));
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!room:t.invalid") };
    let target = ScopedTimelineId { scope, id: matrix_domain::TimelineId::Server(matrix_domain::EventId::new("$demo-1:fixture.invalid")) };
    let rect = egui::Rect::from_min_size(egui::pos2(50., 300.), egui::vec2(200., 40.));
    s.lift = Some(crate::touch_menu::Lift::new(target, rect, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 700.)), false));
    let back = |app: &mut App| phone_frame(&ctx, back_key(), |ui| app.back_swipe(ui, true));
    assert_eq!(back(&mut app), None);
    assert!(app.session.as_ref().unwrap().viewer.is_none() && app.session.as_ref().unwrap().lift.is_some() && panel_open(&ctx) && !app.list_open, "viewer closed, the rest stays");
    assert_eq!(back(&mut app), None);
    assert!(panel_open(&ctx) && !app.list_open, "menu closed (the panel below it stays)");
    app.session.as_mut().unwrap().lift = None;
    assert_eq!(back(&mut app), None);
    assert!(!panel_open(&ctx), "panel closed"); assert!(!app.list_open, "list_open after panel close");
    assert_eq!(back(&mut app), Some(mobile::BackDrag::Released(true)));
    assert!(app.list_open, "the chat leaves for the list");
    crate::mobile::FORCE_TOUCH.set(false);
}

/// A panel whose bar is covered by a side panel is not there to close: the first Back leaves the chat.
#[test]
fn back_leaves_the_chat_at_once_when_the_panel_is_not_on_screen() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    app.list_open = false;
    let mut tray = crate::composer_state::Tray::default();
    tray.toggle(0., 0.);
    ctx.data_mut(|d| d.insert_temp(id(composer::TRAY_ID), tray));
    for _ in 0..4 { phone_frame(&ctx, vec![], |_| {}); }
    ctx.data_mut(|d| d.insert_temp(id("composer-tray-seen"), 0u64));
    let mut got = None;
    ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), events: back_key(), ..Default::default() }, |ui| got = app.back_swipe(ui, true)).textures_delta.clear();
    assert_eq!((got, app.list_open), (Some(mobile::BackDrag::Released(true)), true));
    crate::mobile::FORCE_TOUCH.set(false);
}

/// A pull down on the timeline, drawn by the app, closes the panel.
#[test]
fn the_apps_timeline_closes_the_panel_on_a_pull() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    app.list_open = false;
    let mut tray = crate::composer_state::Tray::default();
    tray.toggle(0., 0.);
    ctx.data_mut(|d| d.insert_temp(id(composer::TRAY_ID), tray));
    let t = app.tokens.clone();
    let (from, to) = (egui::pos2(200., 200.), egui::pos2(205., 260.));
    let b = |pressed, pos| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    for events in [vec![], vec![egui::Event::PointerMoved(from)], vec![b(true, from)], vec![egui::Event::PointerMoved(to)]] {
        phone_frame(&ctx, events, |ui| app.timeline_panel(ui, &t, false));
    }
    assert!(!panel_open(&ctx), "the pull closed the panel");
    crate::mobile::FORCE_TOUCH.set(false);
}
