//! Scroll behaviour of the timeline, driven through the real `show` on a headless egui context.
//! Position is read from what `show` reports: `heights.visible` (rows whose bottom edge is in view: the last row there means
//! the view sits at the very end, with no slack) and `heights.pos` (first visible row + offset, set only above the bottom band).
use super::{show, Acts, Heights, Pictures};
use crate::avatar::Avatars;
use eframe::egui;
use matrix_desktop::{DemoEvent, DemoHistory};
use matrix_domain::{AccountId, EventId, RoomId, RoomScope, ScopedTimelineId, TimelineId};

const ROWS: usize = 30;
/// How far above the very end the reader sits: 0 is stuck to the end (egui follows alone), 30 is still «at the bottom» (200 px tolerance) but egui no longer follows.
const SLACKS: [f32; 2] = [0., 30.];

fn scope() -> RoomScope {
    RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!scroll:fixture.invalid") }
}

/// A plain incoming message `name` of `lines` text lines (a row is about `lines * 15 + 30` px tall).
fn msg(name: &str, lines: usize) -> DemoEvent {
    let text = (0..lines).map(|l| format!("{name} line {l}")).collect::<Vec<_>>().join("\n");
    DemoEvent {
        forwarded: false,
        server_confirmed: true, redacted: false, annotation: String::new(), reactions: Vec::new(), transaction_id: None,
        id: ScopedTimelineId { scope: scope(), id: TimelineId::Server(EventId::new(format!("${name}:fixture.invalid"))) },
        text, outgoing: false, send_state: None, timestamp_ms: 0, styles: Vec::new(), mentions: Vec::new(),
        highlighted: false, thread: None, thread_root: None, reply_to: None, status: false, status_row: None, utd: false,
        video: None, audio: None, poll: None, location: None, attachment_name: None, attachment_size: None, media: None, sender: None,
        time: String::new(),
    }
}

fn eid(e: &DemoEvent) -> EventId {
    match &e.id.id {
        TimelineId::Server(id) => id.clone(),
        _ => unreachable!("fixture rows are server rows"),
    }
}

fn pill() -> matrix_engine::history::Reaction {
    matrix_engine::history::Reaction { key: "👍".into(), count: 2, senders: Vec::new(), mine: false, pending: false }
}

fn collect_texts(shape: &egui::Shape, into: &mut Vec<(String, egui::Rect)>) {
    match shape {
        egui::Shape::Vec(v) => v.iter().for_each(|s| collect_texts(s, into)),
        egui::Shape::Text(t) => into.push((t.galley.text().to_owned(), t.galley.rect.translate(t.pos.to_vec2()))),
        _ => {}
    }
}

struct Rig {
    ctx: egui::Context,
    events: Vec<DemoEvent>,
    heights: Heights,
    pictures: Pictures,
    avatars: Avatars,
    time: f64,
    jump: Option<usize>,
    /// egui asked for another frame soon (what the real event loop obeys).
    wants_frame: bool,
    size: egui::Vec2,
    /// What the last frame asked for, and the texts it painted with their rectangles.
    acts: Acts,
    texts: Vec<(String, egui::Rect)>,
    /// What `show` returned as the message the menu was asked for, and the message lifted once it opened (the app's `s.lift`).
    menu: Option<matrix_domain::ScopedTimelineId>,
    lift: Option<matrix_domain::ScopedTimelineId>,
    /// Another list beside the timeline, for keys that are not meant for it.
    side: bool,
    /// Frame length (s) and where the finger is, for the touch helpers.
    dt: f64,
}

impl Rig {
    fn new(rows: usize) -> Self {
        let mut rig = Rig { ctx: egui::Context::default(), events: (0..rows).map(|i| msg(&format!("m{i}"), 2)).collect(), heights: Heights::default(), pictures: Pictures::default(), avatars: Avatars::default(), time: 0., jump: None, wants_frame: false, size: egui::vec2(400., 400.), acts: Acts::default(), texts: Vec::new(), menu: None, lift: None, side: false, dt: 0.05 };
        rig.settle();
        assert!(rig.heights.ready, "the room never finished opening");
        rig
    }

