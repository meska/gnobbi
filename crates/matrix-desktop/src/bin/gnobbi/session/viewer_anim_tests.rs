//! Moving pictures outside the bubble: what the texture on screen holds at two instants.
use super::*;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::media::{DownloadedPng, MediaCommand, MediaEvent, MediaVariant, Preview};
use std::collections::HashMap;

fn scope() -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!bots:t.invalid") } }
fn id(n: &str) -> EventId { EventId::new(format!("${n}:t.invalid")) }
fn row(n: &str) -> matrix_desktop::DemoEvent { crate::timeline::test_media(id(n).as_str(), matrix_engine::history::MediaKind::Image, "Image", Some(1 << 10)) }

fn session() -> Session {
    crate::animation::clear();
    let dir = std::env::temp_dir().join(format!("gnobbi-viewer-anim-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    s.draft_scope = Some(scope());
    s
}

fn gif() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
        for (red, ms) in [(0, 40), (255, 60)] {
            encoder.encode_frame(image::Frame::from_parts(image::RgbaImage::from_pixel(40, 30, image::Rgba([red, 0, 0, 255])), 0, 0, image::Delay::from_numer_denom_ms(ms, 1))).unwrap();
        }
    }
    out
}

fn formats() -> [(&'static str, Vec<u8>); 3] {
    [("gif", gif()), ("webp", include_bytes!("../../../../../matrix-engine/tests/fixtures/two-frame.webp").to_vec()), ("apng", include_bytes!("../../../../../matrix-engine/tests/fixtures/two-frame-apng.png").to_vec())]
}

/// The engine's answer to the viewer's read of an animated original.
fn answer(s: &mut Session, ctx: &egui::Context, data: &[u8]) {
    let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(16).unwrap());
    s.media.flush(&mut tx);
    let (tag, event) = std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|c| match c { MediaCommand::Download { tag, event, original: true, .. } => Some((tag, event)), _ => None }).last().expect("the original is asked");
    let anim = matrix_engine::anim::decode(data).expect("animated fixture");
    let preview = Preview { width: anim.width, height: anim.height, rgba: anim.rgba[0].clone(), anim: Some(anim) };
    s.media.apply(MediaEvent::Downloaded { tag, event, result: Ok(DownloadedPng { variant: MediaVariant::Original, bytes: Vec::new(), preview }) });
    s.drive_media(ctx);
}

/// What each texture holds, followed through the uploads of every pass.
#[derive(Default)]
struct Screen { pixels: HashMap<egui::TextureId, egui::Color32>, painted: HashMap<egui::TextureId, f32> }

impl Screen {
    fn pass(&mut self, ctx: &egui::Context, events: Vec<egui::Event>, draw: impl FnMut(&mut egui::Ui)) {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, draw);
        for (id, deltas) in &out.textures_delta.set {
            for delta in deltas.iter().filter(|d| d.pos.is_none()) {
                let egui::epaint::ImageData::Color(image) = &delta.image;
                self.pixels.insert(*id, image.pixels[0]);
            }
        }
        out.textures_delta.clear();
        self.painted = out.shapes.iter().filter_map(|c| match &c.shape { egui::Shape::Mesh(m) => Some((m.texture_id, m.calc_bounds().width())), egui::Shape::Rect(r) => r.brush.as_ref().map(|b| (b.fill_texture_id, r.rect.width())), _ => None }).collect();
    }

    fn viewer(&mut self, s: &mut Session, ctx: &egui::Context) {
        self.pass(ctx, Vec::new(), |ui| s.show_viewer(ui.ctx()));
    }

    /// The colour the painted picture has now.
    fn shown(&self) -> (egui::TextureId, egui::Color32) {
        let (id, _) = self.painted.iter().filter(|(id, _)| self.pixels.contains_key(id) && **id != egui::TextureId::default()).max_by(|a, b| a.1.total_cmp(b.1)).expect("a picture is painted");
        (*id, self.pixels[id])
    }
}

/// Two instants 50 ms apart show two different frames (all the fixtures: 40 ms, then 60 ms).
#[track_caller]
fn moves(screen: &mut Screen, what: &str, mut pass: impl FnMut(&mut Screen)) {
    pass(screen);
    pass(screen);
    let first = screen.shown().1;
    crate::animation::advance(50);
    pass(screen);
    pass(screen);
    assert_ne!(screen.shown().1, first, "{what}: the picture does not move");
}

#[test]
fn the_viewer_plays_from_chat_thread_and_gallery_in_the_three_formats() {
    let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for entry in ["chat", "thread", "gallery"] {
        for (format, data) in formats() {
            let (mut s, ctx) = (session(), crate::icons::test_context());
            if entry != "thread" { s.messages = Some(DemoHistory::seeded(scope(), row("a"))); }
            if entry == "gallery" { s.open_shared_viewer(id("a"), false, "a".into()) } else { s.open_viewer(id("a"), false, "a".into()) }
            answer(&mut s, &ctx, &data);
            moves(&mut Screen::default(), &format!("{entry}/{format}"), |screen| screen.viewer(&mut s, &ctx));
        }
    }
}

#[test]
fn the_viewer_of_a_separate_window_plays() {
    let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (format, data) in formats() {
        let (mut s, ctx) = (session(), crate::icons::test_context());
        let rows = DemoHistory::seeded(scope(), row("a"));
        s.open_viewer_in(scope(), id("a"), false, "a".into());
        answer(&mut s, &ctx, &data);
        moves(&mut Screen::default(), &format!("window/{format}"), |screen| screen.pass(&ctx, Vec::new(), |ui| s.show_viewer_in(ui.ctx(), Some(&rows))));
    }
}

