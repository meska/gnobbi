//! Clicks on the messages of a separate window (main window on «Other», window on «Bots»): each one acts on the window's
//! room and leaves the main window alone.
use super::window_shared_tests::{Shown, main_window_is_as_before};
use super::*;
use crate::timeline::test_media;
use matrix_desktop::DemoEvent;
use matrix_desktop::auto_download::{AutoDownload, Kind, Limit, Network};
use matrix_engine::media::MediaCommand;
use matrix_engine::operations::{MemberRights, Moderation};

/// The window on «Bots» showing `row`, the main one on «Other» with its Info panel, both queues empty.
fn window_with(edit: impl FnOnce(&mut DemoEvent)) -> (Session, egui::Context) {
    let (mut s, ctx) = (session(), crate::icons::test_context());
    ctx.enable_accesskit();
    s.sidebar.select_outside_view(&other());
    s.drive_history();
    s.info_open = true;
    s.open_window(bots());
    let mut row = test_media("$m:t.invalid", MediaKind::Image, "Image", Some(1 << 10));
    row.id.scope = bots();
    edit(&mut row);
    s.windows.iter_mut().next().unwrap().1.messages = Some(DemoHistory::seeded(bots(), row));
    s.media_route = None; // the reads stay here to be looked at
    // A group: in a direct chat no sender is drawn.
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: bots(), name: "Bots".into(), unread: 0, info: RoomInfo { joined_members: 3, preview: Some("x".into()), ..Default::default() } })));
    for _ in 0..4 { window_frame(&ctx, &mut s, vec![]); }
    s.op_queue.clear();
    (s, ctx)
}

/// The centre of the widget the screen reader calls `label` (or starting with it).
fn widget(ctx: &egui::Context, s: &mut Session, label: &str) -> egui::Pos2 {
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))), ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| { crate::chat_window::show(ui.ctx(), s, std::path::Path::new("root"), &matrix_desktop::Preferences::default(), None, &matrix_desktop::DARK); });
    out.textures_delta.clear();
    let nodes: Vec<_> = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter_map(|(_, n)| Some((n.label().or(n.value())?.to_string(), n.bounds()?))).collect();
    let (_, r) = nodes.iter().find(|(l, _)| l.starts_with(label)).unwrap_or_else(|| panic!("{label:?} not drawn: {:?}", nodes.iter().map(|(l, _)| l).collect::<Vec<_>>()));
    egui::pos2(((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32)
}

fn click(ctx: &egui::Context, s: &mut Session, label: &str) -> Shown {
    let at = widget(ctx, s, label);
    click_at(ctx, s, at)
}

/// The centre of what is painted with `texture`.
fn painted(ctx: &egui::Context, s: &mut Session, texture: egui::TextureId) -> egui::Pos2 {
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))), ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| { crate::chat_window::show(ui.ctx(), s, std::path::Path::new("root"), &matrix_desktop::Preferences::default(), None, &matrix_desktop::DARK); });
    out.textures_delta.clear();
    out.shapes.iter().find(|c| c.shape.texture_id() == texture).map(|c| c.shape.visual_bounding_rect().center()).expect("the picture is not drawn")
}

/// The room of every media read waiting to leave.
fn reads(s: &mut Session) -> Vec<RoomScope> {
    let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(8).unwrap());
    let mut rooms = Vec::new();
    s.media.flush(&mut tx);
    while let Ok(command) = rx.try_recv() {
        if let MediaCommand::Download { tag, .. } | MediaCommand::Prefetch { tag, .. } | MediaCommand::OpenVideo { tag, .. } | MediaCommand::OpenAudio { tag, .. } = command { rooms.push(tag.scope().clone()); }
    }
    rooms
}

fn file(row: &mut DemoEvent) {
    row.media.as_mut().unwrap().kind = MediaKind::File;
    row.media.as_mut().unwrap().label = "File".into();
    row.attachment_name = Some("doc.pdf".into());
}