    /// One frame with `input` events (a wheel turn, a pointer move).
    fn frame(&mut self, input: Vec<egui::Event>) {
        let history = DemoHistory::new(scope(), self.events.len());
        let tokens = matrix_desktop::Theme::Dark.tokens();
        self.time += self.dt;
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)), events: input, time: Some(self.time), ..Default::default() };
        let (events, heights, pictures, avatars, jump) = (&self.events, &mut self.heights, &self.pictures, &self.avatars, self.jump);
        let mut acts = Acts { lift: self.lift.clone().map(|id| (id, 1.)), ..Default::default() };
        let mut menu = None;
        let side = self.side;
        let mut out = self.ctx.run_ui(raw, |ui| {
            if side {
                egui::Panel::left("side").exact_size(100.).show(ui, |ui| egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, 20., 100, |ui, rows| for i in rows { ui.label(format!("{i}")); }));
            }
            menu = show(ui, 0, events, &history, heights, pictures, avatars, &mut acts, 3, &Default::default(), &tokens, jump, None).2;
        });
        // What the app does with the answer (main.rs): a long press lifts the bubble and the finger's drag lets go.
        if let (Some((id, _)), Some(_), None) = (&menu, acts.held, &self.lift) {
            self.lift = Some(id.clone());
            self.ctx.stop_dragging();
        }
        self.menu = menu.map(|(id, _)| id);
        self.acts = acts;
        self.texts.clear();
        for clipped in &out.shapes {
            collect_texts(&clipped.shape, &mut self.texts);
        }
        out.textures_delta.clear();
        self.wants_frame = out.viewport_output.values().any(|v| v.repaint_delay < std::time::Duration::from_millis(200));
    }

    /// Only the frames egui asks for, like the event loop (a bounded 60).
    fn run_requested(&mut self) {
        for _ in 0..60 {
            if !self.wants_frame { break; }
            self.frame(vec![]);
        }
    }

    fn settle(&mut self) {
        for _ in 0..12 {
            self.frame(vec![]);
        }
    }

    /// A press and release at `at`; what the release frame asked for.
    fn click(&mut self, at: egui::Pos2) -> &Acts {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(at)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        &self.acts
    }

    /// The rectangle of the last painted text that contains `needle`.
    fn text_rect(&self, needle: &str) -> egui::Rect {
        self.texts.iter().rev().find(|(t, _)| t.contains(needle)).unwrap_or_else(|| panic!("{needle} was not painted")).1
    }

    /// Wheel over the list: positive `dy` moves the content down, i.e. the reader goes up.
    fn wheel(&mut self, dy: f32) {
        self.frame(vec![egui::Event::PointerMoved(egui::pos2(200., 200.))]);
        self.frame(vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., dy), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }]);
        self.settle();
    }

    /// A finger on the screen, on egui's own clock (`dt` per frame). The app's touch mode, as `touch_list::pad`.
    fn touch_frame(&mut self, dt: f64, events: Vec<egui::Event>) {
        let old = std::mem::replace(&mut self.dt, dt);
        self.frame(events);
        self.dt = old;
    }

    fn touch_ev(phase: egui::TouchPhase, pos: egui::Pos2) -> egui::Event {
        egui::Event::Touch { device_id: egui::TouchDeviceId(0), id: egui::TouchId(0), phase, pos, force: None }
    }

    fn finger_down(&mut self, p: egui::Pos2) {
        crate::mobile::FORCE_TOUCH.set(true);
        crate::touch_list::apply_touch(&self.ctx);
        self.touch_frame(0.016, vec![Self::touch_ev(egui::TouchPhase::Start, p), egui::Event::PointerMoved(p)]);
        self.touch_frame(0.016, vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
    }

    fn finger_up(&mut self, p: egui::Pos2) {
        self.touch_frame(0.016, vec![Self::touch_ev(egui::TouchPhase::End, p), egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
        self.touch_frame(0.016, vec![egui::Event::PointerGone]);
        self.touch_frame(0.016, vec![]);
    }

    /// The finger rests (no events) for `secs`.
    fn finger_waits(&mut self, secs: f64) {
        for _ in 0..(secs / 0.016) as usize {
            self.touch_frame(0.016, vec![]);
        }
    }

    fn finger_drags(&mut self, from: egui::Pos2, to: egui::Pos2, steps: usize) {
        for k in 1..=steps {
            let p = from + (to - from) * (k as f32 / steps as f32);
            self.touch_frame(0.016, vec![Self::touch_ev(egui::TouchPhase::Move, p), egui::Event::PointerMoved(p)]);
        }
    }

    /// A quick swipe down (the reader goes up) that leaves the list flinging; asserts that the next frame still scrolls.
    fn fling_up(&mut self) {
        let (from, to) = (egui::pos2(200., 60.), egui::pos2(200., 340.));
        self.finger_down(from);
        self.finger_drags(from, to, 8);
        self.finger_up(to);
        let flying = self.heights.pos.clone();
        self.touch_frame(0.016, vec![]);
        assert!(self.heights.pos.is_some() && self.heights.pos != flying, "the list is still flinging");
    }

    /// Where the view is, on screen: the anchor row and its offset, or (at the end) none.
    fn view_at(&self) -> Option<(EventId, f32)> {
        self.heights.pos.clone()
    }

    fn last_in_view(&self) -> bool {
        self.heights.visible.last().is_some_and(|(i, _)| *i + 1 == self.events.len())
    }

    /// `slack` px above the very end (the view then ends below the last row: `last_in_view` is false until the next re-glue).
    fn near_bottom(&mut self, slack: f32) {
        if slack > 0. {
            self.wheel(slack);
            assert!(self.heights.at_bottom && !self.last_in_view(), "not near the bottom");
        }
    }

    /// The reader scrolled up by a wheel turn; returns where.
    fn scrolled_up(&mut self, dy: f32) -> Option<(EventId, f32)> {
        self.wheel(dy);
        assert!(self.heights.pos.is_some() && !self.last_in_view(), "the wheel did not take the reader up");
        self.heights.pos.clone()
    }

    /// A row in view, below the one at the top.
    fn row_in_view(&self) -> usize {
        self.heights.visible.get(2).expect("rows in view").0
    }

    fn assert_still(&self, before: &Option<(EventId, f32)>) {
        let (a, b) = (before.as_ref().unwrap(), self.heights.pos.as_ref().expect("the reader fell to the bottom"));
        assert_eq!(a.0, b.0, "another row is now at the top of the view");
        assert!((a.1 - b.1).abs() < 1., "the view moved by {}px", (a.1 - b.1).abs());
        assert!(!self.last_in_view(), "the reader was pulled to the end");
    }
}

#[test]
fn phone_receipts_exclude_rows_covered_by_composer() {
    crate::mobile::FORCE_TOUCH.set(true);
    let mut rig = Rig::new(30);
    rig.ctx.data_mut(|d| d.insert_temp(egui::Id::new("phone-composer-height"), 80_f32));
    rig.settle();
    rig.wheel(35.);
    let covered: Vec<_> = (0..rig.events.len()).filter(|i| {
        let text = format!("m{i} line 1");
        rig.texts.iter().any(|(s, rect)| s.contains(&text) && rect.bottom() > 320. && rect.top() < 400.)
    }).collect();
    assert!(!covered.is_empty(), "fixture needs a row behind the bar: {:?}", rig.texts);
    for i in covered {
        assert!(!rig.heights.visible.iter().any(|(row, _)| *row == i), "covered row {i} marked visible");
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

/// One picture of an album of 3 from the same sender.
fn album_item(index: u8) -> DemoEvent {
    let mut e = msg(&format!("album{index}"), 0);
    e.text.clear();
    e.sender = Some(matrix_engine::history::HistorySender::new("@anna:fixture.invalid", None));
    e.attachment_name = Some(format!("foto{index}.png"));
    e.media = Some(matrix_engine::history::Media {
        kind: matrix_engine::history::MediaKind::Image,
        label: "Image".into(),
        animated: false, encrypted: false,
        dims: Some((400, 300)),
        sticker: None,
        thumb: None,
        album: Some(matrix_engine::sending::Album { id: "a".into(), index, count: 3 }),
    });
    e
}

#[test]
fn an_album_is_one_row_and_the_view_stays_at_the_bottom() {
    for slack in SLACKS {
        let mut rig = Rig::new(ROWS);
        rig.near_bottom(slack);
        rig.events.extend((0..3).map(album_item));
        rig.settle();
        let n = rig.events.len();
        // The first two items take no room; the last draws the grid (three 4:3 tiles tall).
        assert_eq!(rig.heights.rows[n - 3..n - 1], [0., 0.], "slack {slack}px");
        assert!(rig.heights.rows[n - 1] > 150., "slack {slack}px: the grid is {}px", rig.heights.rows[n - 1]);
        assert!(rig.last_in_view(), "slack {slack}px: the album is below the fold");
        // One more message after it: still at the bottom, and the album's rows stay hidden.
        rig.events.push(msg("after", 2));
        rig.settle();
        assert!(rig.last_in_view() && rig.heights.rows[n - 2] == 0., "slack {slack}px");
    }
}

#[test]
fn the_new_messages_line_shows_over_an_album_whichever_picture_is_the_first_unread() {
    for unread in 0..3 {
        let mut rig = Rig::new(ROWS);
        rig.events.extend((0..3).map(album_item));
        rig.heights.divider = Some(eid(&rig.events[ROWS + unread]));
        rig.settle();
        rig.text_rect(matrix_desktop::i18n::t("New messages"));
    }
}

#[test]
fn at_the_bottom_a_new_message_keeps_the_view_at_the_bottom() {
    for slack in SLACKS {
        let mut rig = Rig::new(ROWS);
        rig.near_bottom(slack);
        rig.events.push(msg("new", 4));
        rig.settle();
        assert!(rig.last_in_view(), "slack {slack}px: the new message is below the fold");
    }
}

#[test]
fn at_the_bottom_several_messages_at_once_keep_the_view_at_the_bottom() {
    for slack in SLACKS {
        let mut rig = Rig::new(ROWS);
        rig.near_bottom(slack);
        rig.events.extend((0..3).map(|i| msg(&format!("burst{i}"), 3)));
        rig.settle();
        assert!(rig.last_in_view(), "slack {slack}px");
    }
}

#[test]
fn at_the_bottom_a_row_that_grows_keeps_the_view_at_the_bottom() {
    // A message that decrypts after it was drawn: same event, more text.
    for slack in SLACKS {
        let mut rig = Rig::new(ROWS);
        rig.near_bottom(slack);
        let last = rig.events.len() - 1;
        rig.events[last] = msg(&format!("m{last}"), 12);
        rig.settle();
        assert!(rig.last_in_view(), "slack {slack}px: the grown row now ends below the fold");
    }
}

#[test]
fn at_the_bottom_a_growing_row_above_the_last_keeps_the_view_at_the_bottom() {
    // A link preview arrives under an earlier row that is still on screen.
    for slack in SLACKS {
        let mut rig = Rig::new(ROWS);
        rig.near_bottom(slack);
        let row = rig.events.len() - 3;
        rig.events[row] = msg(&format!("m{row}"), 8);
        rig.settle();
        assert!(rig.last_in_view(), "slack {slack}px");
    }
}

#[test]
fn at_the_bottom_a_reaction_keeps_the_view_at_the_bottom() {
    for slack in SLACKS {
        let mut rig = Rig::new(ROWS);
        rig.near_bottom(slack);
        let last = rig.events.len() - 1;
        // Enough pills not to fit beside the text: they take a row of their own inside the bubble, which makes it taller.
        rig.events[last].reactions.extend(many_pills(12));
        let before = rig.heights.rows[last];
        rig.settle();
        assert!(rig.heights.rows[last] > before + 10., "slack {slack}px: the bubble did not grow");
        assert!(rig.last_in_view(), "slack {slack}px: the pills in the last row pushed it below the fold");
    }
}

/// `n` pills (at most 12), one per key: a message has one reaction per key, and the key is the pill's widget id.
fn many_pills(n: usize) -> Vec<matrix_engine::history::Reaction> {
    const KEYS: [&str; 12] = ["👍", "❤️", "😂", "😮", "😢", "🙏", "🎉", "🔥", "👀", "💯", "🤔", "👏"];
    (0..n).map(|i| matrix_engine::history::Reaction { key: KEYS[i].into(), ..pill() }).collect()
}

#[test]
fn a_reaction_on_a_row_out_of_view_moves_its_cached_height_to_the_drawn_one() {
    // Pills that fit on the last text line leave the height alone; a row of their own adds the same height the drawing then measures.
    for (pills, grows) in [(1, false), (12, true)] {
        let mut rig = Rig::new(ROWS);
        rig.wheel(1200.);
        assert!(!rig.last_in_view());
        let last = rig.events.len() - 1;
        let before = rig.heights.rows[last];
        rig.events[last].reactions.extend(many_pills(pills));
        rig.settle();
        let guessed = rig.heights.rows[last];
        assert_eq!(guessed > before + 10., grows, "{pills} pills");
        rig.wheel(-4000.);
        rig.settle();
        assert!(rig.last_in_view());
        assert!((rig.heights.rows[last] - guessed).abs() <= 1., "{pills} pills: cached {guessed}, drawn {}", rig.heights.rows[last]);
    }
}

#[test]
fn a_reaction_on_a_row_with_a_time_moves_its_cached_height_to_the_drawn_one() {
    // The time shares the text's last line, takes the pills' last line or a line below them, by the words and pills: every case
    // must leave the cached height where the drawing puts it, for incoming and own messages.
    let word = "parola ";
    for outgoing in [false, true] {
        for words in [1, 4, 8, 11, 14] {
            for pills in [1, 3, 5, 8, 12] {
                let mut rig = Rig::new(ROWS);
                let last = rig.events.len() - 1;
                rig.events[last].text = word.repeat(words).trim_end().to_owned();
                rig.events[last].time = "19:59".into();
                rig.events[last].outgoing = outgoing;
                // Drawn once as it is, so the cache holds this row's height; then out of view, with the reactions.
                rig.settle();
                rig.wheel(1200.);
                rig.events[last].reactions.extend(many_pills(pills));
                rig.settle();
                let guessed = rig.heights.rows[last];
                rig.wheel(-4000.);
                rig.settle();
                assert!(rig.last_in_view());
                assert!((rig.heights.rows[last] - guessed).abs() <= 1., "{words} words, {pills} pills, outgoing {outgoing}: cached {guessed}, drawn {}", rig.heights.rows[last]);
            }
        }
    }
}

/// A tap on the lower half of the link of the last text line, and on its pill, in a bubble: `text`, `pills` reactions.
fn link_and_pills(text: &str, pills: usize) {
    let mut rig = Rig::new(ROWS);
    let last = rig.events.len() - 1;
    rig.events[last].text = text.into();
    rig.events[last].reactions.extend(many_pills(pills));
    rig.settle();
    let link = rig.text_rect("example.com");
    let pill = rig.text_rect("👍");
    // From the middle to the bottom edge, at the link's start, middle and end (the pills may sit under any of them).
    for x in [0.1, 0.5, 0.9] {
        let mut y = link.center().y;
        while y < link.bottom() {
            let acts = rig.click(egui::pos2(link.left() + x * link.width(), y));
            assert!(acts.react.toggle.is_none(), "{text:?}, {pills} pills: a tap on the link at y {y} toggled a reaction");
            assert!(acts.open_link.is_some(), "{text:?}, {pills} pills: a tap on the link at y {y} did not open it");
            y += 2.;
        }
    }
    let acts = rig.click(pill.center());
    assert!(acts.react.toggle.is_some() && acts.open_link.is_none(), "{text:?}, {pills} pills: a tap on the pill");
}

#[test]
fn a_tap_on_a_link_above_the_pills_opens_it_and_a_tap_on_a_pill_toggles() {
    // Pills on a row of their own under the link; one pill after the link; one pill on the line under it.
    link_and_pills("https://example.com", 12);
    link_and_pills("https://example.com", 1);
    link_and_pills("https://example.com\nok", 1);
}

#[test]
fn at_the_bottom_the_new_messages_line_keeps_the_view_at_the_bottom() {
    for slack in SLACKS {
        let mut rig = Rig::new(ROWS);
        rig.near_bottom(slack);
        rig.heights.divider = Some(eid(rig.events.last().unwrap()));
        rig.settle();
        assert!(rig.last_in_view(), "slack {slack}px: the line pushed the last row below the fold");
    }
}

#[test]
fn at_the_bottom_an_older_page_keeps_the_view_at_the_bottom() {
    for slack in SLACKS {
        let mut rig = Rig::new(ROWS);
        rig.near_bottom(slack);
        rig.events.splice(0..0, (0..10).map(|i| msg(&format!("old{i}"), 3)));
        rig.settle();
        assert!(rig.last_in_view(), "slack {slack}px");
    }
}

#[test]
fn scrolled_up_a_new_message_does_not_move_the_view() {
    let mut rig = Rig::new(ROWS);
    let before = rig.scrolled_up(600.);
    rig.events.push(msg("new", 4));
    rig.settle();
    rig.assert_still(&before);
}

#[test]
fn scrolled_up_beyond_the_tolerance_a_new_message_does_not_pull_the_reader_down() {
    let mut rig = Rig::new(ROWS);
    let before = rig.scrolled_up(400.);
    rig.events.push(msg("new", 4));
    rig.settle();
    rig.assert_still(&before);
}

#[test]
fn scrolled_up_the_new_messages_line_does_not_move_the_view() {
    let mut rig = Rig::new(ROWS);
    let before = rig.scrolled_up(600.);
    let at = rig.row_in_view();
    rig.heights.divider = Some(eid(&rig.events[at]));
    rig.settle();
    rig.assert_still(&before);
}

#[test]
fn scrolled_up_a_row_that_grows_below_the_top_does_not_move_the_view() {
    let mut rig = Rig::new(ROWS);
    let before = rig.scrolled_up(600.);
    let at = rig.row_in_view();
    rig.events[at] = msg(&format!("m{at}"), 9);
    rig.settle();
    rig.assert_still(&before);
}

#[test]
fn scrolled_up_a_reaction_does_not_move_the_view() {
    let mut rig = Rig::new(ROWS);
    let before = rig.scrolled_up(600.);
    let at = rig.row_in_view();
    rig.events[at].reactions.push(pill());
    rig.settle();
    rig.assert_still(&before);
}

/// Every third row a picture, with its texture loaded.
fn with_pictures(rig: &mut Rig) {
    let tex = rig.ctx.load_texture("photo", egui::ColorImage::filled([512, 384], egui::Color32::GRAY), Default::default());
    for i in (0..rig.events.len()).step_by(3) {
        let TimelineId::Server(id) = rig.events[i].id.id.clone() else { continue };
        rig.events[i].media = super::test_media(id.as_str(), matrix_engine::history::MediaKind::Image, "Image", None).media;
        rig.pictures.insert(id, tex.clone());
    }
    rig.settle();
}

#[test]
fn a_new_preview_size_does_not_make_the_chat_jump() {
    use matrix_desktop::PreviewSize::{ExtraLarge, Normal, Small};
    for size in [Small, ExtraLarge] {
        let mut rig = Rig::new(ROWS);
        with_pictures(&mut rig);
        let before = rig.scrolled_up(600.);
        for next in [size, Normal] {
            crate::media_cards::set_size(&rig.ctx, next);
            rig.settle();
            rig.assert_still(&before);
        }
        let mut rig = Rig::new(ROWS);
        with_pictures(&mut rig);
        crate::media_cards::set_size(&rig.ctx, size);
        rig.settle();
        assert!(rig.last_in_view(), "{size:?}: a reader at the end stays there");
    }
}

#[test]
fn scrolled_up_an_older_page_does_not_move_the_view() {
    let mut rig = Rig::new(ROWS);
    let before = rig.scrolled_up(600.);
    rig.events.splice(0..0, (0..10).map(|i| msg(&format!("old{i}"), 3)));
    rig.settle();
    rig.assert_still(&before);
}

/// Rows far taller than the guess, never drawn before: the target sits at a guessed place and the rows around it are measured only once it is on screen.
fn jumps_to(target: usize) -> Rig {
    let mut rig = Rig::new(2);
    rig.events = (0..200).map(|i| msg(&format!("m{i}"), 6)).collect();
    rig.settle();
    rig.jump = Some(target);
    rig.frame(vec![]);
    rig.jump = None; // the session takes the jump after one frame
    rig.settle();
    rig
}

#[test]
fn a_jump_to_an_old_message_ends_with_it_in_view() {
    for target in [20, 77, 150] {
        let rig = jumps_to(target);
        let rows: Vec<usize> = rig.heights.visible.iter().map(|(i, _)| *i).collect();
        assert!(rows.contains(&target), "jump to {target}: rows in view are {rows:?}");
    }
}

/// Same room, same jump, but only the frames egui asks for are run: the pin must keep asking until the target is placed.
fn requested_jump(target: usize, size: egui::Vec2) -> Rig {
    let mut rig = Rig::new(2);
    rig.size = size;
    rig.events = (0..200).map(|i| msg(&format!("m{i}"), 6)).collect();
    rig.settle();
    rig.wants_frame = false;
    rig.jump = Some(target);
    rig.frame(vec![]);
    rig.jump = None;
    rig.run_requested();
    rig
}

#[test]
fn a_jump_ends_in_view_with_only_the_requested_frames() {
    for size in [egui::vec2(400., 400.), egui::vec2(436., 900.), egui::vec2(1200., 800.)] {
        for target in [20, 77, 150] {
            let rig = requested_jump(target, size);
            let rows: Vec<usize> = rig.heights.visible.iter().map(|(i, _)| *i).collect();
            assert!(rows.contains(&target), "jump to {target} at {size:?}: rows in view are {rows:?}");
        }
    }
}

#[test]
fn the_wheel_right_after_a_jump_lets_go_of_the_target() {
    let mut rig = Rig::new(2);
    rig.events = (0..200).map(|i| msg(&format!("m{i}"), 6)).collect();
    rig.settle();
    rig.jump = Some(100);
    rig.frame(vec![]);
    rig.jump = None;
    rig.frame(vec![egui::Event::PointerMoved(egui::pos2(200., 200.))]);
    rig.frame(vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., 300.), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() }]);
    // Before settle(): without the release the pin lives on for several frames, then lets go by itself.
    assert!(rig.heights.pin.is_none(), "the wheel did not release the pin");
    rig.settle();
    assert!(!rig.heights.visible.iter().any(|(i, _)| *i == 100), "the view went back to the target after the wheel");
}

// ---- Anchoring, compensation and early paging -------------------------------------
// The reader's anchor is the first row in view (`pos` = its id + px into it): same id and same px = the visible event did not move on screen.

fn media_row(name: &str, kind: matrix_engine::history::MediaKind) -> DemoEvent {
    // No info.w/h: `Media` carries only kind/label/animated today, so the row is measured with the GUESS placeholder.
    let mut e = msg(name, 1);
    e.media = Some(matrix_engine::history::Media { kind, label: "Image".into(), animated: false, encrypted: false, dims: None, album: None, thumb: None, sticker: None });
    e
}

impl Rig {
    /// Index of the first row in view (the anchor row).
    fn anchor_index(&self) -> usize {
        let id = &self.heights.pos.as_ref().expect("reader is scrolled up").0;
        self.events.iter().position(|e| eid(e) == *id).expect("anchor row is loaded")
    }

    /// A page arrives and ONE frame is drawn (the arrival frame): the anchor must already be in place, no settling frames to hide a jump.
    fn arrive_one_frame(&mut self, page: Vec<DemoEvent>) {
        self.events.splice(0..0, page);
        self.frame(vec![]);
    }
}

#[test]
fn a_page_of_n_rows_on_top_keeps_the_anchored_row_where_it_was_in_the_arrival_frame_and_after() {
    for n in [1usize, 10, 50] {
        let mut rig = Rig::new(ROWS);
        let before = rig.scrolled_up(600.);
        rig.arrive_one_frame((0..n).map(|i| msg(&format!("old{n}_{i}"), 3)).collect());
        rig.assert_still(&before); // arrival frame, no settling
        rig.settle();
        rig.assert_still(&before);
    }
}

#[test]
fn a_page_with_media_rows_without_width_and_height_keeps_the_anchored_row_still() {
    use matrix_engine::history::MediaKind::*;
    let mut rig = Rig::new(ROWS);
    let before = rig.scrolled_up(600.);
    let page = vec![media_row("img0", Image), msg("t", 2), media_row("vid0", Video), media_row("file0", File)];
    rig.arrive_one_frame(page);
    rig.assert_still(&before);
    rig.settle();
    rig.assert_still(&before);
}

#[test]
fn a_row_above_the_view_that_grows_keeps_the_anchored_row_still() {
    // The row just above the first visible one (and one far above) gets taller: a late image, a decrypted message.
    for above in [1usize, 5] {
        let mut rig = Rig::new(ROWS);
        let before = rig.scrolled_up(600.);
        let at = rig.anchor_index().checked_sub(above).expect("rows above the view");
        rig.events[at] = msg(&format!("m{at}"), 12);
        rig.frame(vec![]);
        rig.assert_still(&before);
        rig.settle();
        rig.assert_still(&before);
    }
}

#[test]
fn a_message_decrypted_late_above_the_view_keeps_the_anchored_row_still() {
    let mut rig = Rig::new(ROWS);
    let at = { rig.wheel(600.); rig.anchor_index() - 2 };
    rig.events[at].utd = true; // «unable to decrypt» placeholder first
    rig.settle();
    let before = rig.heights.pos.clone();
    assert!(before.is_some());
    rig.events[at] = msg(&format!("m{at}"), 10); // then the real text, taller
    rig.frame(vec![]);
    rig.assert_still(&before);
    rig.settle();
    rig.assert_still(&before);
}

#[test]
fn the_new_messages_line_appearing_above_the_view_keeps_the_anchored_row_still() {
    let mut rig = Rig::new(ROWS);
    let before = rig.scrolled_up(600.);
    let above = rig.anchor_index() - 3;
    rig.heights.divider = Some(eid(&rig.events[above]));
    rig.frame(vec![]);
    rig.assert_still(&before);
    rig.settle();
    rig.assert_still(&before);
}

#[test]
fn an_empty_page_or_the_start_of_the_history_changes_nothing() {
    let mut rig = Rig::new(ROWS);
    let before = rig.scrolled_up(600.);
    rig.arrive_one_frame(Vec::new()); // empty page: same rows
    rig.assert_still(&before);
    rig.settle();
    rig.assert_still(&before);
    let (rows, at_bottom) = (rig.events.len(), rig.heights.at_bottom);
    rig.settle();
    assert_eq!((rig.events.len(), rig.heights.at_bottom), (rows, at_bottom));
}

#[test]
fn several_pages_in_a_row_do_not_drift_the_anchored_row() {
    // 12 pages: the old drift came from a per-page error that added up (and from chained requests).
    let mut rig = Rig::new(ROWS);
    let before = rig.scrolled_up(600.);
    for p in 0..12 {
        rig.arrive_one_frame((0..20).map(|i| msg(&format!("p{p}_{i}"), 2 + i % 3)).collect());
        rig.assert_still(&before);
    }
    rig.settle();
    rig.assert_still(&before);
}

// Touch: a fling, a finger that catches it, a long press, a menu that stays open. The timeline has its own long press
// (`touch_menu::long_press`, not egui's 0.8 s one and not `touch_list::tapped`): these tests drive `show` as the app does.

/// A list of messages as wide as the column, so a finger anywhere along a row is on a bubble (not in the air beside a short one).
fn wide_rig() -> Rig {
    let mut rig = Rig::new(ROWS);
    rig.events = (0..ROWS).map(|i| msg(&format!("w{i}"), 1)).map(|mut e| { e.text.push_str(&" lorem ipsum dolor".repeat(8)); e }).collect();
    rig.settle();
    rig
}

/// Where the finger lands on a message; a hold of this length is past both the app's long press (`touch_menu::HOLD`) and egui's (0.8 s).
const FINGER: egui::Pos2 = egui::pos2(200., 200.);
const LONG: f64 = 0.9;

impl Rig {
    /// The finger stays on `FINGER` until the menu opens (at most `LONG`); returns whether it did.
    fn hold_until_menu(&mut self) -> bool {
        for _ in 0..(LONG / 0.016) as usize {
            self.touch_frame(0.016, vec![]);
            if self.lift.is_some() {
                self.touch_frame(0.016, vec![]); // the next frame draws the lifted bubble (`lift_rect`)
                return true;
            }
        }
        false
    }

    /// Top of the lifted bubble on screen: moves with any scroll, at the end of the list too.
    fn bubble_top(&self) -> f32 {
        self.acts.lift_rect.expect("the lifted bubble was not drawn").top()
    }

    /// The finger stays still on a list that is in the state `(view, bubble)` for `secs`: nothing moves in any frame.
    fn assert_frozen(&mut self, secs: f64, what: &str) {
        let (view, bubble) = (self.view_at(), self.bubble_top());
        for k in 0..(secs / 0.016) as usize {
            self.touch_frame(0.016, vec![]);
            assert_eq!(self.view_at(), view, "{what}: the list moved (frame {k}), anchor row and offset");
            assert!((self.bubble_top() - bubble).abs() < 0.5, "{what}: the lifted bubble moved by {}px (frame {k})", self.bubble_top() - bubble);
        }
    }
}

#[test]
fn long_press_on_a_still_list_opens_the_menu_on_the_message_under_the_finger() {
    // Control: the harness itself, with no fling in the way.
    let mut rig = wide_rig();
    rig.finger_down(FINGER);
    assert!(rig.hold_until_menu(), "the menu never opened under a still finger on a still list");
    assert!(rig.acts.lift_rect.is_some_and(|r| r.contains(FINGER)));
    rig.assert_frozen(0.3, "still list");
}

#[test]
fn touch_that_catches_a_fling_stops_it_and_opens_nothing() {
    let mut rig = wide_rig();
    rig.fling_up();
    rig.finger_down(FINGER);
    // The press itself may take a frame or two to be seen; from then on the view must hold.
    rig.finger_waits(0.05);
    let held = rig.view_at();
    for k in 0..12 {
        rig.touch_frame(0.016, vec![]);
        assert_eq!(rig.view_at(), held, "the finger that catches the fling must stop the list (frame {k})");
    }
    rig.finger_up(FINGER);
    // Lifted again: the list stays where the finger stopped it.
    for k in 0..30 {
        rig.touch_frame(0.016, vec![]);
        assert_eq!(rig.view_at(), held, "the list set off again after the finger that caught it lifted (frame {k})");
    }
    assert!(rig.menu.is_none() && rig.lift.is_none() && rig.acts.held.is_none(), "a catch opens no menu");
    assert!(!rig.heights.go_bottom && rig.acts.profile.is_none() && rig.acts.open_link.is_none() && rig.acts.picture.is_none(), "a catch presses nothing");
}

#[test]
fn long_press_after_a_fling_opens_the_menu_on_the_message_under_the_finger_and_the_list_stays_put() {
    let mut rig = wide_rig();
    rig.fling_up();
    rig.finger_down(FINGER);
    assert!(rig.hold_until_menu(), "the menu never opened under a still finger");
    assert!(rig.acts.lift_rect.is_some_and(|r| r.contains(FINGER)), "the menu is on the message under the finger now, not on the one it started on");
    // From the moment it opens until it is closed (the finger stays, then lets go): not one point.
    rig.assert_frozen(0.5, "finger still on the open menu");
    rig.finger_up(FINGER);
    rig.assert_frozen(0.5, "finger lifted, menu still open");
}

/// The menu is open (finger lifted) on `rig`; a new message arrives: nothing moves, before or after it.
fn new_message_under_the_open_menu(mut rig: Rig) {
    rig.finger_up(FINGER);
    rig.assert_frozen(0.3, "menu open, before the message");
    let before = (rig.view_at(), rig.bubble_top());
    rig.events.push(msg("new", 2));
    rig.touch_frame(0.016, vec![]);
    rig.assert_frozen(0.5, "after the message");
    assert_eq!((rig.view_at(), rig.bubble_top()), before, "the new message moved the view");
}

#[test]
fn a_new_message_while_the_menu_is_open_after_a_fling_does_not_move_the_list() {
    let mut rig = wide_rig();
    rig.fling_up();
    rig.finger_down(FINGER);
    assert!(rig.hold_until_menu(), "the menu never opened");
    new_message_under_the_open_menu(rig);
}

#[test]
fn a_new_message_while_the_menu_is_open_after_a_wheel_scroll_does_not_move_the_list() {
    // No inertia in play, and far enough from the end (past the 200 px that still count as «at the bottom» and follow): only the new row.
    let mut rig = wide_rig();
    rig.wheel(600.);
    rig.finger_down(FINGER);
    assert!(rig.hold_until_menu(), "the menu never opened");
    new_message_under_the_open_menu(rig);
}

#[test]
fn a_new_message_while_the_menu_is_open_at_the_bottom_does_not_move_the_list() {
    // At the end of the history (and within 200 px of it): the timeline follows the end by itself, which would slide the lifted bubble away from the finger.
    let mut rig = wide_rig();
    rig.finger_down(FINGER);
    assert!(rig.hold_until_menu(), "the menu never opened");
    rig.finger_up(FINGER);
    rig.assert_frozen(0.2, "before the message");
    let before = rig.bubble_top();
    rig.events.push(msg("new", 2));
    rig.assert_frozen(0.5, "after the message");
    assert!((rig.bubble_top() - before).abs() < 0.5, "the bubble slid by {}px under the open menu", rig.bubble_top() - before);
}

#[test]
fn desktop_wheel_and_trackpad_scroll_by_what_they_are_given_and_open_no_menu() {
    for source in [egui::MouseWheelSource::Wheel, egui::MouseWheelSource::Trackpad] {
        let mut rig = Rig::new(ROWS);
        let name = format!("m{} line 0", rig.row_in_view());
        let before = rig.text_rect(&name).top();
        rig.frame(vec![egui::Event::PointerMoved(FINGER)]);
        rig.frame(vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., 60.), phase: egui::TouchPhase::Move, source, modifiers: Default::default() }]);
        rig.settle();
        let moved = rig.text_rect(&name).top() - before;
        assert!((moved - 60.).abs() <= 3., "{source:?}: moved by {moved}px, not 60");
        // A mouse held on a message is a selection, never a menu (no touch on this machine).
        rig.frame(vec![egui::Event::PointerButton { pos: FINGER, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
        for _ in 0..40 {
            rig.frame(vec![]);
        }
        assert!(rig.menu.is_none() && rig.lift.is_none(), "{source:?}: a held mouse button opened the touch menu");
    }
}

/// A wide list really glued to the very end (a message arrives with no menu and the timeline follows it); `wide_rig()` alone starts a few px above.
fn glued_rig() -> Rig {
    let mut rig = wide_rig();
    rig.events.push(msg("pre", 2));
    rig.settle();
    rig.settle();
    assert!(rig.last_in_view() && rig.last_text_in_view(), "the rig is not at the very end");
    rig
}

impl Rig {
    /// The last row's text ends inside the view.
    fn last_text_in_view(&self) -> bool {
        let name = self.events.last().unwrap().text.split(' ').next().unwrap().to_owned();
        self.texts.iter().filter(|(s, _)| s.starts_with(&name)).map(|(_, r)| r.bottom()).fold(f32::NAN, f32::max) <= self.size.y + 0.5
    }

    fn idle(&mut self, frames: usize) {
        for _ in 0..frames {
            self.touch_frame(0.016, vec![]);
        }
    }

    /// Long press, then the finger lifts: the menu stays open.
    fn menu_open(&mut self) {
        self.finger_down(FINGER);
        assert!(self.hold_until_menu(), "the menu never opened");
        self.finger_up(FINGER);
        self.idle(10);
    }

    /// The app drops the lift once the menu has closed.
    fn menu_close(&mut self) {
        self.lift = None;
        self.idle(40);
    }

    fn assert_at_the_end(&self, what: &str) {
        assert!(self.heights.at_bottom && self.last_in_view() && self.last_text_in_view(), "{what}: the last message is not in view (in view {}, text in view {})", self.last_in_view(), self.last_text_in_view());
    }
}

#[test]
fn an_older_page_under_the_open_menu_at_the_end_does_not_move_the_bubble_and_the_list_is_at_the_end_after_it_closes() {
    let mut rig = glued_rig();
    rig.menu_open();
    let before = rig.bubble_top();
    rig.events.splice(0..0, (0..10).map(|i| msg(&format!("old{i}"), 3)));
    for k in 0..20 {
        rig.touch_frame(0.016, vec![]);
        assert!((rig.bubble_top() - before).abs() < 0.5, "the page moved the bubble by {}px (frame {k})", rig.bubble_top() - before);
    }
    rig.menu_close();
    rig.assert_at_the_end("older page");
}

#[test]
fn an_older_page_under_the_open_menu_near_the_end_does_not_move_the_bubble() {
    for wheel in [60., 150.] {
        let mut rig = glued_rig();
        rig.wheel(wheel);
        rig.menu_open();
        let before = rig.acts.lift_rect.unwrap().top();
        rig.events.splice(0..0, (0..10).map(|i| msg(&format!("old{i}"), 3)));
        for k in 0..20 {
            rig.touch_frame(0.016, vec![]);
            assert!((rig.acts.lift_rect.unwrap().top() - before).abs() <= 0.5, "wheel {wheel}: the page moved the lifted bubble by {}px (frame {k})", rig.acts.lift_rect.unwrap().top() - before);
        }
    }
}

#[test]
fn an_older_page_after_another_change_under_the_open_menu_does_not_move_the_bubble() {
    for wheel in [0., 60.] {
        for shrink in [false, true] {
            let mut rig = glued_rig();
            rig.wheel(wheel);
            rig.menu_open();
            let before = rig.acts.lift_rect.unwrap().top();
            if shrink { rig.size.y = 250.; } else { rig.events.push(msg("late", 2)); }
            rig.idle(5);
            rig.events.splice(0..0, (0..10).map(|i| msg(&format!("old{i}"), 3)));
            for k in 0..20 {
                rig.touch_frame(0.016, vec![]);
                assert!((rig.acts.lift_rect.unwrap().top() - before).abs() <= 0.5, "wheel {wheel} shrink {shrink}: moved by {}px (frame {k})", rig.acts.lift_rect.unwrap().top() - before);
            }
        }
    }
}

#[test]
fn an_older_page_in_the_same_frame_as_another_change_under_the_open_menu_does_not_move_the_bubble() {
    for wheel in [0., 60.] {
        for shrink in [false, true] {
            let mut rig = glued_rig();
            rig.wheel(wheel);
            rig.menu_open();
            let before = rig.acts.lift_rect.unwrap().top();
            if shrink { rig.size.y = 250.; } else { rig.events.push(msg("late", 2)); }
            rig.events.splice(0..0, (0..10).map(|i| msg(&format!("old{i}"), 3)));
            for k in 0..20 {
                rig.touch_frame(0.016, vec![]);
                assert!((rig.acts.lift_rect.unwrap().top() - before).abs() <= 0.5, "wheel {wheel} shrink {shrink}: moved by {}px (frame {k})", rig.acts.lift_rect.unwrap().top() - before);
            }
        }
    }
}

#[test]
fn a_view_scrolled_up_after_a_menu_that_saw_a_change_stays_where_the_wheel_left_it() {
    let mut rig = glued_rig();
    rig.menu_open();
    rig.events.push(msg("late", 2));
    rig.idle(5);
    rig.menu_close();
    rig.wheel(60.); // within the slack of `at_bottom`: only a stale `menu_changed` would pull it back
    rig.idle(20);
    assert!(!rig.last_text_in_view(), "the list went back to the end");
}

#[test]
fn a_view_that_shrinks_under_the_open_menu_does_not_move_the_bubble_and_the_end_is_in_view_after_it_closes() {
    let mut rig = glued_rig();
    rig.menu_open();
    let before = rig.bubble_top();
    rig.size.y = 250.;
    rig.idle(8);
    assert!((rig.bubble_top() - before).abs() < 0.5, "the keyboard moved the bubble by {}px", rig.bubble_top() - before);
    rig.menu_close();
    rig.assert_at_the_end("shrunk view");
}

#[test]
fn a_row_that_grows_under_the_open_menu_does_not_move_the_bubble_and_the_end_is_in_view_after_it_closes() {
    let mut rig = glued_rig();
    rig.menu_open();
    let before = rig.bubble_top();
    rig.events.last_mut().unwrap().text.push_str("\nextra one\nextra two\nextra three");
    rig.idle(8);
    assert!((rig.bubble_top() - before).abs() < 0.5, "the growing row moved the bubble by {}px", rig.bubble_top() - before);
    rig.menu_close();
    rig.assert_at_the_end("grown row");
}

#[test]
fn a_tall_message_under_the_open_menu_does_not_move_the_bubble_and_is_followed_after_it_closes() {
    let mut rig = glued_rig();
    rig.menu_open();
    let before = rig.bubble_top();
    rig.events.push(msg("tall", 20));
    rig.idle(10);
    assert!((rig.bubble_top() - before).abs() < 0.5, "the message moved the bubble by {}px", rig.bubble_top() - before);
    rig.menu_close();
    rig.assert_at_the_end("tall message");
}

#[test]
fn a_reader_scrolled_up_stays_there_when_the_menu_closes_and_the_list_scrolls_again() {
    let mut rig = wide_rig();
    rig.scrolled_up(600.);
    rig.menu_open();
    let held = rig.view_at();
    rig.menu_close();
    assert_eq!(rig.view_at(), held, "closing the menu moved a reader who was scrolled up");
    rig.wheel(120.);
    assert_ne!(rig.view_at(), held, "the wheel does nothing after the menu closed");
}

#[test]
fn the_list_scrolls_again_after_the_menu_closes_at_the_end() {
    let mut rig = glued_rig();
    rig.menu_open();
    rig.menu_close();
    rig.wheel(300.);
    assert!(rig.view_at().is_some() && !rig.last_in_view(), "the wheel does nothing after the menu closed");
}

#[test]
fn a_menu_opened_and_closed_near_the_end_with_nothing_changed_does_not_move_the_list() {
    for dy in [60., 150.] {
        let mut rig = glued_rig();
        rig.wheel(dy);
        assert!(rig.heights.at_bottom && !rig.last_in_view(), "not near the end");
        let before = rig.heights.offset;
        rig.menu_open();
        rig.menu_close();
        assert!((rig.heights.offset - before).abs() < 0.5, "{dy}px above the end: closing the menu moved the list by {}px", rig.heights.offset - before);
    }
}

#[test]
fn a_reader_far_from_the_end_is_not_pulled_down_when_a_message_arrived_under_the_menu() {
    let mut rig = glued_rig();
    rig.wheel(600.);
    assert!(!rig.heights.at_bottom, "still within the slack");
    rig.menu_open();
    let held = rig.view_at();
    rig.events.push(msg("late", 2));
    rig.idle(5);
    rig.menu_close();
    assert_eq!(rig.view_at(), held, "the reader far from the end was pulled down");
}

#[test]
fn a_batch_of_messages_arriving_at_once_at_the_end_keeps_the_list_at_the_end() {
    // Slow frames: several seconds of a busy room land in one frame, far more than the 200 px of slack.
    let mut rig = glued_rig();
    rig.events.extend((0..40).map(|i| msg(&format!("b{i}"), 3)));
    rig.idle(40);
    rig.assert_at_the_end("batch at the end");
}

#[test]
fn messages_arriving_under_the_menu_and_a_batch_after_it_closes_keep_the_list_at_the_end() {
    let mut rig = glued_rig();
    rig.menu_open();
    rig.events.extend((0..20).map(|i| msg(&format!("u{i}"), 3)));
    rig.idle(10);
    rig.lift = None;
    rig.events.extend((0..40).map(|i| msg(&format!("v{i}"), 3)));
    rig.idle(40);
    rig.assert_at_the_end("batch after the menu closed");
}

/// Big busy rooms: rows keep arriving while the finger rests (also across one long frame). The list holds still under
/// the finger, so the menu opens on the message that was pressed.
#[test]
fn rows_arriving_during_the_hold_do_not_move_the_message_out_from_under_the_finger() {
    let mut free = wide_rig();
    let top = free.text_rect("w28").top();
    free.events.push(msg("late", 6));
    free.settle();
    assert!(free.text_rect("w28").top() < top - 50., "control: with no finger down the list follows the new row");
    let mut still = wide_rig();
    still.finger_down(FINGER);
    assert!(still.hold_until_menu());
    let pressed = still.lift.clone();
    crate::mobile::FORCE_TOUCH.set(false);
    // Frames of 16 ms, then one of 500 ms that is also the one the hold completes in.
    for dt in [0.016, 0.5] {
        let mut rig = wide_rig();
        rig.finger_down(FINGER);
        rig.events.push(msg("late", 6));
        rig.touch_frame(dt, vec![]);
        rig.events.push(msg("later", 6));
        assert!(rig.lift.is_some() || rig.hold_until_menu(), "dt={dt}: no menu");
        assert_eq!(rig.lift, pressed, "dt={dt}: the menu is on another message");
        crate::mobile::FORCE_TOUCH.set(false);
    }
}

// ---- A date line or «New messages» over the anchored row ------------------------------

impl Rig {
    fn painted_drift(&mut self, text: &str, before: f32) -> f32 {
        (0..12).map(|_| {
            self.frame(vec![]);
            (self.text_rect(text).top() - before).abs()
        }).fold(0., f32::max)
    }
}

#[test]
fn the_unread_divider_keeps_the_anchor_text_still_from_the_first_frame() {
    for touch in [false, true] {
        crate::mobile::FORCE_TOUCH.set(touch);
        let mut rig = Rig::new(ROWS);
        if touch {
            rig.size = egui::vec2(360., 740.);
            crate::touch_list::apply_touch(&rig.ctx);
            rig.ctx.set_zoom_factor(1.15);
            rig.settle();
        }
        rig.scrolled_up(600.);
        let at = rig.anchor_index();
        let name = format!("m{at} line 1");
        let before = rig.text_rect(&name).top();
        rig.heights.divider = Some(eid(&rig.events[at]));
        let added = rig.painted_drift(&name, before);
        rig.heights.divider = None;
        let removed = rig.painted_drift(&name, before);
        assert!(added.max(removed) <= 1., "touch={touch}: anchor drift with divider: added {added}px, removed {removed}px");
    }
    crate::mobile::FORCE_TOUCH.set(false);
}

#[test]
fn a_same_day_prepend_keeps_the_old_first_rows_text_still_from_the_first_frame() {
    let mut drift = Vec::new();
    for offset in [0., 40.] {
        let mut rig = Rig::new(ROWS);
        rig.scrolled_up(4000.);
        if offset > 0. { rig.wheel(-offset); }
        assert_eq!(rig.anchor_index(), 0);
        assert!((rig.heights.offset - offset).abs() <= 1.);
        let name = "m0 line 1";
        let before = rig.text_rect(name).top();
        rig.events.splice(0..0, (0..10).map(|i| msg(&format!("old{i}"), 2)));
        drift.push(rig.painted_drift(name, before));
    }
    assert!(drift.iter().all(|d| *d <= 1.), "anchor drift at offsets 0px and 40px: {drift:?}");
}

#[test]
fn an_older_page_under_the_open_menu_in_a_short_room_does_not_move_the_bubble() {
    for (rows, wheel) in [(5, 0.), (7, 0.), (9, 0.), (9, 60.)] {
        let mut rig = Rig::new(rows);
        rig.events = (0..rows).map(|i| msg(&format!("w{i}"), 1)).map(|mut e| { e.text.push_str(&" lorem ipsum dolor".repeat(8)); e }).collect();
        rig.settle();
        rig.settle();
        if wheel > 0. { rig.wheel(wheel); }
        // The finger goes on the last row: in a short room (200, 200) may be empty.
        let finger = egui::pos2(200., rig.text_rect(&format!("w{} ", rows - 1)).center().y);
        rig.finger_down(finger);
        assert!(rig.hold_until_menu(), "{rows} rows, wheel {wheel}: the menu never opened");
        rig.finger_up(finger);
        rig.idle(10);
        let before = rig.bubble_top();
        rig.events.splice(0..0, (0..10).map(|i| msg(&format!("old{i}"), 3)));
        for k in 0..20 {
            rig.touch_frame(0.016, vec![]);
            assert!((rig.bubble_top() - before).abs() <= 0.5, "{rows} rows, wheel {wheel}: the page moved the lifted bubble by {}px (frame {k})", rig.bubble_top() - before);
        }
    }
}

fn press(rig: &mut Rig, key: egui::Key) {
    let ev = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    rig.frame(vec![ev(true), ev(false)]);
    rig.settle();
}

#[test]
fn page_home_and_end_keys_move_the_chat_and_stay_there() {
    let last = |rig: &Rig| rig.heights.visible.last().map(|(i, _)| *i);
    let first = |rig: &Rig| rig.heights.visible.first().map(|(i, _)| *i).unwrap();
    let mut rig = Rig::new(ROWS);
    crate::scroll_keys::install(&rig.ctx);
    rig.settle();
    assert_eq!(last(&rig), Some(ROWS - 1));
    let bottom = first(&rig);
    press(&mut rig, egui::Key::PageUp);
    let one = first(&rig);
    assert!(one < bottom && last(&rig).unwrap() >= bottom.saturating_sub(1), "one screen up: first {one}, was {bottom}");
    press(&mut rig, egui::Key::PageDown);
    assert_eq!(last(&rig), Some(ROWS - 1), "and one screen back");
    press(&mut rig, egui::Key::Home);
    assert_eq!(first(&rig), 0, "Home: the oldest loaded message, not pulled back to the end");
    assert!(!rig.heights.at_bottom);
    // The older page that Home asks for lands above: the reader stays on the row they were on.
    rig.events.splice(0..0, (0..10).map(|i| msg(&format!("old{i}"), 2)));
    rig.settle();
    // The row that was on top (now index 10) is still there, with at most the last older one peeking above it.
    assert!((9..=10).contains(&first(&rig)), "the row read stays in view when older history arrives: {}", first(&rig));
    press(&mut rig, egui::Key::Home);
    assert_eq!(first(&rig), 0);
    press(&mut rig, egui::Key::End);
    assert_eq!(last(&rig), Some(rig.events.len() - 1), "End: the last message");
    assert!(rig.heights.at_bottom);
}

fn key_events(key: egui::Key) -> Vec<egui::Event> {
    [true, false].map(|pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }).into()
}