#[test]
fn stepping_plays_the_new_picture_and_leaving_stops_the_old_one() {
    let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, ctx) = (session(), crate::icons::test_context());
    let mut screen = Screen::default();
    s.open_viewer(id("a"), false, "a".into());
    answer(&mut s, &ctx, &gif());
    moves(&mut screen, "a", |screen| screen.viewer(&mut s, &ctx));
    let a = screen.shown().0;
    for (n, what) in [("b", "next"), ("a", "previous")] {
        s.viewer_go(&crate::viewer::Item { id: id(n), video: false, name: n.into() });
        assert_eq!(crate::animation::owned(), 0, "{what}: the picture left holds no frames");
        answer(&mut s, &ctx, &gif());
        moves(&mut screen, what, |screen| screen.viewer(&mut s, &ctx));
        assert_eq!(crate::animation::owned(), 1);
    }
    assert_ne!(screen.shown().0, a);
    s.close_viewer();
    assert_eq!(crate::animation::owned(), 0, "closed: nothing plays");
}

#[test]
fn a_room_change_behind_a_window_viewer_keeps_it_playing() {
    let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, ctx) = (session(), crate::icons::test_context());
    let rows = DemoHistory::seeded(scope(), row("a"));
    s.open_viewer_in(scope(), id("a"), false, "a".into());
    answer(&mut s, &ctx, &gif());
    crate::animation::retain(|_| false); // what `drive_history` does on a room change
    moves(&mut Screen::default(), "window", |screen| screen.pass(&ctx, Vec::new(), |ui| s.show_viewer_in(ui.ctx(), Some(&rows))));
}

#[test]
fn a_zoomed_picture_keeps_playing() {
    let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, ctx) = (session(), crate::icons::test_context());
    let mut screen = Screen::default();
    s.open_viewer(id("a"), false, "a".into());
    answer(&mut s, &ctx, &gif());
    moves(&mut screen, "fit", |screen| screen.viewer(&mut s, &ctx));
    let width = |screen: &Screen| screen.painted[&screen.shown().0];
    let fitted = width(&screen);
    let at = egui::pos2(400., 300.);
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![button(true)], vec![button(false)]] {
        screen.pass(&ctx, events, |ui| s.show_viewer(ui.ctx()));
    }
    moves(&mut screen, "zoomed", |screen| screen.viewer(&mut s, &ctx));
    assert!(width(&screen) > fitted * 1.5, "double click zooms: {} from {fitted}", width(&screen));
}

/// Guard (already working): the sheet a tap on a sticker or GIF opens plays with the bubble's frames.
#[test]
fn the_sticker_sheet_plays() {
    let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut s, ctx) = (session(), crate::icons::test_context());
    let frames = matrix_engine::anim::decode(&gif()).unwrap();
    let image = egui::ColorImage::from_rgba_unmultiplied([frames.width as usize, frames.height as usize], &frames.rgba[0]);
    s.pictures.insert(id("a"), ctx.load_texture("a", image, Default::default()));
    crate::animation::insert(id("a").as_str().to_owned(), frames);
    let sticker = matrix_engine::stickers::Sticker { shortcode: "s".into(), body: "s".into(), url: "mxc://t/s".into(), mimetype: Some("image/gif".into()), width: Some(40), height: Some(30), size: Some(100) };
    s.open_sticker_sheet(id("a"), sticker, true);
    moves(&mut Screen::default(), "sheet", |screen| screen.pass(&ctx, Vec::new(), |ui| crate::list::sticker_sheet(ui.ctx(), &mut s)));
}

/// The preview of what is about to be sent: decoded off the UI thread, so a few passes until it moves.
#[test]
fn the_preview_before_sending_plays_in_the_three_formats() {
    let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (format, data) in formats() {
        crate::animation::clear();
        let ctx = crate::icons::test_context();
        let tokens = matrix_desktop::Theme::Classic.tokens();
        let mut pending = crate::attach::Pending::single(format!("a.{format}"), data, None);
        let mut screen = Screen::default();
        let mut card = |screen: &mut Screen| screen.pass(&ctx, Vec::new(), |ui| drop(crate::attach::card(ui, &mut pending, &tokens, false)));
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            card(&mut screen);
            seen.insert(screen.shown().1.to_array());
            if seen.len() > 1 { break; }
            crate::animation::advance(50);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(seen.len() > 1, "{format}: the send preview does not move");
        drop(pending);
        assert_eq!(crate::animation::owned(), 0, "{format}: a removed preview holds no frames");
    }
}

/// What another app shares into Gnobbi: the thumbnail of the share sheet, read from its file.
#[test]
fn the_share_sheet_thumbnail_plays() {
    let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::animation::clear();
    let ctx = crate::icons::test_context();
    let tokens = matrix_desktop::Theme::Classic.tokens();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.gif");
    std::fs::write(&path, gif()).unwrap();
    let thumb = ctx.load_texture("share-thumb", egui::ColorImage::filled([40, 30], egui::Color32::BLACK), Default::default());
    let mut items = vec![crate::share_sheet::Item { kind: crate::share_sheet::Kind::Image, thumb: Some(thumb), title: "a.gif".into(), detail: String::new(), anim: Some((path, Default::default())) }];
    let mut screen = Screen::default();
    let mut seen = std::collections::HashSet::new();
    for _ in 0..200 {
        screen.pass(&ctx, Vec::new(), |ui| crate::share_sheet::preview(ui, &mut items, &tokens));
        seen.insert(screen.shown().1.to_array());
        if seen.len() > 1 { break; }
        crate::animation::advance(50);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(seen.len() > 1, "the share preview does not move");
    drop(items);
    assert_eq!(crate::animation::owned(), 0);
}
