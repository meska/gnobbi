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
}

impl Rig {
    fn new(rows: usize) -> Self {
        let mut rig = Rig { ctx: egui::Context::default(), events: (0..rows).map(|i| msg(&format!("m{i}"), 2)).collect(), heights: Heights::default(), pictures: Pictures::default(), avatars: Avatars::default(), time: 0., jump: None, wants_frame: false, size: egui::vec2(400., 400.), acts: Acts::default(), texts: Vec::new() };
        rig.settle();
        assert!(rig.heights.ready, "the room never finished opening");
        rig
    }

    /// One frame with `input` events (a wheel turn, a pointer move).
    fn frame(&mut self, input: Vec<egui::Event>) {
        let history = DemoHistory::new(scope(), self.events.len());
        let tokens = matrix_desktop::Theme::Dark.tokens();
        self.time += 0.05;
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)), events: input, time: Some(self.time), ..Default::default() };
        let (events, heights, pictures, avatars, jump) = (&self.events, &mut self.heights, &self.pictures, &self.avatars, self.jump);
        let mut acts = Acts::default();
        let mut out = self.ctx.run_ui(raw, |ui| {
            show(ui, 0, events, &history, heights, pictures, avatars, &mut acts, 3, &Default::default(), &tokens, jump, None);
        });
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
    e.media = Some(matrix_engine::history::Media { kind, label: "Image".into(), animated: false, encrypted: false, dims: None, album: None, thumb: None });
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