/// A jump whose pin is still holding, then a page key with the pointer at `x`.
fn key_after_a_jump(x: f32) -> Rig {
    let mut rig = Rig::new(2);
    crate::scroll_keys::install(&rig.ctx);
    rig.side = true;
    rig.size = egui::vec2(500., 400.);
    rig.events = (0..200).map(|i| msg(&format!("m{i}"), 6)).collect();
    rig.settle();
    rig.jump = Some(100);
    rig.frame(vec![]);
    rig.jump = None;
    let mut events = vec![egui::Event::PointerMoved(egui::pos2(x, 200.))];
    events.extend(key_events(egui::Key::PageUp));
    rig.frame(events);
    rig
}

#[test]
fn a_page_key_on_the_timeline_lets_go_of_the_jump_target() {
    assert!(key_after_a_jump(300.).heights.pin.is_none(), "the key did not release the pin");
    assert!(key_after_a_jump(50.).heights.pin.is_some(), "a key for another list released the pin");
}

/// A tall batch arrives at the bottom and, while the glue to the end travels, a page key with the pointer at `x`.
fn key_while_gluing(x: f32) -> Rig {
    let mut rig = Rig::new(ROWS);
    crate::scroll_keys::install(&rig.ctx);
    rig.side = true;
    rig.size = egui::vec2(500., 400.);
    rig.settle();
    rig.events.extend((0..10).map(|i| msg(&format!("new{i}"), 6)));
    rig.frame(vec![]);
    assert!(rig.heights.gluing, "no glue on the way");
    let mut events = vec![egui::Event::PointerMoved(egui::pos2(x, 200.))];
    events.extend(key_events(egui::Key::PageUp));
    rig.frame(events);
    rig
}