#[test]
fn a_picture_clicked_in_a_window_opens_its_viewer_there() {
    let (mut s, ctx) = window_with(|_| {});
    let tex = ctx.load_texture("m", egui::ColorImage::filled([64, 64], egui::Color32::RED), Default::default());
    s.pictures.insert(EventId::new("$m:t.invalid"), tex.clone());
    for _ in 0..4 { window_frame(&ctx, &mut s, vec![]); }
    reads(&mut s);
    let at = painted(&ctx, &mut s, tex.id());
    click_at(&ctx, &mut s, at);
    assert!(s.viewer.is_some(), "the click on the picture opens no viewer");
    let shown = window_frame(&ctx, &mut s, vec![]);
    assert!(shown.iter().any(|(t, _)| t.chars().eq([crate::icons::Icon::DownloadSimple.ch()])), "the viewer is not drawn in the window: {shown:?}");
    assert!(s.viewer_in_window(), "the main window would draw it too");
    assert!(reads(&mut s).contains(&bots()), "the original is not asked with the window's room");
    // The arrows walk the window's pictures, not the main window's.
    let mut next = event("$n:t.invalid");
    next.media = test_media("$n:t.invalid", MediaKind::Image, "Image", None).media;
    next.timestamp_ms = 2;
    s.windows.iter_mut().next().unwrap().1.messages.as_mut().unwrap().append_server(vec![next]);
    let arrow = egui::Event::Key { key: egui::Key::ArrowRight, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
    window_frame(&ctx, &mut s, vec![arrow]);
    window_frame(&ctx, &mut s, vec![]);
    assert_eq!(s.viewer.as_ref().map(|v| v.id.as_str()), Some("$n:t.invalid"), "the viewer of the window cannot step");
    assert_eq!(reads(&mut s), [bots()], "the next original is not asked with the window's room");
    // A room change and the media view of the main window leave it where it is.
    row(&mut s, "!third:t.invalid");
    s.sidebar.select_outside_view(&scope("!third:t.invalid"));
    s.drive_history();
    s.open_shared(crate::shared::Tab::Photos);
    s.close_shared(scope("!third:t.invalid"));
    assert!(s.viewer_in_window(), "the main window closed the window's viewer");
    s.sidebar.apply_diff(RoomListDiff::Remove(bots()));
    window_frame(&ctx, &mut s, vec![]);
    assert!(s.viewer.is_none(), "the viewer outlives its window");
}

#[test]
fn a_file_clicked_in_a_window_is_read_from_the_window_room() {
    let (mut s, ctx) = window_with(file);
    reads(&mut s);
    click(&ctx, &mut s, i18n::t("Open"));
    assert_eq!(s.file_request(), Some(false), "the click on the file card opens nothing");
    assert_eq!(reads(&mut s), [bots()]);
    main_window_is_as_before(&s);
}

#[test]
fn a_held_back_file_is_fetched_from_the_window_room() {
    let (mut s, ctx) = window_with(file);
    let mut policy = AutoDownload::default();
    for net in Network::ALL { policy.set(Kind::File, net, Limit::Never); }
    s.auto.0 = policy;
    reads(&mut s);
    let shown = window_frame(&ctx, &mut s, vec![]);
    click_at(&ctx, &mut s, text_at(&shown, &crate::icons::Icon::DownloadSimple.ch().to_string()));
    assert_eq!(reads(&mut s), [bots()], "the download button of the window fetches nothing");
    main_window_is_as_before(&s);
}

#[test]
fn a_voice_note_played_in_a_window_is_read_from_the_window_room() {
    let (mut s, ctx) = window_with(|row| {
        row.media = None;
        row.audio = Some(matrix_engine::history::AudioInfo { duration_ms: Some(3000), size: Some(1 << 10), voice: true, waveform: vec![0.5; 8] });
    });
    reads(&mut s);
    click(&ctx, &mut s, i18n::t("Play"));
    assert_eq!(reads(&mut s), [bots()], "«Play» in the window reads nothing");
    main_window_is_as_before(&s);
}

fn text_from_someone(row: &mut DemoEvent) {
    row.media = None;
    row.text = "hello".into();
    row.sender = Some(matrix_engine::history::HistorySender::new("@zoe:t.invalid", Some("Zoe")));
}

#[test]
fn a_reaction_clicked_in_a_window_is_sent_to_the_window_room() {
    let (mut s, ctx) = window_with(|row| {
        text_from_someone(row);
        row.reactions = vec![matrix_engine::history::Reaction { key: "+1".into(), count: 1, senders: Vec::new(), mine: false, pending: false }];
    });
    let at = widget(&ctx, &mut s, "+1");
    click_at(&ctx, &mut s, at);
    assert_eq!(s.ops.wishes().iter().map(|w| w.key.as_str()).collect::<Vec<_>>(), ["+1"], "the pill of the window does nothing");
    assert_eq!(s.ops.tick(std::time::Instant::now() + std::time::Duration::from_secs(3600)), [bots()], "the reaction goes to the wrong room");
    // «Who reacted» stays in the window that asked.
    let right = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
    for events in [vec![right(true)], vec![right(false)], vec![]] { window_frame(&ctx, &mut s, events); }
    assert!(s.who.is_some(), "«who reacted» does not open in the window");
    let mut out = ctx.run_ui(Default::default(), |ui| s.reaction_acts(Default::default(), ui.ctx(), &matrix_desktop::DARK));
    out.textures_delta.clear();
    assert!(!out.shapes.iter().any(|c| matches!(c.shape, egui::epaint::Shape::Text(_))), "the main window draws the window's «who reacted»");
    main_window_is_as_before(&s);
}

#[test]
fn a_sender_clicked_in_a_window_shows_the_card_there_for_the_window_room() {
    let (mut s, ctx) = window_with(text_from_someone);
    click(&ctx, &mut s, "Zoe");
    let asked: Vec<_> = s.op_queue.iter().filter_map(|c| match c { OperationCommand::MemberRights { scope, user_id } => Some((scope.clone(), user_id.as_str())), _ => None }).collect();
    assert_eq!(asked, [(bots(), "@zoe:t.invalid")], "the name in the window opens no card for its room");
    assert!(!s.card_open(), "the main window shows the window's card");
    assert!(s.handle_result(OperationResult::MemberRights { scope: bots(), user_id: "@zoe:t.invalid".into(), result: Ok(MemberRights { kick: true, ..Default::default() }) }));
    assert!(s.rights.is_some(), "the rights of the window's room are dropped");
    let shown = window_frame(&ctx, &mut s, vec![]);
    assert!(shown.iter().any(|(t, _)| t == "@zoe:t.invalid"), "the card is not drawn in the window: {shown:?}");
    s.moderate("@zoe:t.invalid".into(), Moderation::Kick);
    assert!(s.op_queue.iter().any(|c| matches!(c, OperationCommand::Moderate { scope, .. } if *scope == bots())), "moderation goes to the wrong room");
    // The main window changing room does not take the card away.
    row(&mut s, "!third:t.invalid");
    s.sidebar.select_outside_view(&scope("!third:t.invalid"));
    s.drive_history();
    s.queue_lookups();
    assert_eq!(s.profile.as_ref().map(|(id, _)| id.as_str()), Some("@zoe:t.invalid"), "a room change in the main window closed the card");
    s.sidebar.apply_diff(RoomListDiff::Remove(bots()));
    window_frame(&ctx, &mut s, vec![]);
    assert!(s.profile.is_none(), "the card outlives its window");
}
