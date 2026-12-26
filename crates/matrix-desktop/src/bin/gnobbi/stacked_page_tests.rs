//! One column: a page on top of the chat (info, media, members, card, search, thread) is alone on screen. The chat's header
//! and the bars under it (pinned, sending a position, room error) belong to the chat, and come back when the page is closed.
//! Drawn as `shell` draws it, headless.
use super::*;
use matrix_domain::{AccountId, EventId, RoomId, RoomScope};
use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};

const BARS: [&str; 3] = ["Pinned message", "Sending location…", "No permission here"];

fn app() -> App {
    let dir = std::env::temp_dir().join(format!("gnobbi-stacked-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
    let mut app = App::new(None, dir.join("root"), None, None, false);
    let _ = std::fs::remove_dir_all(&dir);
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:t.invalid") };
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope.clone(), name: "Recipes".into(), unread: 0, info: RoomInfo { joined_members: 2, ..Default::default() } })));
    s.rest_in(&scope, 3);
    s.draft_scope = Some(scope);
    s.pins.set([matrix_domain::pinned::PinnedEntry { event_id: "$pin".into(), ts: 1, text: "Friday at 3".into(), ..Default::default() }]);
    s.location_pending = true;
    s.room_error = Some("No permission here".into());
    app.session = Some(s);
    app
}

/// Draws a few frames; returns the texts and the buttons (label, rectangle) of the last one.
fn draw(ctx: &egui::Context, app: &mut App, width: f32, events: Vec<egui::Event>) -> (Vec<String>, Vec<(String, egui::Pos2)>) {
    fn walk(shape: &egui::Shape, into: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => into.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
            _ => {}
        }
    }
    let t = app.tokens.clone();
    let mut events = Some(events);
    let (mut texts, mut buttons) = (Vec::new(), Vec::new());
    // Past the slide from the list to the chat: while it runs the list, with its own copy of the lines, is drawn under the chat.
    for _ in 0..6 {
        std::thread::sleep(std::time::Duration::from_millis(80));
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.))), events: events.take().unwrap_or_default(), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| app.shell(ui, &t));
        out.textures_delta.clear();
        texts.clear();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
        if let Some(update) = out.platform_output.accesskit_update {
            buttons = update.nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button).filter_map(|(_, n)| {
                let b = n.bounds()?;
                Some((n.label().unwrap_or("").to_owned(), egui::pos2((b.x0 + b.x1) as f32 / 2., (b.y0 + b.y1) as f32 / 2.)))
            }).collect();
        }
    }
    (texts, buttons)
}

fn bars(texts: &[String]) -> Vec<&'static str> {
    BARS.into_iter().filter(|b| texts.iter().any(|t| t.contains(b))).collect()
}

type Open = fn(&mut Session);

fn pages() -> [(&'static str, &'static str, Open); 6] {
    [
        ("info", "Back", |s| s.info_open = true),
        ("media", "Back", |s| { s.info_open = true; s.open_shared(matrix_engine::operations::SharedTab::Media); }),
        ("members", "Back", |s| { s.info_open = true; s.members_page = true; s.members = Some(crate::members::MemberList::new(s.draft_scope.clone().unwrap(), Vec::new(), "@a:t.invalid", &Default::default(), Default::default())); }),
        ("member card", "Close card", |s| { s.info_open = true; s.profile = Some(("@b:t.invalid".into(), matrix_engine::operations::UserProfile { user_id: "@b:t.invalid".into(), name: "Bea".into(), avatar: None, verified: None, ignored: None })); }),
        ("search", "Back", |s| s.search_open = true),
        ("thread", "Close thread", |s| s.thread = Some(crate::session::ThreadState::open(EventId::new("$root"), None))),
    ]
}

#[test]
fn phone_shows_the_bars_in_the_chat_only() {
    crate::mobile::FORCE_TOUCH.set(true);
    let mut failures = Vec::new();
    for (name, close, open) in pages() {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let mut app = app();
        draw(&ctx, &mut app, 436., vec![]);
        app.list_open = false;
        let (texts, _) = draw(&ctx, &mut app, 436., vec![]);
        assert_eq!(bars(&texts), BARS, "{name}: the chat shows every bar");
        open(app.session.as_mut().unwrap());
        let (texts, buttons) = draw(&ctx, &mut app, 436., vec![]);
        if !bars(&texts).is_empty() {
            failures.push(format!("{name}: chat bars over the page: {:?}", bars(&texts)));
        }
        for gone in ["Info", "Search in room"] {
            if buttons.iter().any(|b| b.0 == gone) { failures.push(format!("{name}: chat header button «{gone}» over the page")); }
        }
        // No header above any more: the page's own «back» must not touch the top edge.
        if let Some(b) = buttons.iter().find(|b| b.0 == close || b.0 == "Back") && b.1.y < crate::metrics::button() / 2. + 4. {
            failures.push(format!("{name}: «back» against the top edge (centre at {})", b.1.y));
        }
        let closers: Vec<_> = buttons.iter().filter(|b| b.0 == close || b.0 == "Back").collect();
        if closers.len() != 1 {
            failures.push(format!("{name}: {} ways back", closers.len()));
            continue;
        }
        let pos = closers[0].1;
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        draw(&ctx, &mut app, 436., vec![egui::Event::PointerMoved(pos), button(true)]);
        draw(&ctx, &mut app, 436., vec![button(false)]);
        // Members and media go back to the info page, the card too: one more «back» to the chat.
        if app.session.as_ref().unwrap().info_open {
            let (_, buttons) = draw(&ctx, &mut app, 436., vec![]);
            let pos = buttons.iter().find(|b| b.0 == "Back").map(|b| b.1);
            let Some(pos) = pos else { failures.push(format!("{name}: no way back from the info page")); continue };
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            draw(&ctx, &mut app, 436., vec![egui::Event::PointerMoved(pos), button(true)]);
            draw(&ctx, &mut app, 436., vec![button(false)]);
        }
        let (texts, _) = draw(&ctx, &mut app, 436., vec![]);
        if bars(&texts) != BARS || app.list_open {
            failures.push(format!("{name}: after closing: bars {:?}, list open {}", bars(&texts), app.list_open));
        }
    }
    crate::mobile::FORCE_TOUCH.set(false);
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn desktop_keeps_the_chat_header_and_pins_beside_the_page() {
    for (name, _, open) in pages() {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let mut app = app();
        open(app.session.as_mut().unwrap());
        let (texts, buttons) = draw(&ctx, &mut app, 1280., vec![]);
        assert!(bars(&texts).contains(&"Pinned message"), "{name}: {texts:?}");
        assert!(buttons.iter().any(|b| b.0 == "Search in room"), "{name}: {buttons:?}");
    }
}