#[test]
fn a_page_key_on_the_timeline_takes_over_from_the_glue_to_the_end() {
    let mut rig = key_while_gluing(300.);
    assert!(!rig.heights.gluing, "the glue went on over the key");
    rig.settle();
    assert!(!rig.heights.at_bottom, "pulled back to the end");
    assert!(key_while_gluing(50.).heights.gluing, "a key for another list stopped the glue");
}

#[test]
fn show_says_when_the_list_moves_so_the_videos_can_hold_still() {
    let mut rig = Rig::new(ROWS);
    assert!(!rig.acts.scrolled, "at rest");
    let wheel = egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., 120.), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() };
    rig.frame(vec![egui::Event::PointerMoved(egui::pos2(200., 200.))]);
    let mut moved = false;
    rig.frame(vec![wheel]);
    for _ in 0..3 {
        moved |= rig.acts.scrolled;
        rig.frame(vec![]);
    }
    assert!(moved, "the wheel moved the list");
    rig.settle();
    rig.settle();
    assert!(!rig.acts.scrolled, "at rest again");
}

/// Whether any of the next `n` frames (the first with `input`) says the reader moved the list.
fn moves(rig: &mut Rig, input: Vec<egui::Event>, n: usize) -> bool {
    rig.frame(input);
    let mut moved = rig.acts.scrolled;
    for _ in 1..n {
        rig.frame(vec![]);
        moved |= rig.acts.scrolled;
    }
    moved
}

