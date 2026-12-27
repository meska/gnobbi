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

const LONG: &str = "Etichette di prova";

fn rename(app: &mut App) {
    let s = app.session.as_mut().unwrap();
    let scope = s.draft_scope.clone().unwrap();
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope, name: LONG.into(), unread: 0, info: RoomInfo { joined_members: 2, ..Default::default() } })));
}

fn click(ctx: &egui::Context, app: &mut App, width: f32, pos: egui::Pos2) -> (Vec<String>, Vec<(String, egui::Pos2)>) {
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    draw(ctx, app, width, vec![egui::Event::PointerMoved(pos), button(true)]);
    draw(ctx, app, width, vec![button(false)])
}

fn named<'a>(buttons: &'a [(String, egui::Pos2)], name: &str) -> Option<&'a (String, egui::Pos2)> {
    buttons.iter().find(|b| b.0.ends_with(name))
}

/// A phone at zoom 150 (291 pt): no room for the title beside three buttons, so «Search» and «Info» move into «⋮» and still work.
/// At zoom 100 (436 pt) they stay in the header.
#[test]
fn a_narrow_chat_header_moves_search_and_info_into_the_menu() {
    crate::mobile::FORCE_TOUCH.set(true);
    for (entry, wide) in [("Search in room", 436.), ("Info", 436.)] {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let mut app = app();
        rename(&mut app);
        draw(&ctx, &mut app, wide, vec![]);
        app.list_open = false;
        let (_, buttons) = draw(&ctx, &mut app, wide, vec![]);
        assert!(named(&buttons, entry).is_some(), "{entry} in the header at {wide}: {buttons:?}");
        let (_, buttons) = draw(&ctx, &mut app, 291., vec![]);
        assert!(named(&buttons, entry).is_none(), "{entry} still in the header: {buttons:?}");
        let more = named(&buttons, "More").expect("menu button").1;
        let (_, buttons) = click(&ctx, &mut app, 291., more);
        let item = named(&buttons, entry).unwrap_or_else(|| panic!("{entry} not in the menu: {buttons:?}")).1;
        click(&ctx, &mut app, 291., item);
        let s = app.session.as_ref().unwrap();
        assert_eq!((s.search_open, s.info_open), (entry == "Search in room", entry == "Info"));
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

/// 1280 px at zoom 150 (853 pt): beside a side panel the chat would be a strip, so the panel lies over the messages and the
/// composer keeps every button, none of them under the panel. With room (1280 pt) the panel narrows the chat instead.
#[test]
fn a_side_panel_lies_over_a_chat_too_narrow_to_share() {
    for (name, _, open) in pages().into_iter().filter(|p| p.0 != "member card") {
        for width in [853., 1280.] {
            let ctx = crate::icons::test_context();
            ctx.enable_accesskit();
            let mut app = app();
            draw(&ctx, &mut app, width, vec![]);
            let (_, closed) = draw(&ctx, &mut app, width, vec![]);
            // The chat's own button: the leftmost, a thread panel has a composer of its own.
            let at = |b: &[(String, egui::Pos2)], n: &str| b.iter().filter(|x| x.0.ends_with(n)).map(|x| x.1).min_by(|a, b| a.x.total_cmp(&b.x)).unwrap_or_else(|| panic!("{name} {width}: no «{n}» in {b:?}"));
            let composer = ["Emoji", "Sticker", "Voice message"];
            let before = composer.map(|n| at(&closed, n));
            open(app.session.as_mut().unwrap());
            draw(&ctx, &mut app, width, vec![]);
            let (_, buttons) = draw(&ctx, &mut app, width, vec![]);
            for (n, was) in composer.into_iter().zip(before) {
                // Narrow: the chat keeps its width, every button stays where it was with nothing on it.
                if width < 1000. {
                    assert!(buttons.iter().any(|b| b.0.ends_with(n) && b.1 == was), "{name}: «{n}» gone or moved from {was:?}: {buttons:?}");
                    assert_eq!(ctx.layer_id_at(was), Some(egui::LayerId::background()), "{name} {width}: «{n}» is covered");
                } else {
                    assert!(at(&buttons, n).x < was.x, "{name}: the panel should narrow a wide chat");
                }
            }
        }
    }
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
        ("media", "Back", |s| { s.info_open = true; s.open_shared(crate::shared::Tab::Photos); }),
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

/// A notification tap opens the chat while Settings is still up: the floating phone composer must not be painted over the page.
#[test]
fn a_drawer_page_is_never_under_the_phone_composer() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    ctx.enable_accesskit();
    let mut app = app();
    draw(&ctx, &mut app, 436., vec![]);
    app.rail.set_settings(true);
    draw(&ctx, &mut app, 436., vec![]);
    app.session.as_mut().unwrap().opened = true;
    let (_, buttons) = draw(&ctx, &mut app, 436., vec![]);
    assert!(!app.list_open && app.rail.any_drawer(), "the chat is current with the page still open");
    assert!(named(&buttons, "Attach a file").is_none(), "composer over the page: {buttons:?}");
    app.rail.set_settings(false);
    let (_, buttons) = draw(&ctx, &mut app, 436., vec![]);
    assert!(named(&buttons, "Attach a file").is_some(), "composer back in the chat: {buttons:?}");
    crate::mobile::FORCE_TOUCH.set(false);
}

/// Replying: the bar over the field names the author and quotes one line of the message.
#[test]
fn the_reply_bar_quotes_the_message() {
    let ctx = crate::icons::test_context();
    ctx.enable_accesskit();
    let mut app = app();
    let s = app.session.as_mut().unwrap();
    let scope = s.draft_scope.clone().unwrap();
    s.messages = Some(matrix_desktop::DemoHistory::new(scope.clone(), 3));
    let row = s.messages.as_ref().unwrap().events()[2].clone();
    s.target = Some((row.id.clone(), crate::composer::Mode::Reply));
    let (texts, _) = draw(&ctx, &mut app, 1280., vec![]);
    let line = crate::composer::quote_line(&row);
    // The bubble holds all three lines: only the bar shows the first one alone.
    assert!(texts.contains(&line), "no quoted «{line}»: {texts:?}");
}

const MEDIA: &str = "Media, files and links";

/// «⋮» then «Media, files and links»: the gallery of that room at once, and one «Back» to the chat.
#[test]
fn the_header_menu_opens_the_gallery_and_back_returns_to_the_chat() {
    for (width, touch) in [(436., true), (1280., false)] {
        crate::mobile::FORCE_TOUCH.set(touch);
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let mut app = app();
        draw(&ctx, &mut app, width, vec![]);
        app.list_open = false;
        let (_, buttons) = draw(&ctx, &mut app, width, vec![]);
        let more = named(&buttons, "More").expect("menu button").1;
        let (_, buttons) = click(&ctx, &mut app, width, more);
        let entry = named(&buttons, MEDIA).unwrap_or_else(|| panic!("{width}: {MEDIA} not in the menu: {buttons:?}")).1;
        let (_, buttons) = click(&ctx, &mut app, width, entry);
        let s = app.session.as_ref().unwrap();
        assert_eq!(s.shared.as_ref().map(|x| x.scope.clone()), s.draft_scope, "{width}: gallery of the open room");
        // Beside the chat the menu is still there: choosing it again must not put an Info page under the gallery.
        let buttons = if touch { buttons } else {
            let (_, menu) = click(&ctx, &mut app, width, named(&buttons, "More").expect("menu button").1);
            click(&ctx, &mut app, width, named(&menu, MEDIA).expect("entry").1).1
        };
        let back = named(&buttons, "Back").unwrap_or_else(|| panic!("{width}: no way back: {buttons:?}")).1;
        click(&ctx, &mut app, width, back);
        let s = app.session.as_ref().unwrap();
        assert!(s.shared.is_none() && !s.info_open && !app.list_open, "{width}: back to the chat, not to Info or the list");
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

/// The menu of a row of the list: the gallery is that room's, also while another chat is the open one.
#[test]
fn the_list_menu_opens_the_gallery_of_its_own_room() {
    for (width, touch) in [(436., true), (1280., false)] {
        crate::mobile::FORCE_TOUCH.set(touch);
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let mut app = app();
        let other = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!b:t.invalid") };
        app.session.as_mut().unwrap().sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: other.clone(), name: "Garden".into(), unread: 0, info: RoomInfo { joined_members: 2, ..Default::default() } })));
        draw(&ctx, &mut app, width, vec![]);
        app.list_open = width < 700.;
        draw(&ctx, &mut app, width, vec![]);
        let at = text_at(&ctx, &mut app, width, "Garden");
        let secondary = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
        draw(&ctx, &mut app, width, vec![egui::Event::PointerMoved(at), secondary(true)]);
        let (_, buttons) = draw(&ctx, &mut app, width, vec![secondary(false)]);
        let entry = named(&buttons, MEDIA).unwrap_or_else(|| panic!("{width}: {MEDIA} not in the list menu: {buttons:?}")).1;
        let (_, buttons) = click(&ctx, &mut app, width, entry);
        let s = app.session.as_ref().unwrap();
        assert_eq!(s.shared.as_ref().map(|x| &x.scope), Some(&other), "{width}");
        assert_eq!(s.draft_scope.as_ref(), Some(&other), "{width}");
        assert!(!app.list_open, "{width}: the gallery is on screen");
        let back = named(&buttons, "Back").unwrap_or_else(|| panic!("{width}: no way back: {buttons:?}")).1;
        click(&ctx, &mut app, width, back);
        let s = app.session.as_ref().unwrap();
        assert!(s.shared.is_none() && !s.info_open && !app.list_open, "{width}: back to that chat");
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

/// Centre of the first text painted as exactly `text` (a room row: the list is left of the chat).
fn text_at(ctx: &egui::Context, app: &mut App, width: f32, text: &str) -> egui::Pos2 {
    fn walk(shape: &egui::Shape, text: &str, into: &mut Option<egui::Pos2>) {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == text => { into.get_or_insert(t.visual_bounding_rect().center()); }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, text, into)),
            _ => {}
        }
    }
    let t = app.tokens.clone();
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.))), ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| app.shell(ui, &t));
    out.textures_delta.clear();
    let mut at = None;
    out.shapes.iter().for_each(|c| walk(&c.shape, text, &mut at));
    at.unwrap_or_else(|| panic!("{text} not painted"))
}