#[test]
fn an_older_page_above_a_reader_who_stopped_does_not_hold_the_videos() {
    let mut rig = Rig::new(ROWS);
    rig.scrolled_up(600.);
    rig.settle();
    let page = (0..20).map(|i| msg(&format!("old{i}"), 2)).chain(rig.events.drain(..)).collect();
    rig.events = page;
    assert!(!moves(&mut rig, vec![], 8));
}

#[test]
fn a_new_message_at_the_bottom_does_not_hold_the_videos() {
    let mut rig = Rig::new(ROWS);
    rig.settle();
    rig.events.push(msg("new", 6));
    assert!(!moves(&mut rig, vec![], 8));
    assert!(rig.last_in_view(), "the list followed it");
}

#[test]
fn a_row_growing_at_the_bottom_does_not_hold_the_videos() {
    let mut rig = Rig::new(ROWS);
    rig.settle();
    rig.events.last_mut().expect("rows").text = "one\ntwo\nthree\nfour\nfive\nsix".into();
    assert!(!moves(&mut rig, vec![], 8));
    assert!(rig.last_in_view(), "the list followed it");
}

#[test]
fn the_keyboard_shrinking_the_view_does_not_hold_the_videos() {
    let mut rig = Rig::new(ROWS);
    rig.settle();
    rig.size.y = 250.;
    assert!(!moves(&mut rig, vec![], 8));
}

#[test]
fn a_fling_holds_the_videos_while_it_goes_on_after_the_finger() {
    let mut rig = Rig::new(ROWS);
    rig.fling_up();
    assert!(rig.acts.scrolled, "the first frame of the fling");
    assert!(moves(&mut rig, vec![], 3));
}

#[test]
fn a_drag_holds_the_videos() {
    let mut rig = Rig::new(ROWS);
    let (from, to) = (egui::pos2(200., 60.), egui::pos2(200., 340.));
    rig.finger_down(from);
    let mut moved = false;
    for k in 1..=8 {
        rig.finger_drags(from, from + (to - from) * (k as f32 / 8.), 1);
        moved |= rig.acts.scrolled;
    }
    assert!(moved);
}

#[test]
fn a_page_key_holds_the_videos() {
    let mut rig = Rig::new(ROWS);
    crate::scroll_keys::install(&rig.ctx);
    rig.settle();
    let mut input = vec![egui::Event::PointerMoved(egui::pos2(200., 200.))];
    input.extend(key_events(egui::Key::PageUp));
    assert!(moves(&mut rig, input, 8));
}

#[test]
fn a_jump_holds_the_videos() {
    let mut rig = Rig::new(ROWS);
    rig.settle();
    rig.jump = Some(3);
    rig.frame(vec![]);
    let mut moved = rig.acts.scrolled;
    rig.jump = None;
    moved |= moves(&mut rig, vec![], 8);
    assert!(moved);
}

#[test]
fn going_to_the_bottom_holds_the_videos() {
    let mut rig = Rig::new(ROWS);
    rig.scrolled_up(600.);
    rig.settle();
    rig.heights.go_bottom = true;
    assert!(moves(&mut rig, vec![], 8));
}
