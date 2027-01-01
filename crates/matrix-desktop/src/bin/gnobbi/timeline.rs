//! Central column: the selected room's messages, read-only. Rows have different heights, so the
//! heights seen so far are cached and off-screen rows are replaced by empty space.
#[cfg(test)]
#[path = "photo_bounds_tests.rs"]
mod photo_bounds_tests;
#[cfg(test)]
#[path = "sender_bounds_tests.rs"]
mod sender_bounds_tests;
#[cfg(test)]
#[path = "timeline_width_tests.rs"]
mod timeline_width_tests;
#[cfg(test)]
#[path = "video_bubble_tests.rs"]
mod video_bubble_tests;

use crate::list::rgb;
use eframe::egui::{self, Align, Color32, CornerRadius, RichText, Vec2};
use crate::media_cards::Role;
use matrix_desktop::{DemoEvent, DesignTokens, i18n};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Scrub { Start, Move, End, Click }

/// The upgrade link at the top of the history.
#[derive(Clone, Default)]
pub struct PreviousRoom {
    pub busy: bool,
    pub line: Option<&'static str>,
    pub failed: bool,
}

/// The «Previous room» row shows only where the history starts (everything loaded, no page left) and the room replaces another.
pub fn previous_room_shows(status: matrix_desktop::HistoryStatus, predecessor: Option<&str>) -> bool {
    status == matrix_desktop::HistoryStatus::Start && predecessor.is_some()
}

/// Poll clicks of this frame: (poll start, option index).
#[derive(Default)]
pub struct CallOffer {
    /// No call of ours runs, in a chat that can be called.
    pub answer: bool,
    /// And the server can start one.
    pub back: bool,
    /// The notification ringing now: its membership may not have synced yet.
    pub ringing: Option<String>,
}

#[derive(Default)]
pub struct Acts {
    /// Set by the app before drawing: what the call rows may offer.
    pub calls: CallOffer,
    /// Set by the app before drawing: the room's unread threads, for the round button over «go to bottom».
    pub threads: crate::thread_list::Unread,
    /// That button was pressed.
    pub next_thread: bool,
    /// «Answer» (true) or «Call back» (false) of a call row was pressed.
    pub call: Option<(matrix_domain::EventId, bool)>,
    #[cfg(feature = "stt-whisper")]
    pub speech: crate::transcription::View,
    /// Translations to draw, and what the rows ask for.
    #[cfg(feature = "mt-local")]
    pub translate: crate::msg_translate::Frame,
    pub vote: Option<(matrix_domain::EventId, usize)>,
    /// «See votes»: the poll whose voters to show.
    pub votes: Option<matrix_domain::EventId>,
    /// The play/pause button of a voice note was pressed.
    pub play: Option<matrix_domain::EventId>,
    /// The waveform of a voice note was clicked or dragged: (note, 0..=1 along the bars, phase).
    pub scrub: Option<(matrix_domain::EventId, f32, Scrub)>,
    /// Set by the app before drawing: the note being played (or loaded) and how far it is.
    pub now_playing: Option<(matrix_domain::EventId, bool, f32, Vec<f32>)>,
    pub open_link: Option<matrix_desktop::SafeWebUrl>,
    pub picture: Option<(matrix_domain::EventId, bool, String)>,
    /// A tap on an `m.sticker`: its sheet opens (message, sticker, moving by mimetype), never the viewer.
    pub sticker: Option<(matrix_domain::EventId, matrix_engine::stickers::Sticker, bool)>,
    /// «Retry» under a sticker the send queue gave up on.
    pub retry: Option<matrix_domain::TransactionId>,
    /// Set by the app before drawing: the picture of each inline video that is playing, drawn in place of its thumbnail.
    pub video_frames: std::collections::HashMap<matrix_domain::EventId, egui::TextureHandle>,
    /// Set by `show`: the downloaded videos whose picture is on screen this frame (the ones that may play).
    pub video_seen: Vec<matrix_domain::EventId>,
    /// Set by `show`: the reader moved the list (wheel, drag, fling, keys, jump): the videos hold still.
    pub scrolled: bool,
    /// Set by `show`: the thread roots drawn this frame (and whether they have a count).
    pub thread_seen: Vec<(matrix_domain::EventId, bool)>,
    /// The name or picture of a sender (or a mention) was clicked: the member to show.
    pub profile: Option<String>,
    /// The quote of a reply was clicked: the original to scroll to.
    pub reply_jump: Option<matrix_domain::EventId>,
    /// The message just jumped to, lit for a moment.
    pub flash: Option<matrix_domain::EventId>,
    /// Set by `show`: the lit message was drawn this frame (starts its clock).
    pub flash_drawn: bool,
    /// Veil strength of the lit message (0..1) and the searched word to mark in it.
    pub flash_alpha: f32,
    pub flash_term: Option<String>,
    /// Set by the app before drawing, only at the start of the history: the room this one replaces (its join progress or error, and whether that error is red).
    pub previous: Option<PreviousRoom>,
    /// Set by `show`: the «Previous room» row was pressed.
    pub open_previous: bool,
    /// The long press of this frame, if it landed on this list (set by `show`).
    pub press: Option<egui::Pos2>,
    /// Set by the app before drawing: the message the touch menu lifts over the dimmed chat, and how far (0..1).
    pub lift: Option<(matrix_domain::ScopedTimelineId, f32)>,
    /// Where that message's bubble is this frame.
    pub lift_rect: Option<egui::Rect>,
    /// The bubble a long press opened the menu on (the menu `show` returns names the message).
    pub held: Option<egui::Rect>,
    /// `held` came from a right click, not a long press.
    pub by_click: bool,
    /// The viewport of the list.
    pub view: Option<egui::Rect>,
    /// Taps of this session on reaction pills not yet shown by the server (set by the app before drawing).
    pub wishes: Vec<matrix_desktop::Wish>,
    /// What the pills asked for this frame.
    pub react: crate::reactions::Acts,
    /// The card of this file was asked to open it.
    pub open_file: Option<(matrix_domain::EventId, String)>,
    /// The Share of the file's menu or the card's Export icon: the only ways to the system share sheet.
    pub share_file: Option<(matrix_domain::EventId, String)>,
    pub reveal_file: Option<matrix_domain::EventId>,
    /// Files saved this session.
    pub saved: std::collections::HashSet<matrix_domain::EventId>,
    /// The cancel of a running download was pressed.
    pub cancel_transfer: bool,
    /// Set by the app before drawing: the link previews the open room may show, by URL (empty when off or the room is encrypted).
    pub previews: std::sync::Arc<std::collections::HashMap<String, matrix_engine::link_preview::LinkPreview>>,
    /// Set by the app before drawing: the download running now, `(file, bytes received, declared size)`.
    pub transfer: Option<(matrix_domain::EventId, u64, Option<u64>)>,
    /// Set by the app before drawing: the auto download settings, the network and what is already in memory. None = no buttons.
    pub auto: Option<AutoView>,
    /// A download button was pressed: the event and what it is.
    pub fetch: Option<(matrix_domain::EventId, matrix_desktop::auto_download::Kind)>,
    /// Set by the app before drawing: debug mode and «Origin labels» are on, so every element of a bubble carries a small origin label.
    pub origin_labels: bool,
}

/// What the rows need to know to show a download button where the app does not fetch by itself.
#[derive(Default)]
pub struct AutoView {
    pub policy: matrix_desktop::auto_download::AutoDownload,
    pub net: matrix_desktop::auto_download::Network,
    /// In memory already, and the fetches that failed or were cancelled (their button comes back).
    pub fetched: std::collections::HashSet<matrix_domain::EventId>,
    pub stopped: std::collections::HashSet<matrix_domain::EventId>,
}

impl AutoView {
    /// `Some(size)` when this attachment shows the download button (with its declared size): held back by the settings, or its
    /// automatic fetch stopped, and not in memory.
    pub fn button(&self, e: &DemoEvent) -> Option<Option<u64>> {
        use matrix_desktop::auto_download::{Decision, Kind};
        let (Some(media), matrix_domain::TimelineId::Server(id)) = (e.media.as_ref(), &e.id.id) else { return None };
        let kind = Kind::of(media.kind)?;
        if e.redacted || self.fetched.contains(id) || (kind == Kind::Photo && media.label == "Sticker") {
            return None;
        }
        let shows = match self.policy.decide(kind, self.net, e.attachment_size) {
            Decision::Button => true,
            Decision::Fetch => self.stopped.contains(id) || (kind == Kind::Photo && e.attachment_size.is_none()),
            Decision::Nothing => false,
        };
        shows.then_some(e.attachment_size)
    }
}

#[cfg(test)]
pub fn test_media(id: &str, kind: matrix_engine::history::MediaKind, label: &str, size: Option<u64>) -> DemoEvent {
    let scope = matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:fixture.invalid") };
    DemoEvent {
        forwarded: false, location: None,
        server_confirmed: true, redacted: false, annotation: String::new(), reactions: Vec::new(), transaction_id: None,
        id: matrix_domain::ScopedTimelineId { scope, id: matrix_domain::TimelineId::Server(matrix_domain::EventId::new(id)) },
        text: String::new(), outgoing: false, send_state: None, timestamp_ms: 0, styles: Vec::new(), mentions: Vec::new(),
        highlighted: false, thread: None, thread_root: None, reply_to: None, status: false, status_row: None, utd: false,
        video: None, audio: None, poll: None, attachment_name: None, attachment_size: size, sender: None, time: String::new(),
        media: Some(matrix_engine::history::Media { kind, label: label.into(), animated: false, encrypted: false, dims: None, album: None, thumb: None, sticker: None }),
    }
}

/// A call row for the screenshot view and the tests.
#[cfg(any(test, debug_assertions))]
pub fn demo_call(n: usize, mine: bool, live: bool) -> matrix_engine::history::HistoryEvent {
    use matrix_engine::status_line::{Status, StatusRow};
    matrix_engine::history::HistoryEvent {
        forwarded: false, poll: None, location: None, event_id: matrix_domain::EventId::new(format!("$call{n}:fixture.invalid")), body: String::new(), outgoing: false, redacted: false,
        timestamp_ms: 1_760_000_000_000 + n as u64 * 60_000,
        sender: matrix_engine::history::HistorySender { id: "@anna:fixture.invalid".into(), name: Some("Anna".into()), avatar: None },
        video: None, audio: None, media: None, styles: Vec::new(), mentions: Vec::new(), highlighted: true, thread: None, thread_root: None, reply_to: None, status: true,
        status_row: Some(StatusRow { status: Status::Call { mine, live, end: Default::default() }, actor: "Anna".into(), subject: "Anna".into(), reason: None }),
        reactions: Vec::new(), utd: false, attachment_name: None, attachment_size: None,
    }
}

/// `GNOBBI_EGUI_VIEW=call-rows[-live|-group]`: the call bubbles between two messages, as the timeline draws them. Plain: every way a call
/// ends, both ways; `-live`: calls still on; `-group`: a room with avatars, where nothing is offered.
#[cfg(debug_assertions)]
pub fn demo_call_rows(ui: &mut egui::Ui, state: &str, t: &DesignTokens) {
    let scope = matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!demo:fixture.invalid") };
    let mut history = matrix_desktop::DemoHistory::new(scope, 0);
    use matrix_engine::status_line::{CallEnd, Status};
    let group = state == "-rows-group";
    let calls: &[(bool, bool, CallEnd)] = match state {
        "-rows-live" => &[(false, true, CallEnd::Unknown), (true, true, CallEnd::Unknown), (false, false, CallEnd::Unanswered)],
        "-rows-group" => &[(false, false, CallEnd::Unanswered), (true, false, CallEnd::Lasted(65)), (false, true, CallEnd::Unknown)],
        _ => &[(false, false, CallEnd::Unanswered), (true, false, CallEnd::Unanswered), (true, false, CallEnd::Declined), (false, false, CallEnd::Lasted(65)), (true, false, CallEnd::Lasted(3725)), (false, false, CallEnd::Unknown)],
    };
    let said = |n: usize, outgoing: bool, body: &str| {
        let mut e = demo_call(n, false, false);
        (e.status, e.status_row, e.highlighted, e.outgoing, e.body) = (false, None, false, outgoing, body.into());
        e
    };
    let mut events = vec![said(90, false, "Ci sentiamo dopo pranzo?")];
    events.extend(calls.iter().enumerate().map(|(i, &(mine, live, end))| {
        let mut call = demo_call(i, mine, live);
        if let Some(row) = &mut call.status_row { row.status = Status::Call { mine, live, end }; }
        call
    }));
    events.push(said(91, true, "Va bene, ti chiamo io"));
    history.refresh_server(events);
    let mut acts = Acts { calls: CallOffer { answer: !group, back: !group, ringing: None }, ..Default::default() };
    for e in history.events() {
        row(ui, e, &Default::default(), &Default::default(), &mut acts, None, (false, false), group, &[], &[], t);
    }
}

const SAVE_DISC: f32 = 28.;

/// Debug mode: a small origin label over the top right of the element drawn since `top`; painted only, it takes no room.
fn dev_tag(ui: &egui::Ui, on: bool, top: f32, what: &str, t: &DesignTokens) {
    let r = ui.max_rect();
    dev_tag_in(ui, on, top, what, t, (r.left(), r.right()), false);
}

/// Same, between the `span` edges (left, right), at the trailing edge or, with `leading`, the leading one.
fn dev_tag_in(ui: &egui::Ui, on: bool, top: f32, what: &str, t: &DesignTokens, span: (f32, f32), leading: bool) {
    if !on { return; }
    let g = ui.painter().layout_no_wrap(what.to_owned(), egui::FontId::monospace(8.), rgb(t.secondary));
    let x = if g.size().x > span.1 - span.0 { if crate::dir::rtl() { span.1 - g.size().x } else { span.0 } } else if crate::dir::rtl() != leading { span.0 } else { span.1 - g.size().x };
    let at = egui::pos2(x, top);
    ui.painter().rect_filled(egui::Rect::from_min_size(at, g.size()).expand(1.), 2., rgb(t.surface).gamma_multiply(0.8));
    ui.painter().galley(at, g, rgb(t.secondary));
}

fn save_disc(ui: &mut egui::Ui, hit: egui::Rect, key: &str) -> bool {
    let c = hit.center();
    let resp = crate::metrics::clickable(ui.interact(hit, ui.scope_id().with(("save-disc", key)), egui::Sense::click()));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, i18n::t("Save")));
    let p = ui.painter();
    p.circle_filled(c, SAVE_DISC / 2., Color32::from_black_alpha(if resp.hovered() || resp.has_focus() { 190 } else { 150 }));
    if resp.has_focus() {
        p.circle_stroke(c, SAVE_DISC / 2., ui.visuals().selection.stroke);
    }
    crate::icons::paint(p, c, crate::icons::Icon::DownloadSimple, false, 16., Color32::WHITE);
    resp.clicked()
}

/// Where the menu was asked for on the bubble `rect` this frame: a right click, or a long press (`acts.held` then carries the bubble).
/// Read from the input, not a widget over the bubble: a click-sensing widget on top would swallow the clicks of the link and the download button.
fn menu_at(ui: &egui::Ui, rect: egui::Rect, e: &DemoEvent, acts: &mut Acts) -> Option<egui::Pos2> {
    if acts.lift.as_ref().is_some_and(|(id, _)| *id == e.id) {
        acts.lift_rect = Some(rect);
    }
    let click = right_click_on(ui, rect);
    let press = acts.press.filter(|p| rect.contains(*p) && ui.is_rect_visible(rect));
    if press.is_some() || click.is_some() {
        acts.held = Some(rect);
        acts.by_click = press.is_none();
    }
    click.or(press)
}

/// A right click on `rect` that lands on this list: not through a popup, a drawer or a panel drawn above it (their rect is another layer).
fn right_click_on(ui: &egui::Ui, rect: egui::Rect) -> Option<egui::Pos2> {
    let p = ui.input(|i| if i.pointer.button_clicked(egui::PointerButton::Secondary) { i.pointer.interact_pos() } else { None })?;
    (rect.contains(p) && ui.is_rect_visible(rect) && ui.clip_rect().contains(p) && ui.ctx().layer_id_at(p) == Some(ui.layer_id())).then_some(p)
}

/// Test hook (debug builds): GNOBBI_DEBUG_LONGPRESS_MSG=<index> long-presses that row once, a few seconds after the room is laid out;
/// a negative index counts from the newest message (-1).
#[cfg(debug_assertions)]
fn debug_press(i: usize, len: usize) -> bool {
    use std::sync::{OnceLock, atomic::{AtomicBool, Ordering}};
    static WANT: OnceLock<Option<i64>> = OnceLock::new();
    static SINCE: OnceLock<std::time::Instant> = OnceLock::new();
    static DONE: AtomicBool = AtomicBool::new(false);
    let Some(want) = *WANT.get_or_init(|| matrix_desktop::hooks::var("GNOBBI_DEBUG_LONGPRESS_MSG").ok()?.parse().ok()) else { return false };
    (if want < 0 { len as i64 + want } else { want }) == i as i64 && SINCE.get_or_init(std::time::Instant::now).elapsed().as_secs() >= 4 && !DONE.swap(true, Ordering::Relaxed)
}

pub(crate) fn link_parts(text: &str) -> Vec<(&str, Option<matrix_desktop::SafeWebUrl>)> {
    let mut parts = Vec::new();
    let mut start = 0;
    for link in matrix_desktop::message_links(text) {
        if start < link.range.start {
            parts.push((&text[start..link.range.start], None));
        }
        parts.push((&text[link.range.clone()], Some(link.url)));
        start = link.range.end;
    }
    if start < text.len() {
        parts.push((&text[start..], None));
    }
    parts
}

#[cfg(test)]
mod tests {
    #[test]
    fn reactions_sit_under_the_caption_else_on_the_media_edge() {
        use matrix_engine::history::MediaKind::{Image, Video};
        for (kind, label) in [(Image, "Photo"), (Video, "Video"), (Image, "Sticker")] {
            let mut e = super::test_media("$m", kind, label, None);
            assert!(super::pills_over_media(&e), "{label} without caption: on the bottom edge");
            e.text = "caption".into();
            assert!(!super::pills_over_media(&e), "{label} with caption: under the text");
        }
    }

    #[test]
    fn the_previous_room_row_shows_only_at_the_start_of_a_replacing_room() {
        use matrix_desktop::HistoryStatus::*;
        assert!(super::previous_room_shows(Start, Some("!old:t")));
        assert!(!super::previous_room_shows(Start, None));
        for s in [More, Loading, Failed, Empty] { assert!(!super::previous_room_shows(s, Some("!old:t")), "pages pending: no row"); }
    }

    #[test]
    fn an_unsent_sticker_shows_at_once_and_retry_names_its_message() {
        let mut e = super::test_media("$txn", matrix_engine::history::MediaKind::Image, "Sticker", None);
        let txn = matrix_domain::TransactionId::new("txn");
        e.id.id = matrix_domain::TimelineId::Pending(txn.clone());
        e.outgoing = true;
        e.text.clear();
        let ctx = crate::icons::test_context();
        let retry = matrix_desktop::i18n::t("Retry");
        for (state, offered) in [(matrix_desktop::DemoSendState::Pending, false), (matrix_desktop::DemoSendState::Failed, true)] {
            e.send_state = Some(state);
            let mut acts = super::Acts::default();
            let mut frame = |events: Vec<egui::Event>| {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 600.))), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| { super::row(ui, &e, &Default::default(), &Default::default(), &mut acts, None, (false, false), false, &[], &[], &matrix_desktop::LIGHT); });
                out.textures_delta.clear();
                out.shapes.iter().find_map(|s| match &s.shape { egui::Shape::Text(t) if t.galley.text() == retry => Some(t.visual_bounding_rect().center()), _ => None })
            };
            let at = (0..3).map(|_| frame(Vec::new())).last().unwrap();
            assert_eq!(at.is_some(), offered, "{state:?}");
            if let Some(pos) = at {
                let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                for events in [vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)]] { frame(events); }
                assert_eq!(acts.retry.as_ref(), Some(&txn));
            }
        }
    }

    /// The bars move only with new frames: asked by the viewport that draws the note (main or a chat window), and only while it plays.
    #[test]
    fn a_playing_voice_note_asks_its_viewport_for_frames_and_a_paused_one_does_not() {
        use std::time::Duration;
        let id = matrix_domain::EventId::new("$v:t.invalid");
        let mut e = super::test_media("$v:t.invalid", matrix_engine::history::MediaKind::File, "Voice message", None);
        e.media = None;
        e.audio = Some(matrix_engine::history::AudioInfo { duration_ms: Some(4000), size: None, voice: true, waveform: vec![] });
        let window = egui::ViewportId::from_hash_of("chat window");
        for viewport in [egui::ViewportId::ROOT, window] {
            let asked = |now: Option<(matrix_domain::EventId, bool)>| {
                let ctx = crate::icons::test_context();
                let mut input = egui::RawInput { viewport_id: viewport, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))), ..Default::default() };
                input.viewports.insert(viewport, Default::default());
                let mut delay = Duration::ZERO;
                // The first passes ask for frames on their own (new widgets): the last one is measured.
                for _ in 0..6 {
                    let mut acts = super::Acts { now_playing: now.clone().map(|(id, playing)| (id, playing, 0.5, vec![])), ..Default::default() };
                    let mut out = ctx.run_ui(input.clone(), |ui| { super::row(ui, &e, &Default::default(), &Default::default(), &mut acts, None, (false, false), false, &[], &[], &matrix_desktop::LIGHT); });
                    out.textures_delta.clear();
                    delay = out.viewport_output[&viewport].repaint_delay;
                }
                delay
            };
            let playing = asked(Some((id.clone(), true)));
            assert!(playing <= Duration::from_millis(33), "{viewport:?}: a playing note asks within 33 ms, got {playing:?}");
            // Paused or finished, another note playing, nothing loaded.
            for still in [Some((id.clone(), false)), Some((matrix_domain::EventId::new("$other:t.invalid"), true)), None] {
                assert_eq!(asked(still.clone()), Duration::MAX, "{viewport:?}: no frames for {still:?}");
            }
        }
    }

    /// A call bubble on a phone and on a desktop, pressed in its middle (on «Answer» when it has one): the words on screen, the
    /// middle of the bubble's words across the row (0 = left edge, 1 = right), «Answer» drawn, and what the press reports.
    fn call_bubble(width: f32, (mine, live, ringing): (bool, bool, bool), end: matrix_engine::status_line::CallEnd, offer: bool) -> (String, f32, bool, Option<bool>) {
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let mut history = matrix_desktop::DemoHistory::new(matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:t.invalid") }, 0);
        let mut call = super::demo_call(0, mine, live);
        call.status_row.as_mut().unwrap().status = matrix_engine::status_line::Status::Call { mine, live, end };
        history.refresh_server(vec![call]);
        let e = history.events()[0].clone();
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut acts = super::Acts { calls: super::CallOffer { answer: offer, back: offer, ringing: ringing.then(|| "$call0:fixture.invalid".to_owned()) }, ..Default::default() };
        let mut frame = |events: Vec<egui::Event>, acts: &mut super::Acts| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { super::row(ui, &e, &Default::default(), &Default::default(), acts, None, (false, false), false, &[], &[], &tokens); });
            out.textures_delta.clear();
            out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some((t.galley.text().to_owned(), t.visual_bounding_rect())) } else { None }).collect::<Vec<_>>()
        };
        frame(vec![], &mut acts);
        let seen = frame(vec![], &mut acts);
        let answer = seen.iter().find(|(text, _)| text == matrix_desktop::i18n::t("Answer")).map(|(_, at)| at.center());
        let t = matrix_desktop::i18n::t;
        let title = seen.iter().find(|(text, _)| [t("Outgoing call"), t("Incoming call")].contains(&text.as_str())).expect("the title").1;
        let pos = answer.unwrap_or(title.center());
        let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(pos)], vec![press(true)], vec![press(false)]] {
            frame(events, &mut acts);
        }
        (seen.iter().map(|(text, _)| text.clone()).collect::<Vec<_>>().join("|"), title.center().x / width, answer.is_some(), acts.call.map(|(_, answer)| answer))
    }

    #[test]
    fn a_call_is_a_bubble_on_the_side_of_who_rang() {
        use matrix_engine::status_line::CallEnd::*;
        use matrix_desktop::i18n::{t, t_ctx};
        for width in [291., 436., 1280.] {
            for end in [Unknown, Unanswered, Declined, Lasted(65)] {
                let (words, at, answer, pressed) = call_bubble(width, (true, false, false), end, true);
                assert!(words.contains(t("Outgoing call")) && at > 0.5, "{width} {end:?}: ours on the far side: {words} at {at}");
                assert_eq!((answer, pressed), (false, Some(false)), "{width} {end:?}: a press calls back");
                let (words, at, answer, pressed) = call_bubble(width, (false, false, false), end, true);
                assert!(words.contains(t("Incoming call")) && at < 0.5, "{width} {end:?}: theirs on the near side: {words} at {at}");
                assert_eq!((answer, pressed), (false, Some(false)), "{width} {end:?}");
            }
            // How it went, after the time.
            for (mine, end, detail) in [(true, Unanswered, t_ctx("call", "No answer")), (false, Unanswered, t_ctx("call", "Missed")), (true, Declined, t_ctx("call", "Declined")), (false, Lasted(65), "01:05")] {
                let words = call_bubble(width, (mine, false, false), end, true).0;
                assert!(words.contains(&format!(" · {detail}")), "{width}: {words}");
                assert!(!words.contains(t("Call back")), "no wide button: {words}");
            }
        }
    }

    #[test]
    fn a_call_bubble_answers_while_the_call_is_on() {
        use matrix_engine::status_line::CallEnd::Unknown;
        for width in [291., 436., 1280.] {
            assert_eq!(call_bubble(width, (false, true, false), Unknown, true).2, true, "{width}");
            assert_eq!(call_bubble(width, (false, true, false), Unknown, true).3, Some(true), "{width}");
            // The ring is here before the caller's membership.
            assert_eq!(call_bubble(width, (false, false, true), Unknown, true).3, Some(true), "{width}");
            // Who called has nothing to answer, and a press of a call still on calls nobody.
            let (_, _, answer, pressed) = call_bubble(width, (true, true, false), Unknown, true);
            assert_eq!((answer, pressed), (false, None), "{width}");
            // A chat that cannot be called (a group, a call of ours running): the bubble only tells.
            assert_eq!(call_bubble(width, (false, false, false), Unknown, false).3, None, "{width}");
            assert_eq!(call_bubble(width, (false, true, false), Unknown, false).2, false, "{width}");
        }
    }

    /// WCAG contrast of the arrow of an answered call on both bubbles of every theme: a graphic, 3:1.
    #[test]
    fn the_arrow_of_an_answered_call_shows_on_both_bubbles_of_every_theme() {
        let lum = |c: egui::Color32| { let l = |v: u8| { let v = v as f32 / 255.; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } }; 0.2126 * l(c.r()) + 0.7152 * l(c.g()) + 0.0722 * l(c.b()) };
        for theme in matrix_desktop::Theme::ALL {
            let t = theme.tokens();
            for bubble in [t.surface, t.outgoing] {
                let (a, b) = (lum(super::call_made(crate::list::rgb(bubble))), lum(crate::list::rgb(bubble)));
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(ratio >= 3., "{} bubble {bubble:06x}: {ratio:.2}", theme.label());
            }
        }
    }

    /// Draws the timeline for a few frames with `previous`, optionally pressing where the «Previous room» row is: (row drawn, row pressed).
    fn previous_row(previous: Option<super::PreviousRoom>, press: bool) -> (bool, bool) {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        let ctx = crate::icons::test_context();
        let history = matrix_desktop::DemoHistory::new(RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!new:t.invalid") }, 3);
        let (mut heights, pictures, avatars, readers) = (super::Heights::default(), Default::default(), Default::default(), Default::default());
        let mut acts = super::Acts { previous, ..Default::default() };
        let mut frame = |events: Vec<egui::Event>, acts: &mut super::Acts| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500., 600.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { super::show(ui, 0, history.events(), &history, &mut heights, &pictures, &avatars, acts, 2, &readers, &matrix_desktop::LIGHT, None, None); });
            out.textures_delta.clear();
            fn walk(s: &egui::epaint::Shape, into: &mut Option<egui::Pos2>) {
                match s {
                    // The label in the current language (other tests may leave a locale set).
                    egui::epaint::Shape::Text(t) if t.galley.text().contains(matrix_desktop::i18n::t("Previous room")) => *into = Some(t.pos + t.galley.rect.center().to_vec2()),
                    egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                    _ => {}
                }
            }
            let mut at = None;
            out.shapes.iter().for_each(|c| walk(&c.shape, &mut at));
            at
        };
        // A room opens unpainted until measured: let it settle (3 short rows fit: the top band is in view).
        let mut at = None;
        for _ in 0..8 {
            at = frame(vec![], &mut acts).or(at);
        }
        at = frame(vec![], &mut acts);
        if let (true, Some(at)) = (press, at) {
            let b = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![egui::Event::PointerMoved(at)], vec![b(true)], vec![b(false)], vec![]] { frame(events, &mut acts); }
        }
        (at.is_some(), acts.open_previous)
    }

    /// The pill of a link (not a member, or a room) is pressable and hands its link to the app, not to the member card.
    #[test]
    fn a_link_pill_opens_its_link() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        use matrix_engine::{history::{HistoryEvent, HistorySender}, rich_text::{MentionKind, MentionSpan}};
        let ctx = crate::icons::test_context();
        let (text, url) = ("@ghost:t.invalid", "https://matrix.to/#/@ghost:t.invalid");
        let row = HistoryEvent {
            forwarded: false, poll: None, location: None, redacted: false, event_id: matrix_domain::EventId::new("$e:t.invalid"), body: text.into(),
            outgoing: false, timestamp_ms: 0, sender: HistorySender::new("@bot:t.invalid", Some("Bot")), video: None, audio: None, styles: Vec::new(),
            mentions: vec![MentionSpan { range: 0..text.len(), kind: MentionKind::Link { url: url.into(), sender: HistorySender::new(text, None) } }],
            highlighted: false, thread: None, thread_root: None, reply_to: None, status: false, status_row: None,
            reactions: Vec::new(), utd: false, attachment_name: None, attachment_size: None, media: None,
        };
        let mut history = matrix_desktop::DemoHistory::new(RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!bot:t.invalid") }, 0);
        history.prepend_server(vec![row]);
        let (mut heights, pictures, avatars, readers) = (super::Heights::default(), Default::default(), Default::default(), Default::default());
        let mut frame = |events: Vec<egui::Event>, acts: &mut super::Acts| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500., 600.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { super::show(ui, 0, history.events(), &history, &mut heights, &pictures, &avatars, acts, 2, &readers, &matrix_desktop::LIGHT, None, None); });
            out.textures_delta.clear();
            out.shapes.iter().find_map(|c| match &c.shape { egui::epaint::Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect().center()), _ => None })
        };
        let mut acts = super::Acts::default();
        let mut at = None;
        for _ in 0..4 { at = frame(Vec::new(), &mut acts); }
        let at = at.expect("pill painted");
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], Vec::new()] { frame(events, &mut acts); }
        assert_eq!(acts.open_link.as_ref().map(|u| u.as_str()), Some(url));
        assert_eq!(acts.profile, None);
    }

    /// Lays out one message made of link pills; returns every painted text with the centre height of its first row.
    fn pill_rows(width: f32, body: &str, pills: &[&str]) -> Vec<(String, Option<f32>)> {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        use matrix_engine::{history::{HistoryEvent, HistorySender}, rich_text::{MentionKind, MentionSpan}};
        let ctx = crate::icons::test_context();
        let mentions = pills.iter().map(|p| {
            let at = body.find(p).unwrap();
            MentionSpan { range: at..at + p.len(), kind: MentionKind::Link { url: "https://matrix.to/#/@a:t.invalid".into(), sender: HistorySender::new(p, None) } }
        }).collect();
        let row = HistoryEvent {
            forwarded: false, poll: None, location: None, redacted: false, event_id: matrix_domain::EventId::new("$e:t.invalid"), body: body.into(),
            outgoing: false, timestamp_ms: 0, sender: HistorySender::new("@bot:t.invalid", Some("Bot")), video: None, audio: None, styles: Vec::new(),
            mentions, highlighted: false, thread: None, thread_root: None, reply_to: None, status: false, status_row: None,
            reactions: Vec::new(), utd: false, attachment_name: None, attachment_size: None, media: None,
        };
        let mut history = matrix_desktop::DemoHistory::new(RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!bot:t.invalid") }, 0);
        history.prepend_server(vec![row]);
        let (mut heights, pictures, avatars, readers) = (super::Heights::default(), Default::default(), Default::default(), Default::default());
        let mut painted = Vec::new();
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.))), ..Default::default() };
            let mut acts = super::Acts::default();
            let mut out = ctx.run_ui(input, |ui| { super::show(ui, 0, history.events(), &history, &mut heights, &pictures, &avatars, &mut acts, 2, &readers, &matrix_desktop::LIGHT, None, None); });
            out.textures_delta.clear();
            painted = out.shapes.iter().filter_map(|c| match &c.shape {
                egui::epaint::Shape::Text(t) => Some((t.galley.text().to_owned(), t.galley.rows.first().filter(|r| !r.glyphs.is_empty()).map(|r| t.pos.y + r.rect().center().y))),
                _ => None,
            }).collect();
        }
        painted
    }

    fn row_of(painted: &[(String, Option<f32>)], text: &str) -> f32 {
        painted.iter().find(|p| p.0 == text).unwrap_or_else(|| panic!("{text:?} not painted: {painted:?}")).1.unwrap_or(f32::NAN)
    }

    /// The avatar of a pill never stays alone on a line: an id longer than the line starts beside it.
    #[test]
    fn a_pill_avatar_keeps_its_name_beside_it() {
        let id = "@wa_lid-65163461963864:matrix-desktop.test";
        for width in [240., 300., 360., 436.] {
            for before in ["a ", "Created chat with ", "Created chat with lid-65163 and "] {
                let painted = pill_rows(width, &format!("{before}{id}"), &[id]);
                let (avatar, name) = (row_of(&painted, "WA"), row_of(&painted, id));
                assert!((avatar - name).abs() < 10., "{width} {before:?}: avatar {avatar}, name {name}");
            }
        }
    }

    /// The same for a name of several words, at every width: its first word stays beside the avatar.
    #[test]
    fn a_pill_avatar_keeps_the_first_word_of_its_name_beside_it() {
        let name = "WhatsApp bridge bot";
        for width in 150..440 {
            let painted = pill_rows(width as f32, &format!("4 membro: Membro {name}"), &[name]);
            let (avatar, first) = (row_of(&painted, "WH"), row_of(&painted, name));
            assert!((avatar - first).abs() < 10., "{width}: avatar {avatar}, name {first}");
        }
    }

    /// The bubble is as wide as its line with the pill avatars in it: what fits one line is not wrapped.
    #[test]
    fn a_bubble_counts_the_pill_avatars_in_its_width() {
        let painted = pill_rows(1280., "Stanza Salotto alias Diretta", &["Salotto", "Diretta"]);
        let first = row_of(&painted, "SA");
        for text in ["Salotto", "DI", "Diretta"] {
            assert!((row_of(&painted, text) - first).abs() < 10., "{text}: {painted:?}");
        }
    }

    /// Only the thread roots near the view are reported: their counts are the ones asked to the server.
    #[test]
    fn only_thread_roots_on_screen_are_reported() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        let ctx = crate::icons::test_context();
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!new:t.invalid") };
        let row = |i: usize| matrix_engine::history::HistoryEvent {
            forwarded: false, poll: None, location: None, redacted: false, event_id: matrix_domain::EventId::new(format!("$e{i}:t.invalid")), body: format!("row {i}"),
            outgoing: false, timestamp_ms: 0, sender: matrix_engine::history::HistorySender::new("@anna:t.invalid", Some("Anna")), video: None, audio: None,
            styles: Vec::new(), mentions: Vec::new(), highlighted: false, thread_root: None, reply_to: None, status: false, status_row: None,
            thread: (i == 0 || i == 99).then_some(matrix_engine::history::ThreadInfo { num_replies: None, latest_sender: None, unread: 0, mentions: 0 }),
            reactions: Vec::new(), utd: false, attachment_name: None, attachment_size: None, media: None,
        };
        let mut history = matrix_desktop::DemoHistory::new(scope, 0);
        history.prepend_server((0..100).map(row).collect());
        let bottom = matrix_domain::EventId::new("$e99:t.invalid");
        let (mut heights, pictures, avatars, readers) = (super::Heights::default(), Default::default(), Default::default(), Default::default());
        let mut seen = Vec::new();
        for _ in 0..12 {
            let mut acts = super::Acts::default();
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500., 600.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { super::show(ui, 0, history.events(), &history, &mut heights, &pictures, &avatars, &mut acts, 2, &readers, &matrix_desktop::LIGHT, None, None); });
            out.textures_delta.clear();
            seen = acts.thread_seen;
        }
        assert_eq!(seen, [(bottom, false)], "the root far above the view is not asked");
    }

    #[test]
    fn the_previous_room_row_is_drawn_and_pressable_only_when_the_app_hands_it_over() {
        assert_eq!(previous_row(None, true), (false, false), "no predecessor or pages pending: nothing drawn, nothing to press");
        assert_eq!(previous_row(Some(super::PreviousRoom::default()), false), (true, false), "at the start: drawn, not pressed yet");
        assert_eq!(previous_row(Some(super::PreviousRoom::default()), true), (true, true), "a tap opens the previous room");
        assert_eq!(previous_row(Some(super::PreviousRoom { busy: true, ..Default::default() }), true), (true, false), "join running: the row is off, a second tap does nothing");
    }

    #[test]
    fn the_export_icon_of_a_file_row_raises_the_share_and_not_the_open() {
        crate::mobile::FORCE_TOUCH.set(true);
        let mut e = super::test_media("$pdf:fixture.invalid", matrix_engine::history::MediaKind::File, "File", Some(1024));
        e.attachment_name = Some("relazione.pdf".into());
        let history = matrix_desktop::DemoHistory::seeded(e.id.scope.clone(), e);
        let (mut heights, pictures, avatars, readers) = (super::Heights::default(), Default::default(), Default::default(), Default::default());
        let mut acts = super::Acts::default();
        let tapped = crate::media_cards::probe::tap_export(egui::vec2(500., 600.), |ui| {
            let mut a = super::Acts::default();
            super::show(ui, 0, history.events(), &history, &mut heights, &pictures, &avatars, &mut a, 2, &readers, &matrix_desktop::LIGHT, None, None);
            (acts.share_file, acts.open_file) = (a.share_file.or(acts.share_file.take()), a.open_file.or(acts.open_file.take()));
        });
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(tapped, "the Export icon is painted");
        assert_eq!(acts.share_file, Some((matrix_domain::EventId::new("$pdf:fixture.invalid"), "relazione.pdf".into())));
        assert!(acts.open_file.is_none());
    }

    #[test]
    fn the_download_button_shows_only_where_the_settings_hold_the_file_back() {
        use super::AutoView;
        use matrix_desktop::auto_download::{Kind, Limit, Network};
        use matrix_engine::history::MediaKind::{File, Image};
        let id = matrix_domain::EventId::new("$f");
        let file = super::test_media("$f", File, "File", Some(8 << 20));
        let mut view = AutoView { net: Network::Wifi, ..Default::default() };
        view.policy.set(Kind::File, Network::Wifi, Limit::Mb5);
        assert_eq!(view.button(&file), Some(Some(8 << 20)), "over the limit: the button, with the size");
        view.policy.set(Kind::File, Network::Wifi, Limit::Always);
        assert_eq!(view.button(&file), None, "fetched by itself: no button");
        view.stopped.insert(id.clone());
        assert_eq!(view.button(&file), Some(Some(8 << 20)), "stopped: the button is back");
        view.fetched.insert(id);
        assert_eq!(view.button(&file), None, "in memory");
        view.fetched.clear();
        view.policy.set(Kind::File, Network::Wifi, Limit::Mb5);
        let mut gone = super::test_media("$f", File, "File", Some(8 << 20));
        gone.redacted = true;
        assert_eq!(view.button(&gone), None, "a deleted message");
        view.policy.set(Kind::Photo, Network::Wifi, Limit::Never);
        assert_eq!(view.button(&super::test_media("$f", Image, "Sticker", Some(1 << 20))), None);
    }
    use eframe::egui;
    use matrix_desktop::i18n;

    /// The real timeline row of a file message, one of its icons pressed: what the list reports, as `(acts, wants_save)`.
    fn file_row(configure: impl Fn(&mut super::Acts, &mut super::DemoEvent), label: &str) -> (super::Acts, bool, Vec<String>) {
        use matrix_engine::history::MediaKind::File;
        let mut e = super::test_media("$f", File, "File", Some(1 << 20));
        e.attachment_name = Some("a.pdf".into());
        let mut acts = super::Acts::default();
        configure(&mut acts, &mut e);
        let (pictures, avatars, tokens) = (super::Pictures::default(), Default::default(), matrix_desktop::Theme::Dark.tokens());
        let mut save = false;
        let (_, tip) = crate::media_cards::probe::press(egui::vec2(360., 300.), Some(label), |ui| {
            save |= super::row(ui, &e, &pictures, &avatars, &mut acts, None, (false, false), false, &[], &[], &tokens).1;
        });
        (acts, save, tip)
    }

    /// Debug mode: each element of a bubble gets its origin label, and nothing moves; off, no label.
    #[test]
    fn debug_mode_labels_the_elements_of_a_bubble_without_moving_them() {
        let draw = |origin_labels: bool, file: bool| {
            let ctx = crate::icons::test_context();
            let mut e = super::test_media("$id1:fixture.invalid", matrix_engine::history::MediaKind::File, "File", Some(10));
            if file { e.attachment_name = Some("a.pdf".into()); } else { (e.media, e.text) = (None, "hello".into()); }
            e.time = "12:34".into();
            let mut acts = super::Acts { origin_labels, ..Default::default() };
            let tokens = matrix_desktop::Theme::Dark.tokens();
            let mut rect = egui::Rect::NOTHING;
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 600.))), ..Default::default() }, |ui| {
                super::row(ui, &e, &super::Pictures::default(), &Default::default(), &mut acts, None, (false, false), false, &[], &[], &tokens);
                rect = ui.min_rect();
            });
            out.textures_delta.clear();
            let text = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_owned()) } else { None }).collect::<Vec<_>>().join("|");
            (rect, text)
        };
        for file in [false, true] {
            let (off, off_text) = draw(false, file);
            let (on, on_text) = draw(true, file);
            assert_eq!(off, on, "the labels moved the layout");
            assert!(!off_text.contains(" · "), "{off_text}");
            assert!(on_text.contains(if file { "file_card · attachment_name" } else { "body · body" }) && on_text.contains("stamp · "), "{on_text}");
        }
    }

    /// The three states of the two switches: debug mode off; debug on, «Origin labels» off; both on. The flag the timeline gets is the app's own.
    const COMBOS: [(bool, bool); 3] = [(false, false), (true, false), (true, true)];
    fn painted((debug, option): (bool, bool)) -> bool { matrix_desktop::Preferences { debug, origin_labels: option, ..Default::default() }.shows_origin_labels() }

    /// The real row of `e`, drawn with the switches `sw` (debug, option): its bounds and the text it paints.
    fn origin_row(e: &super::DemoEvent, sw: (bool, bool)) -> (egui::Rect, String) {
        let (rect, text, _) = origin_labels(e, &[], sw);
        (rect, text)
    }

    /// Same, for an album run `album`, plus the rectangle of every origin label painted.
    fn origin_labels(e: &super::DemoEvent, album: &[super::DemoEvent], sw: (bool, bool)) -> (egui::Rect, String, Vec<egui::Rect>) {
        let ctx = crate::icons::test_context();
        let mut acts = super::Acts { origin_labels: painted(sw), ..Default::default() };
        acts.previews = std::sync::Arc::new([("https://fixture.invalid/".to_owned(), matrix_engine::link_preview::LinkPreview { title: Some("T".into()), description: Some("D".into()), image: None })].into());
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let mut rect = egui::Rect::NOTHING;
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), ..Default::default() }, |ui| {
            super::row(ui, e, &super::Pictures::default(), &Default::default(), &mut acts, Some("Anna"), (false, false), false, album, &[], &tokens);
            rect = ui.min_rect();
        });
        out.textures_delta.clear();
        let texts = || out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t) } else { None });
        let labels = texts().filter(|t| t.galley.text().contains(" · ")).map(|t| t.galley.rect.translate(t.pos.to_vec2())).collect();
        (rect, texts().map(|t| t.galley.text().to_owned()).collect::<Vec<_>>().join("|"), labels)
    }

    /// Each element of a bubble, one by one: its origin label is painted with the switch on, never with it off, and the layout is the same.
    #[test]
    fn every_element_of_a_bubble_has_its_origin_label_only_with_the_switch_on() {
        use matrix_engine::history::MediaKind::{File, Image};
        let text = || { let mut e = super::test_media("$t:fixture.invalid", File, "File", None); (e.media, e.text) = (None, "see https://fixture.invalid/ now".into()); e.time = "12:34".into(); e };
        let sender = |e: &mut super::DemoEvent| e.sender = Some(matrix_engine::history::HistorySender::new("@a:fixture.invalid", Some("Anna")));
        let like = || vec![matrix_engine::history::Reaction { key: "👍".into(), count: 1, senders: vec![], mine: false, pending: false }];
        let cases: Vec<(&str, super::DemoEvent)> = vec![
            ("body · body", text()),
            ("link_preview · link_preview", text()),
            ("stamp · time/status", text()),
            ("sender · sender.name", { let mut e = text(); sender(&mut e); e }),
            ("forwarded · forwarded", { let mut e = text(); e.forwarded = true; e }),
            ("reply_quote · reply_to", { let mut e = text(); e.reply_to = Some(matrix_engine::history::ReplyRef { event_id: matrix_domain::EventId::new("$o:fixture.invalid"), author: Some("Bea".into()), preview: Some("orig".into()), placeholder: false, state: matrix_engine::history::ReplyState::Resolved }); e }),
            ("reactions · reactions", { let mut e = text(); e.reactions = vec![matrix_engine::history::Reaction { key: "👍".into(), count: 1, senders: vec![], mine: false, pending: false }]; e }),
            ("sticker · attachment mxc", super::test_media("$s:fixture.invalid", Image, "Sticker", Some(10))),
            ("reactions · reactions", { let mut e = super::test_media("$o:fixture.invalid", Image, "Image", Some(10)); e.reactions = like(); e }),
            ("reactions · reactions", { let mut e = text(); e.thread = Some(matrix_engine::history::ThreadInfo { num_replies: Some(2), latest_sender: None, unread: 0, mentions: 0 }); e.reactions = like(); e }),
            ("thread_summary · thread", { let mut e = text(); e.thread = Some(matrix_engine::history::ThreadInfo { num_replies: Some(2), latest_sender: None, unread: 0, mentions: 0 }); e }),
            ("file_card · attachment_name", { let mut e = super::test_media("$f:fixture.invalid", File, "File", Some(10)); e.attachment_name = Some("a.pdf".into()); e }),
            ("media · attachment mxc", super::test_media("$i:fixture.invalid", Image, "Image", Some(10))),
            ("voice · audio", { let mut e = text(); e.audio = Some(matrix_engine::history::AudioInfo { duration_ms: Some(1000), size: None, voice: true, waveform: vec![] }); e }),
            ("place · location", { let mut e = text(); e.location = matrix_domain::Fix::new(45., 9., None); e }),
            ("poll · poll", { let mut e = text(); e.poll = Some(matrix_domain::Poll { question: "Q".into(), answers: vec![matrix_domain::PollAnswer { id: "a".into(), text: "A".into(), votes: 0, own: false, voted_by: Vec::new() }], max_selections: 1, multiple: false, disclosed: true, ended: false, voters: 0, can_end: false }); e }),
        ];
        for (label, e) in &cases {
            let (off, off_text) = origin_row(e, COMBOS[0]);
            let (on, on_text) = origin_row(e, COMBOS[2]);
            assert!(on_text.contains(label), "{label} missing with the switch on: {on_text}");
            // Debug on with the option off is the same row as debug off: same rectangle, same text.
            assert_eq!(origin_row(e, COMBOS[1]), (off, off_text.clone()), "{label}: debug without the option differs from debug off");
            assert!(!off_text.contains(label) && !off_text.contains(" · "), "{label} painted with the switch off: {off_text}");
            assert_eq!(off, on, "{label}: the labels moved the layout");
        }
        // An album is a run of pictures drawn by its last row.
        let album: Vec<_> = ["$a1:fixture.invalid", "$a2:fixture.invalid"].map(|id| super::test_media(id, Image, "Image", Some(10))).into();
        let (off, off_text, _) = origin_labels(&album[1], &album, COMBOS[0]);
        let (mid, mid_text, _) = origin_labels(&album[1], &album, COMBOS[1]);
        let (on, on_text, _) = origin_labels(&album[1], &album, COMBOS[2]);
        assert_eq!((mid, mid_text), (off, off_text.clone()), "album: debug without the option differs from debug off");
        assert!(on_text.contains("album · attachment mxc") && !off_text.contains(" · "), "{on_text}");
        assert_eq!(off, on, "album: the labels moved the layout");
    }

    /// Labels of one bubble never cover each other: text with reactions inside the bubble, and the other bubbles that carry several.
    #[test]
    fn the_origin_labels_of_a_bubble_do_not_overlap() {
        let mut e = super::test_media("$t:fixture.invalid", matrix_engine::history::MediaKind::File, "File", None);
        (e.media, e.text, e.time) = (None, "see https://fixture.invalid/ now, with a few more words to make a wide bubble".into(), "12:34".into());
        e.reactions = vec![matrix_engine::history::Reaction { key: "👍".into(), count: 1, senders: vec![], mine: false, pending: false }];
        let mut thread = e.clone();
        thread.thread = Some(matrix_engine::history::ThreadInfo { num_replies: Some(2), latest_sender: None, unread: 0, mentions: 0 });
        let mut short = e.clone();
        short.text = "ok".into();
        let mut file = super::test_media("$f:fixture.invalid", matrix_engine::history::MediaKind::File, "File", Some(10));
        file.attachment_name = Some("a.pdf".into());
        file.time = "12:34".into();
        for e in [e, thread, short, file] {
            for sw in &COMBOS[..2] { assert!(!origin_row(&e, *sw).1.contains(" · "), "labels without both switches {sw:?}"); }
            let (_, text, labels) = origin_labels(&e, &[], COMBOS[2]);
            assert!(text.contains("stamp · time/status"), "{text}");
            if e.attachment_name.is_some() { assert!(text.contains("file_card · attachment_name"), "{text}"); }
            else { assert!(text.contains("reactions · reactions"), "{text}"); }
            for (i, a) in labels.iter().enumerate() {
                for b in &labels[i + 1..] {
                    assert!(!a.intersects(*b), "labels overlap: {a:?} {b:?} in {text}");
                }
            }
        }
    }

    /// A bubble with several elements carries all their labels; an element that is missing has none (no attachment, no label).
    #[test]
    fn a_bubble_labels_what_it_holds_and_nothing_else() {
        use matrix_engine::history::MediaKind::File;
        let mut e = super::test_media("$m:fixture.invalid", File, "File", None);
        (e.media, e.text) = (None, "see https://fixture.invalid/ now".into());
        e.forwarded = true;
        e.thread = Some(matrix_engine::history::ThreadInfo { num_replies: Some(1), latest_sender: None, unread: 0, mentions: 0 });
        let (_, on) = origin_row(&e, COMBOS[2]);
        for l in ["forwarded · forwarded", "body · body", "link_preview · link_preview", "thread_summary · thread", "stamp · time/status"] {
            assert!(on.contains(l), "{l}: {on}");
        }
        for l in ["attachment", "reply_quote", "reactions", "poll", "place", "voice"] {
            assert!(!on.contains(l), "{l} labelled but absent: {on}");
        }
    }

    /// The text drawn for one row of a text message.
    fn row_text() -> String {
        let ctx = crate::icons::test_context();
        let mut e = super::test_media("$id1:fixture.invalid", matrix_engine::history::MediaKind::File, "File", None);
        (e.media, e.text, e.time) = (None, "hello".into(), "12:34".into());
        let mut acts = super::Acts::default();
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 600.))), ..Default::default() }, |ui| {
            super::row(ui, &e, &super::Pictures::default(), &Default::default(), &mut acts, None, (false, false), false, &[], &[], &tokens);
        });
        out.textures_delta.clear();
        out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_owned()) } else { None }).collect::<Vec<_>>().join("|")
    }

    /// What the real row draws and takes for `e` at `width`: the shapes, the space used and the widgets' rects; `on` is the «Layout boxes» overlay (`None`: never told, as before the switch existed).
    fn row_layout(e: &super::DemoEvent, width: f32, on: Option<bool>) -> (Vec<egui::epaint::ClippedShape>, egui::Rect, Vec<egui::Rect>) {
        let ctx = crate::icons::test_context();
        let (mut used, mut widgets) = (egui::Rect::NOTHING, vec![]);
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.))), ..Default::default() }, |ui| {
            if let Some(on) = on { crate::layout_boxes::set(&ui.ctx().clone(), on); }
            super::row(ui, e, &super::Pictures::default(), &Default::default(), &mut super::Acts::default(), None, (false, false), false, &[], &[], &tokens);
            used = ui.min_rect();
            widgets = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
        });
        out.textures_delta.clear();
        (out.shapes, used, widgets)
    }

    #[test]
    fn the_layout_boxes_overlay_changes_no_size_and_off_draws_what_it_drew_before() {
        use matrix_engine::history::{MediaKind, Reaction};
        let mut rows = vec![];
        for outgoing in [false, true] {
            let mut text = super::test_media("$t", MediaKind::File, "File", None);
            (text.media, text.text, text.time, text.outgoing) = (None, "hello, a message long enough to wrap on a narrow phone screen and still be one bubble".into(), "12:34".into(), outgoing);
            let mut reacted = text.clone();
            reacted.reactions.push(Reaction { key: "👍".into(), count: 2, mine: true, pending: false, senders: Vec::new() });
            let mut file = super::test_media("$f", MediaKind::File, "File", Some(1 << 20));
            (file.attachment_name, file.outgoing) = (Some("a.pdf".into()), outgoing);
            let mut image = super::test_media("$i", MediaKind::Image, "Image", None);
            image.media.as_mut().unwrap().dims = Some((400, 300));
            image.outgoing = outgoing;
            rows.extend([("text", text), ("text with a reaction", reacted), ("file card", file), ("picture", image)]);
        }
        for (what, e) in &rows {
            for width in [436., 1280.] {
                let (before, used_before, widgets_before) = row_layout(e, width, None);
                let (off, used_off, widgets_off) = row_layout(e, width, Some(false));
                let (on, used_on, widgets_on) = row_layout(e, width, Some(true));
                let at = format!("{what} (outgoing={}), {width} pt", e.outgoing);
                // Off: the same shapes, space and widgets as when nothing set the flag.
                assert_eq!((&before, used_before, &widgets_before), (&off, used_off, &widgets_off), "{at}: off differs from before");
                // On: the same space and widgets; the shapes are the same ones with the outlines painted after them.
                assert_eq!((used_off, &widgets_off), (used_on, &widgets_on), "{at}: the overlay moved something");
                assert!(on.len() > off.len() && on[..off.len()] == off[..], "{at}: the overlay must only add shapes on top ({} vs {})", on.len(), off.len());
            }
        }
    }

    #[test]
    fn the_event_id_never_shows_in_a_bubble() {
        let t = row_text();
        assert!(t.contains("hello") && !t.contains("$id1"), "{t}");
    }

    #[test]
    fn the_timeline_file_card_icons_reach_the_same_handlers_as_before() {
        use matrix_desktop::auto_download::{Kind, Limit, Network};
        let id = || matrix_domain::EventId::new("$f");
        let (acts, save, _) = file_row(|_, _| {}, i18n::t("Open"));
        assert_eq!((acts.open_file, save, acts.reveal_file, acts.fetch, acts.cancel_transfer), (Some((id(), "a.pdf".into())), false, None, None, false));
        let (acts, save, _) = file_row(|_, _| {}, i18n::t("Save"));
        assert_eq!((acts.open_file, save, acts.reveal_file, acts.fetch, acts.cancel_transfer), (None, true, None, None, false));
        let saved = |a: &mut super::Acts, _: &mut _| { a.saved.insert(matrix_domain::EventId::new("$f")); };
        let (acts, save, _) = file_row(saved, i18n::t("Show in folder"));
        assert_eq!((acts.open_file, save, acts.reveal_file, acts.fetch, acts.cancel_transfer), (None, false, Some(id()), None, false));
        let (acts, save, _) = file_row(|a, _| a.transfer = Some((matrix_domain::EventId::new("$f"), 10, Some(100))), i18n::t("Cancel"));
        assert_eq!((acts.open_file, save, acts.reveal_file, acts.fetch, acts.cancel_transfer), (None, false, None, None, true));
        let held = |a: &mut super::Acts, e: &mut _| {
            let e: &mut super::DemoEvent = e;
            e.attachment_size = Some(8 << 20);
            let mut view = super::AutoView { net: Network::Wifi, ..Default::default() };
            view.policy.set(Kind::File, Network::Wifi, Limit::Mb5);
            a.auto = Some(view);
        };
        let (acts, save, _) = file_row(held, &matrix_engine::history::human_size(8 << 20));
        assert_eq!((acts.open_file, save, acts.reveal_file, acts.fetch, acts.cancel_transfer), (None, false, None, Some((id(), Kind::File)), false));
    }

    #[test]
    fn the_timeline_file_card_icons_show_the_current_strings_as_tooltips() {
        for label in [i18n::t("Open"), i18n::t("Save")] {
            assert_eq!(file_row(|_, _| {}, label).2, [label]);
        }
    }

    #[test]
    fn in_arabic_the_file_card_icons_stay_inside_the_card_and_the_window_and_can_be_pressed() {
        use matrix_engine::history::MediaKind::File;
        // The language is process-wide and the other tests read it: this one runs in a process of its own.
        if std::env::var_os("GNOBBI_ARABIC_CHILD").is_none() {
            let me = std::env::current_exe().unwrap();
            let out = std::process::Command::new(me).env("GNOBBI_ARABIC_CHILD", "1").args(["--exact", "timeline::tests::in_arabic_the_file_card_icons_stay_inside_the_card_and_the_window_and_can_be_pressed", "--test-threads=1"]).output().unwrap();
            assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            return;
        }
        matrix_desktop::i18n::apply(matrix_desktop::i18n::Preference::Fixed("ar"), None);
        let (name, tokens) = ("Relazione annuale con un nome davvero molto lungo che non sta nella card.pdf", matrix_desktop::Theme::Dark.tokens());
        let labels = [i18n::t("Open"), i18n::t("Save"), i18n::t("Show in folder")];
        // Every icon sits to the far side of the name (left of it, reading right to left), inside `bounds`, and none covers another.
        let check = |what: &str, nodes: &[(bool, String, egui::Rect)], bounds: egui::Rect| {
            let name = nodes.iter().find(|n| n.1.contains("Relazione")).expect("the name").2;
            let mut icons: Vec<_> = nodes.iter().filter(|n| n.0).collect();
            icons.sort_by(|a, b| b.2.right().total_cmp(&a.2.right())); // reading order, right to left
            assert_eq!(icons.iter().map(|n| n.1.as_str()).collect::<Vec<_>>(), labels, "{what}");
            for (i, (_, label, r)) in icons.iter().enumerate() {
                assert!(bounds.contains_rect(*r), "{what}: «{label}» {r:?} is outside {bounds:?}");
                assert!(r.right() <= name.left() + 0.5, "{what}: «{label}» {r:?} is not at the end of the name {name:?}");
                assert!(icons[i + 1..].iter().all(|o| !r.shrink(0.5).intersects(o.2)), "{what}: «{label}» covers another icon");
            }
        };
        let (mut card, mut inside) = (egui::Rect::NOTHING, egui::Rect::NOTHING);
        let nodes = crate::media_cards::probe::bounds(egui::vec2(260., 200.), |ui| {
            card = ui.with_layout(crate::dir::col(), |ui| { crate::media_cards::file_card(ui, Some(5 << 20), name, None, None, true, &tokens); ui.min_rect() }).inner;
            inside = ui.max_rect();
        });
        check("card, 260 pt", &nodes, card.intersect(inside));
        for (width, outgoing) in [(436., false), (436., true), (1280., false), (1280., true)] {
            let draw = |acts: &mut super::Acts, save: &mut bool, ui: &mut egui::Ui| {
                let mut e = super::test_media("$f", File, "File", Some(1 << 20));
                (e.attachment_name, e.outgoing) = (Some(name.into()), outgoing);
                acts.saved.insert(matrix_domain::EventId::new("$f"));
                let (pictures, avatars) = (super::Pictures::default(), Default::default());
                ui.with_layout(crate::dir::col(), |ui| { *save |= super::row(ui, &e, &pictures, &avatars, acts, None, (false, false), false, &[], &[], &tokens).1; });
            };
            let what = format!("row, {width} pt, outgoing={outgoing}");
            let nodes = crate::media_cards::probe::bounds(egui::vec2(width, 300.), |ui| draw(&mut super::Acts::default(), &mut false, ui));
            check(&what, &nodes, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 300.)));
            for (label, index) in labels.into_iter().zip(0..) {
                let (mut acts, mut save) = (super::Acts::default(), false);
                crate::media_cards::probe::press(egui::vec2(width, 300.), Some(label), |ui| draw(&mut acts, &mut save, ui));
                assert_eq!([acts.open_file.is_some(), save, acts.reveal_file.is_some()], [index == 0, index == 1, index == 2], "{what}: pressing «{label}»");
            }
        }
    }

    #[test]
    fn unknown_photo_has_accessible_manual_download() {
        use matrix_desktop::auto_download::Kind;
        let e = super::test_media("$p", matrix_engine::history::MediaKind::Image, "Image", None);
        for width in [436., 1280.] {
            let mut acts = super::Acts::default();
            acts.auto = Some(super::AutoView::default());
            let draw = |acts: &mut super::Acts, ui: &mut egui::Ui| {
                super::row(ui, &e, &Default::default(), &Default::default(), acts, None, (false, false), false, &[], &[], &matrix_desktop::DARK);
            };
            let nodes = crate::media_cards::probe::bounds(egui::vec2(width, 600.), |ui| draw(&mut acts, ui));
            assert!(nodes.iter().any(|(button, name, r)| *button && name == i18n::t("Download") && r.width() >= 40. && r.height() >= 40.), "{width}: {nodes:?}");
            crate::media_cards::probe::press(egui::vec2(width, 600.), Some(i18n::t("Download")), |ui| draw(&mut acts, ui));
            assert_eq!(acts.fetch, Some((matrix_domain::EventId::new("$p"), Kind::Photo)));
        }
    }

    #[test]
    fn waiting_tiles_hold_a_centred_icon_and_no_text() {
        use matrix_engine::history::MediaKind::{Image, Video};
        for (kind, glyph) in [(Image, crate::icons::Icon::Image), (Video, crate::icons::Icon::Play)] {
            for width in [436., 1280.] {
                let ctx = crate::icons::test_context();
                let mut e = super::test_media("$p", kind, if kind == Video { "Video" } else { "Image" }, None);
                e.media.as_mut().unwrap().dims = Some((400, 300));
                let (mut tile, mut icon, mut text) = (egui::Rect::NOTHING, None, String::new());
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    super::row(ui, &e, &super::Pictures::default(), &Default::default(), &mut super::Acts::default(), None, (false, false), false, &[], &[], &matrix_desktop::DARK);
                });
                for s in &out.shapes {
                    match &s.shape {
                        egui::Shape::Rect(r) if r.rect.width() >= 30. && r.rect.height() >= 30. && r.corner_radius == egui::CornerRadius::same(8) => tile = r.rect,
                        egui::Shape::Text(t) if t.galley.text() == glyph.ch().to_string() => icon = Some(t.pos + t.galley.size() / 2.),
                        egui::Shape::Text(t) => text += t.galley.text(),
                        _ => {}
                    }
                }
                out.textures_delta.clear();
                let c = icon.unwrap_or_else(|| panic!("{kind:?} at {width}: no icon"));
                assert!((c - tile.center()).length() < 1., "{kind:?} at {width}: icon {c:?} not centred in {tile:?}");
                assert!(!text.contains("Image") && !text.contains("Video"), "{kind:?} at {width}: text {text:?}");
                let (buttons, _) = crate::media_cards::probe::press(egui::vec2(width, 600.), None, |ui| {
                    super::row(ui, &e, &super::Pictures::default(), &Default::default(), &mut super::Acts::default(), None, (false, false), false, &[], &[], &matrix_desktop::DARK);
                });
                let name = i18n::t(if kind == Video { "Video" } else { "Image" });
                assert!(buttons.iter().any(|b| *b == name), "{kind:?} at {width}: no accessible «{name}» in {buttons:?}");
            }
        }
    }

    /// Real row, many bubble shapes: the waiting tile's icon is centred and inside it, no word is written, the tile is named.
    #[test]
    fn waiting_tile_icon_holds_on_extreme_and_tiny_shapes() {
        use matrix_engine::history::MediaKind::{Image, Video};
        let shapes = [(400, 300), (4000, 100), (100, 4000), (1, 1), (40, 10), (10, 40), (5000, 5000)];
        for (kind, glyph) in [(Image, crate::icons::Icon::Image), (Video, crate::icons::Icon::Play)] {
            for width in [120., 436., 1280.] {
                for dims in shapes.map(Some).into_iter().chain([None]) {
                    // Without size or preview an image keeps its plain label (no tile); a video always gets a tile.
                    if dims.is_none() && kind == Image { continue; }
                    let what = format!("{kind:?} {dims:?} at {width}");
                    let ctx = crate::icons::test_context();
                    let mut e = super::test_media("$p", kind, if kind == Video { "Video" } else { "Image" }, None);
                    e.media.as_mut().unwrap().dims = dims;
                    let draw = |ui: &mut egui::Ui| { super::row(ui, &e, &super::Pictures::default(), &Default::default(), &mut super::Acts::default(), None, (false, false), false, &[], &[], &matrix_desktop::DARK); };
                    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.))), ..Default::default() };
                    let mut out = ctx.run_ui(input, |ui| draw(ui));
                    out.textures_delta.clear();
                    let (mut tile, mut icon, mut text) = (egui::Rect::NOTHING, None, String::new());
                    for s in &out.shapes {
                        match &s.shape {
                            egui::Shape::Rect(r) if r.corner_radius == egui::CornerRadius::same(8) && r.rect.area() > tile.area().max(0.) => tile = r.rect,
                            egui::Shape::Text(t) if t.galley.text() == glyph.ch().to_string() => icon = Some(egui::Rect::from_center_size(t.pos + t.galley.size() / 2., t.galley.size())),
                            egui::Shape::Text(t) => text += t.galley.text(),
                            _ => {}
                        }
                    }
                    let icon = icon.unwrap_or_else(|| panic!("{what}: no icon"));
                    assert!((icon.center() - tile.center()).length() < 1., "{what}: icon {icon:?} not centred in {tile:?}");
                    assert!(tile.expand(1.).contains_rect(icon) || icon.width() > tile.width().min(tile.height()), "{what}: icon {icon:?} outside {tile:?}");
                    assert!(!text.contains("Image") && !text.contains("Video"), "{what}: text {text:?}");
                    let (buttons, _) = crate::media_cards::probe::press(egui::vec2(width, 600.), None, |ui| draw(ui));
                    let name = i18n::t(if kind == Video { "Video" } else { "Image" });
                    assert!(buttons.iter().any(|b| *b == name), "{what}: no accessible «{name}» in {buttons:?}");
                }
            }
        }
    }

    /// The bubble draws the translation with its line, a tap asks for the original, and the event keeps its words.
    #[cfg(feature = "mt-local")]
    #[test]
    fn a_translated_bubble_shows_the_translation_and_a_tap_brings_the_original_back() {
        use crate::{msg_translate::Run, speech_job::{Order, TranslationUpdate}};
        for (touch, width) in [(false, 1280.), (true, 436.)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let mut e = super::test_media("$t:x", matrix_engine::history::MediaKind::File, "File", None);
            (e.media, e.text, e.outgoing) = (None, "see you tomorrow at the office".into(), false);
            let mut run = Run::default();
            run.configure(&matrix_desktop::Preferences { translate_rooms: [e.id.scope.room_id.as_str().to_owned()].into(), ..Default::default() }, Some("it"));
            let ctx = crate::icons::test_context();
            ctx.enable_accesskit();
            // One frame of the row: the texts painted and where the link is.
            let mut frame = |run: &mut Run, events: Vec<egui::Event>| {
                let mut acts = super::Acts { translate: run.frame(), ..Default::default() };
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.))), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| { super::row(ui, &e, &Default::default(), &Default::default(), &mut acts, None, (false, false), false, &[], &[], &matrix_desktop::DARK); });
                out.textures_delta.clear();
                run.take(acts.translate);
                let texts: Vec<String> = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
                let link = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).find_map(|(_, n)| {
                    let b = n.bounds()?;
                    (n.role() == egui::accesskit::Role::Button && n.label() == Some(i18n::t("Show original"))).then(|| egui::pos2((b.x0 + b.x1) as f32 / 2., (b.y0 + b.y1) as f32 / 2.))
                });
                (texts, link)
            };
            for _ in 0..3 { frame(&mut run, vec![]); }
            let job = std::mem::take(&mut run.orders).into_iter().find_map(|o| if let Order::Translate { job, .. } = o { Some(job) } else { None }).expect("asked by the row on screen");
            run.on_update(TranslationUpdate::Done { job, texts: vec![zeroize::Zeroizing::new("ci vediamo domani in ufficio".into())] });
            let (mut texts, mut link) = (Vec::new(), None);
            for _ in 0..3 { (texts, link) = frame(&mut run, vec![]); }
            assert!(texts.iter().any(|t| t == "ci vediamo domani in ufficio") && !texts.contains(&e.text), "{width}: {texts:?}");
            let at = link.unwrap_or_else(|| panic!("{width}: no link in {texts:?}"));
            for pressed in [true, false] {
                frame(&mut run, vec![egui::Event::PointerMoved(at), egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
            (texts, _) = frame(&mut run, vec![]);
            assert!(texts.contains(&e.text) && texts.iter().any(|t| t == i18n::t("Show translation")), "{width}: {texts:?}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// An audio row has one download, beside the player; «Transcribe» sits next to it only where the build can transcribe.
    #[test]
    fn an_audio_row_has_one_download_and_transcribe_only_where_supported() {
        use matrix_engine::history::MediaKind::{Audio, File};
        for (touch, width) in [(false, 1280.), (true, 291.)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            for (kind, voice) in [(Audio, Some(true)), (Audio, Some(false)), (File, None)] {
                let what = format!("{kind:?} voice={voice:?} at {width}");
                let mut e = super::test_media("$a", kind, "Audio", Some(10));
                e.attachment_name = Some("clip.ogg".into());
                e.audio = voice.map(|voice| matrix_engine::history::AudioInfo { duration_ms: Some(4000), size: None, voice, waveform: vec![] });
                let draw = |acts: &mut super::Acts, ui: &mut egui::Ui| { super::row(ui, &e, &Default::default(), &Default::default(), acts, None, (false, false), false, &[], &[], &matrix_desktop::DARK); };
                let nodes = crate::media_cards::probe::bounds(egui::vec2(width, 600.), |ui| draw(&mut Default::default(), ui));
                let named = |name: &str| nodes.iter().filter(|(button, n, _)| *button && n == name).count();
                // On touch a file card has no icon of its own: the card is the control.
                assert_eq!(named(i18n::t("Save")), usize::from(!(touch && kind == File)), "{what}: {nodes:?}");
                #[cfg(feature = "stt-whisper")]
                let supported = voice.is_some() && crate::transcription::support() != matrix_engine::transcribe::Availability::Unsupported;
                #[cfg(not(feature = "stt-whisper"))]
                let supported = false;
                assert_eq!(named(i18n::t("Transcribe")), usize::from(supported), "{what}: {nodes:?}");
                assert!(nodes.iter().all(|(button, _, r)| !*button || r.right() <= width), "{what}: {nodes:?}");
                #[cfg(feature = "stt-whisper")]
                if supported {
                    use crate::transcription::{Press, Row};
                    let text = Row::Result(std::sync::Arc::new(zeroize::Zeroizing::new("ciao".into())), None);
                    for (state, label, want) in [(None, "Transcribe", Some(Press::Start)), (Some(text), "Hide transcription", Some(Press::Hide)), (Some(Row::Queued), "Transcribe", None)] {
                        let mut acts = super::Acts::default();
                        if let Some(state) = state { std::sync::Arc::make_mut(&mut acts.speech.rows).insert(e.id.clone(), state); }
                        let mut pressed = None;
                        let (buttons, _) = crate::media_cards::probe::press(egui::vec2(width, 600.), want.map(|_| i18n::t(label)), |ui| {
                            draw(&mut acts, ui);
                            if let Some((_, press)) = acts.speech.action.take() { pressed = Some(std::mem::discriminant(&press)); }
                        });
                        assert_eq!(pressed, want.map(|p| std::mem::discriminant(&p)), "{what}: «{label}»");
                        if want.is_none() { assert!(!buttons.iter().any(|b| b == i18n::t("Transcribe") || b == i18n::t("Hide transcription")), "{what}: busy {buttons:?}"); }
                    }
                }
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_picture_row_is_not_given_the_file_card_icons() {
        use matrix_engine::history::MediaKind::Image;
        let e = super::test_media("$p", Image, "Image", Some(1 << 20));
        let (pictures, avatars, tokens) = (super::Pictures::default(), Default::default(), matrix_desktop::Theme::Dark.tokens());
        let mut acts = super::Acts::default();
        let (buttons, _) = crate::media_cards::probe::press(egui::vec2(360., 300.), None, |ui| { super::row(ui, &e, &pictures, &avatars, &mut acts, None, (false, false), false, &[], &[], &tokens); });
        for own in [i18n::t("Open"), i18n::t("Save"), i18n::t("Show in folder"), i18n::t("Cancel"), i18n::t("Download")] {
            assert!(!buttons.iter().any(|b| b == own), "a picture has no «{own}» icon: {buttons:?}");
        }
    }

    #[test]
    fn a_right_click_or_a_long_press_on_an_undecryptable_bubble_asks_for_the_menu() {
        let mut e = super::test_media("$utd", matrix_engine::history::MediaKind::File, "", None);
        (e.media, e.utd, e.text) = (None, true, "Cifrato · chiavi non disponibili".into());
        let at = egui::pos2(60., 24.);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
        for press in [false, true] {
            let ctx = crate::icons::test_context();
            let mut opened = None;
            for events in [vec![], vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360., 300.))), events: if press { vec![] } else { events }, ..Default::default() };
                let mut acts = super::Acts::default();
                acts.press = press.then_some(at);
                let mut out = ctx.run_ui(input, |ui| { opened = opened.or(super::row(ui, &e, &Default::default(), &Default::default(), &mut acts, None, (false, false), false, &[], &[], &matrix_desktop::DARK).0); });
                out.textures_delta.clear();
            }
            assert!(opened.is_some(), "long press: {press}");
        }
    }

    #[test]
    fn a_right_click_through_a_popup_does_not_open_the_message_menu() {
        let at = egui::pos2(60., 60.);
        let bubble = egui::Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(150., 100.));
        for (popup, expected) in [(false, true), (true, false)] {
            let ctx = egui::Context::default();
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
            let mut opened = false;
            for events in [vec![], vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 200.))), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    if popup {
                        egui::Area::new(egui::Id::new("popup")).order(egui::Order::Foreground).fixed_pos(egui::pos2(30., 30.)).show(ui.ctx(), |ui| {
                            egui::Frame::popup(ui.style()).show(ui, |ui| ui.allocate_space(egui::vec2(100., 60.)));
                        });
                    }
                    opened |= super::right_click_on(ui, bubble).is_some();
                });
                out.textures_delta.clear();
            }
            assert_eq!(opened, expected, "popup over the bubble: {popup}");
        }
    }

    /// Draws the bubble of a named picture (`loaded`: with its thumbnail, else the waiting tile), then clicks `off` from the disc's centre.
    /// Gives the media's rect, the disc's centre and radius, whether the name was written, whether «save» and the viewer were asked.
    fn picture_bubble(loaded: bool, touch: bool, reacted: bool, off: egui::Vec2) -> (egui::Rect, egui::Pos2, f32, bool, bool, bool) {
        picture_bubble_as(loaded, touch, reacted, off, (400, 300), false, matrix_engine::history::MediaKind::Image, "image.png")
    }

    /// `picture_bubble` with the picture's size, the dark theme (with a time on the row) and the kind and name of the attachment.
    #[allow(clippy::too_many_arguments)]
    fn picture_bubble_as(loaded: bool, touch: bool, reacted: bool, off: egui::Vec2, dims: (u32, u32), dark: bool, kind: matrix_engine::history::MediaKind, name: &str) -> (egui::Rect, egui::Pos2, f32, bool, bool, bool) {
        use egui::{Event, PointerButton::Primary, Shape};
        crate::mobile::FORCE_TOUCH.set(touch);
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut e = super::test_media("$p", kind, "Image", None);
        e.attachment_name = Some(name.into());
        e.media.as_mut().unwrap().dims = Some(dims);
        if dark { e.time = "12:34".into(); }
        if reacted {
            e.reactions.push(matrix_engine::history::Reaction { key: "👍".into(), count: 1, mine: false, pending: false, senders: Vec::new() });
        }
        let mut pictures = super::Pictures::new();
        if loaded {
            pictures.insert(matrix_domain::EventId::new("$p"), ctx.load_texture("p", egui::ColorImage::filled([dims.0 as usize, dims.1 as usize], egui::Color32::GRAY), Default::default()));
        }
        let (mut media, mut disc, mut radius, mut named, mut saved, mut viewer) = (egui::Rect::NOTHING, egui::Pos2::ZERO, 0., false, false, false);
        for step in 0..4 {
            let pos = disc + off;
            let events = match step {
                2 => vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: Primary, pressed: true, modifiers: Default::default() }],
                3 => vec![Event::PointerButton { pos, button: Primary, pressed: false, modifiers: Default::default() }],
                _ => vec![],
            };
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 600.))), events, ..Default::default() };
            let mut acts = super::Acts::default();
            let mut out = ctx.run_ui(input, |ui| {
                saved |= super::row(ui, &e, &pictures, &Default::default(), &mut acts, None, (false, false), false, &[], &[], if dark { &matrix_desktop::DARK } else { &matrix_desktop::LIGHT }).1;
            });
            viewer |= acts.picture.is_some();
            for s in &out.shapes {
                match &s.shape {
                    Shape::Circle(c) if c.radius == 14. => (disc, radius) = (c.center, c.radius),
                    Shape::Rect(r) if r.rect.width() >= 30. && r.rect.height() >= 30. && r.corner_radius == egui::CornerRadius::same(8) => media = r.rect,
                    Shape::Text(t) => named |= t.galley.text().contains(name),
                    _ => {}
                }
            }
            out.textures_delta.clear();
        }
        crate::mobile::FORCE_TOUCH.set(false);
        (media, disc, radius, named, saved, viewer)
    }

    /// A click on the middle of the picture of `e` (400x300, loaded): whether the sticker sheet and the viewer were asked.
    fn tap_middle(e: &matrix_desktop::DemoEvent) -> (bool, bool) {
        use egui::{Event, PointerButton::Primary, Shape};
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut pictures = super::Pictures::new();
        let id = match &e.id.id { matrix_domain::TimelineId::Server(id) => id.clone(), _ => unreachable!() };
        pictures.insert(id, ctx.load_texture("p", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default()));
        let (mut media, mut sheet, mut viewer) = (egui::Rect::NOTHING, false, false);
        for step in 0..4 {
            let pos = media.center();
            let events = match step {
                2 => vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: Primary, pressed: true, modifiers: Default::default() }],
                3 => vec![Event::PointerButton { pos, button: Primary, pressed: false, modifiers: Default::default() }],
                _ => vec![],
            };
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 600.))), events, ..Default::default() };
            let mut acts = super::Acts::default();
            let mut out = ctx.run_ui(input, |ui| { super::row(ui, e, &pictures, &Default::default(), &mut acts, None, (false, false), false, &[], &[], &matrix_desktop::LIGHT); });
            (sheet, viewer) = (sheet | acts.sticker.is_some(), viewer | acts.picture.is_some());
            for s in &out.shapes {
                if let Shape::Rect(r) = &s.shape && r.rect.width() >= 30. && r.rect.height() >= 30. && r.corner_radius == egui::CornerRadius::same(8) { media = r.rect; }
            }
            out.textures_delta.clear();
        }
        (sheet, viewer)
    }

    #[test]
    fn a_tap_on_a_sticker_opens_its_sheet_and_on_a_picture_the_viewer() {
        use matrix_engine::history::MediaKind;
        let mut sticker = super::test_media("$s", MediaKind::Image, "Sticker", None);
        sticker.media.as_mut().unwrap().dims = Some((400, 300));
        sticker.media.as_mut().unwrap().sticker = Some(matrix_engine::stickers::Sticker { shortcode: "gatto".into(), body: "gatto".into(), url: "mxc://t/gatto".into(), mimetype: Some("image/gif".into()), width: Some(400), height: Some(300), size: None });
        sticker.media.as_mut().unwrap().animated = true;
        assert_eq!(tap_middle(&sticker), (true, false), "a sticker opens the sheet, not the viewer");
        let mut picture = super::test_media("$p", MediaKind::Image, "Image", None);
        picture.media.as_mut().unwrap().dims = Some((400, 300));
        picture.media.as_mut().unwrap().animated = true; // a GIF sent as a picture
        assert_eq!(tap_middle(&picture), (false, true), "a picture opens the viewer, as before");
    }

    #[test]
    fn a_picture_carries_only_the_save_disc_in_its_bottom_right_corner() {
        for (loaded, touch) in [(false, false), (true, false), (true, true)] {
            let (media, disc, radius, named, saved, viewer) = picture_bubble(loaded, touch, false, egui::Vec2::ZERO);
            let what = format!("loaded {loaded}, touch {touch}: media {media:?}, disc {disc:?}");
            assert!(!named, "the file name is not written; {what}");
            assert!(radius > 0. && media.is_positive(), "{what}");
            assert!(media.contains_rect(egui::Rect::from_center_size(disc, egui::Vec2::splat(2. * radius))), "inside the picture; {what}");
            assert_eq!((media.right() - disc.x - radius, media.bottom() - disc.y - radius), (8., 8.), "8 from the right and bottom edges; {what}");
            assert!(saved && !viewer, "a click on the disc saves and does not open the viewer; {what}");
        }
        // The finger's target is 44 pt around the 28 pt disc; the mouse's is the disc.
        let near = egui::vec2(-20., -20.);
        assert!(picture_bubble(true, true, false, near).4);
        let (.., saved, viewer) = picture_bubble(true, false, false, near);
        assert!(!saved && viewer, "beside the disc the mouse opens the picture");
        // Reaction pills sit on the bottom edge: the disc moves up, clear of them.
        let (media, disc, radius, ..) = picture_bubble(true, false, true, egui::Vec2::ZERO);
        assert_eq!(media.bottom() - disc.y - radius, 8. + crate::reactions::pill_h() / 2.);
    }

    /// Mouse or finger on the disc's centre in the dark theme: it saves, including when moved below the picture.
    fn small_picture_saves(touch: bool, reacted: bool, dims: (u32, u32), overlays: bool) {
        let (media, disc, radius, named, saved, viewer) = picture_bubble_as(true, touch, reacted, egui::Vec2::ZERO, dims, true, matrix_engine::history::MediaKind::Image, "image.png");
        let what = format!("touch {touch}, reacted {reacted}, dims {dims:?}: media {media:?}, disc {disc:?}");
        assert!(radius > 0. && media.is_positive() && !named, "{what}");
        if overlays {
            assert!(media.contains_rect(egui::Rect::from_center_size(disc, egui::Vec2::splat(2. * radius))), "inside the picture; {what}");
        } else {
            assert!(disc.y - radius >= media.bottom(), "below the picture; {what}");
        }
        assert!(saved && !viewer, "a click on the disc saves (saved {saved}, viewer {viewer}); {what}");
    }

    #[test]
    fn the_save_disc_remains_clickable_on_small_pictures_with_a_time_in_the_dark_theme() {
        for (touch, reacted, dims, overlays) in [
            (false, false, (48, 36), true), (true, false, (48, 36), false),
            (false, true, (96, 72), true), (false, true, (64, 48), true),
        ] {
            small_picture_saves(touch, reacted, dims, overlays);
        }
    }

    /// Found by QA: on a 36 pt tall picture the reaction pills cover the disc's centre and swallow the click (nothing saves, nothing opens).
    #[test]
    fn the_save_disc_works_on_a_tiny_picture_with_reactions() {
        small_picture_saves(false, true, (48, 36), true);
        small_picture_saves(true, true, (48, 36), true);
    }

    #[test]
    fn a_file_that_is_not_a_picture_keeps_the_chip_with_its_name_and_no_disc() {
        let (.., radius, named, _, _) = picture_bubble_as(false, false, false, egui::Vec2::ZERO, (400, 300), true, matrix_engine::history::MediaKind::File, "report.pdf");
        assert!(named && radius == 0., "name written: {named}, disc radius {radius}");
    }

    /// Rows drawn with a caption: the file name is not written, the row is not taller with a reaction, the pill is inside it under the media.
    #[test]
    fn a_captioned_picture_or_video_writes_no_file_name_and_keeps_its_pill_in_the_bubble() {
        use egui::Shape;
        use matrix_engine::history::MediaKind::{Image, Video};
        let draw = |kind, reacted: bool| {
            let ctx = crate::icons::test_context();
            crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
            let mut e = super::test_media("$p", kind, "Image", None);
            e.attachment_name = Some("clip.bin".into());
            e.text = "caption".into();
            e.media.as_mut().unwrap().dims = Some((400, 300));
            if reacted {
                e.reactions.push(matrix_engine::history::Reaction { key: "👍".into(), count: 1, mine: false, pending: false, senders: Vec::new() });
            }
            let mut pictures = super::Pictures::new();
            pictures.insert(matrix_domain::EventId::new("$p"), ctx.load_texture("p", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default()));
            let (mut media, mut bubble, mut pill, mut named) = (egui::Rect::NOTHING, egui::Rect::NOTHING, None, false);
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 600.))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    super::row(ui, &e, &pictures, &Default::default(), &mut super::Acts::default(), None, (false, false), false, &[], &[], &matrix_desktop::LIGHT);
                    bubble = ui.min_rect(); // the row's rect: it ends where the bubble does, give or take the foot's spacing
                });
                (pill, named) = (None, false);
                for s in &out.shapes {
                    match &s.shape {
                        Shape::Rect(r) if r.rect.width() >= 30. && r.rect.height() >= 30. && r.corner_radius == egui::CornerRadius::same(8) => media = r.rect,
                        Shape::Rect(r) if (r.rect.height() - crate::reactions::pill_h()).abs() < 0.5 && r.rect.width() < 200. => pill = Some(r.rect),
                        Shape::Text(t) => named |= t.galley.text().contains("clip.bin"),
                        _ => {}
                    }
                }
                out.textures_delta.clear();
            }
            (media, bubble, pill, named)
        };
        for kind in [Image, Video] {
            let (media, plain, _, named) = draw(kind, false);
            let (media_r, bubble, pill, named_r) = draw(kind, true);
            let what = format!("{kind:?}: media {media_r:?}, bubble {bubble:?}, plain {plain:?}, pill {pill:?}");
            assert!(!named && !named_r, "the file name is not written; {what}");
            assert!(media.is_positive() && plain.bottom() > media.bottom(), "{what}");
            assert!(bubble.height() <= plain.height(), "a pill on the last line does not grow the bubble; {what}");
            assert!(plain.bottom() - media.bottom() < 40., "one line of caption under the media, no button row; {what}");
            let pill = pill.expect(&what);
            assert!(pill.top() > media_r.bottom() && pill.bottom() <= bubble.bottom(), "pill under the media, inside the bubble; {what}");
        }
    }

    #[test]
    fn a_click_on_a_sender_opens_that_member_with_the_hand() {
        let (ctx, at, mut acts) = (egui::Context::default(), egui::pos2(10., 10.), super::Acts::default());
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut cursor = egui::CursorIcon::Default;
        for events in [vec![egui::Event::PointerMoved(at)], vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(200., 100.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let (_, resp) = ui.allocate_exact_size(egui::vec2(50., 50.), egui::Sense::click());
                super::sender_link(resp, "@bob:example.org", None, &mut acts);
            });
            out.textures_delta.clear();
            cursor = out.platform_output.cursor_icon;
        }
        assert_eq!(acts.profile.as_deref(), Some("@bob:example.org"));
        assert_eq!(cursor, egui::CursorIcon::PointingHand);
        // The room info panel stays closed and the card is the only side panel.
        let (chat, info) = crate::session::open_from_chat(None, false);
        assert!(!info);
        assert_eq!(crate::side_on_top(info || chat.is_some(), true, false, false), Some(crate::Side::Member));
    }

    #[test]
    fn a_change_of_reactions_moves_the_cached_height_by_the_difference() {
        let (mut stored, id) = (std::collections::HashMap::new(), matrix_domain::EventId::new("$a"));
        // Pills appear under a row measured without them, grow to a second line, stay, then all go.
        assert_eq!(super::pill_shift(&mut stored, &id, 28., 100.), 128.);
        assert_eq!(super::pill_shift(&mut stored, &id, 28., 128.), 128., "unchanged: the measured height stands");
        assert_eq!(super::pill_shift(&mut stored, &id, 56., 128.), 156.);
        assert_eq!(super::pill_shift(&mut stored, &id, 0., 156.), 100.);
        assert!(stored.is_empty());
    }

    #[test]
    fn follows_only_new_rows_at_the_bottom() {
        assert!(super::follows_bottom(true, true, 0, false));
        assert!(!super::follows_bottom(false, true, 0, false));
        assert!(!super::follows_bottom(true, true, 5, false));
        assert!(!super::follows_bottom(true, true, 0, true));
        assert!(!super::follows_bottom(true, false, 0, false));
    }

    #[test]
    fn prepended_page_shifts_measured_heights() {
        let (mut rows, mut first) = (vec![10., 20.], None);
        assert_eq!(super::shift_for_prepend(&mut rows, &mut first, &[&3, &4], 0), 0);
        assert_eq!((rows.clone(), first), (vec![10., 20.], Some(3)));
        let mut first = Some(3);
        assert_eq!(super::shift_for_prepend(&mut rows, &mut first, &[&1, &2, &3, &4], 0), 2);
        assert_eq!((rows, first), (vec![56., 56., 10., 20.], Some(1)));
        // A thread: the root (30) stays first, the older replies land between it and the ones already measured.
        let (mut rows, mut first) = (vec![30., 10., 20.], Some(3));
        assert_eq!(super::shift_for_prepend(&mut rows, &mut first, &[&1, &2, &3, &4], 1), 2);
        assert_eq!((rows, first), (vec![30., 56., 56., 10., 20.], Some(1)));
    }

    #[test]
    fn ambiguous_sender_label_splits_into_name_and_id() {
        assert_eq!(super::split_id("Marco (@meska:example.org)", "@meska:example.org"), ("Marco", true));
        assert_eq!(super::split_id("Marco (ufficio)", "@meska:example.org"), ("Marco (ufficio)", false));
        assert_eq!(super::split_id("@meska:example.org", "@meska:example.org"), ("@meska:example.org", false));
        assert_eq!(super::split_id("Marco ()", ""), ("Marco ()", false));
    }

    #[test]
    fn links_preserve_surrounding_text_and_reject_unsafe_urls() {
        let parts = super::link_parts("Ciao https://example.org/a e javascript:alert(1)");
        assert_eq!(parts.iter().map(|(s, _)| *s).collect::<String>(), "Ciao https://example.org/a e javascript:alert(1)");
        assert_eq!(parts.iter().filter(|(_, url)| url.is_some()).count(), 1);
        assert_eq!(parts.iter().find_map(|(_, url)| url.as_ref()).unwrap().as_str(), "https://example.org/a");
    }
}

pub type Pictures = std::collections::HashMap<matrix_domain::EventId, egui::TextureHandle>;
pub use crate::avatar::Avatars;

/// Makes `resp` (a sender's name, picture or mention pill) open that member's card: hand cursor, screen-reader label, click.
fn sender_link(resp: egui::Response, user: &str, name: Option<&str>, acts: &mut Acts) -> egui::Response {
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.unwrap_or_else(|| i18n::t("Open profile"))));
    let resp = crate::metrics::clickable(resp);
    if resp.clicked() { acts.profile = Some(user.to_owned()); }
    resp
}

const PILL_AVATAR: f32 = 20.;

/// A pill: a member opens their card; a link pill follows its link (DM, card or room).
fn pill_link(resp: egui::Response, id: &str, link: Option<&str>, acts: &mut Acts) {
    let Some(url) = link else {
        sender_link(resp, id, None, acts);
        return;
    };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, id));
    if crate::metrics::clickable(resp).clicked() { acts.open_link = matrix_desktop::SafeWebUrl::parse(url); }
}

/// Round avatar of `size` (see `crate::avatar::paint`).
fn avatar(ui: &mut egui::Ui, size: f32, pic: &crate::avatar::Avatar, initials: &str, font: f32, t: &DesignTokens) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    paint_avatar(ui, rect, pic, initials, font, t);
    resp
}

fn paint_avatar(ui: &egui::Ui, rect: egui::Rect, pic: &crate::avatar::Avatar, initials: &str, font: f32, t: &DesignTokens) {
    crate::avatar::paint(ui, rect.center(), rect.width(), rgb(matrix_desktop::AVATAR_FALLBACK), pic, initials, font, rgb(t.avatar_text));
}

/// Gap between groups / inside one, bubble padding, width.
const GAP: f32 = 8.;
/// Band above the oldest row, always there (no jump when it fills): the «loading older messages» line is drawn in it.
const TOP: f32 = crate::loading::LINE_H + 2.;
const TIGHT: f32 = 2.;
/// The longer side of a sticker.
const STICKER: f32 = 192.;
const PAD_X: f32 = 12.;
const PAD_Y: f32 = 7.;
const PAD_PIC: f32 = 8.;
/// Bubble corners: full, and where two bubbles of a group touch.
const ROUND: u8 = 14;
const JOINED: u8 = 4;
/// Time (and read circles) at the bottom right of the bubble: text size, row height, space kept from the text on the same line.
const STAMP: f32 = 11.;
const FOOT_H: f32 = 15.;
const FOOT_GAP: f32 = 10.;
/// Messages of one sender closer than this form a group.
const GROUP_GAP_MS: u64 = 10 * 60_000;

/// What grouping needs from a row: sender (`None` = own message), time, whether it is drawn as a bubble.
type GroupKey<'a> = (Option<&'a str>, u64, bool);

fn group_key(e: &DemoEvent) -> GroupKey<'_> {
    ((!e.outgoing).then(|| e.sender.as_ref().map_or("", |s| s.id.as_str())), e.timestamp_ms, !e.status && !e.redacted)
}

/// Whether a bubble is glued to the one above: same known sender, close in time, same day; status and deleted rows (no bubble) break a group.
fn joined(above: GroupKey, below: GroupKey, new_day: impl FnOnce() -> bool) -> bool {
    above.2 && below.2 && above.0 == below.0 && below.0 != Some("") && below.1.saturating_sub(above.1) <= GROUP_GAP_MS && !new_day()
}
const MAX_BUBBLE: f32 = 720.;
/// The widest a picture's bubble gets, whatever the column.
pub(crate) const PIC_COLUMN: f32 = 320.;
const BODY: f32 = 14.;
/// Line height of the message text.
const LINE_H: f32 = 20.;
const GUESS: f32 = 56.;

/// Measured row heights for the open room.
#[derive(Default)]
pub struct Heights {
    rows: Vec<f32>,
    /// Space below each row and where each row starts (one more entry: the end), as laid out this frame; buffers kept to avoid an allocation per frame.
    gaps: Vec<f32>,
    slots: Vec<f32>,
    tops: Vec<f32>,
    /// Id of the first row `rows` was measured for: a page prepended on top shifts every index.
    first: Option<matrix_domain::ScopedTimelineId>,
    /// The newest message is in (or near) view: what lets a read receipt go out.
    pub at_bottom: bool,
    /// Distance from the end at the last frame without a menu, and whether it changed while one was open (something arrived or resized under it).
    end_gap: f32,
    menu_changed: bool,
    /// A glue to the end is still travelling (a batch of rows taller than the slack arrived): keep following until the end is reached or the reader takes over.
    gluing: bool,
    /// The list's id at the last frame: the only one whose page keys count as the reader taking over.
    pub area: Option<egui::Id>,
    /// A freshly opened room stays unpainted until its rows are measured and the bottom anchor holds: no guessed-height frames on screen.
    ready: bool,
    passes: u8,
    /// Where the reader was (first visible row + px into it; None = at bottom): set every frame once the room is laid out.
    pos: Option<(matrix_domain::EventId, f32)>,
    /// Position to open the room at; stays pending (pane hidden, older pages loading) until its row is loaded; the session drops it when the row cannot come (then the room opens at the bottom).
    pub restore: Option<(matrix_domain::EventId, f32)>,
    /// History results applied and start time while `restore` waits for its row: bound of the wait.
    pub restore_wait: (u8, Option<std::time::Instant>),
    /// The round button was pressed (or a sticker was sent): scroll until the bottom is reached.
    pub go_bottom: bool,
    /// The reader's own movement is still going on (see `Acts::scrolled`).
    by_hand: bool,
    /// The rows are not the live end of the room (set by the caller before drawing): the list never follows its end, and the
    /// round button is always there; pressing it sets `to_live`.
    pub detached: bool,
    pub to_live: bool,
    /// Rows at the last frame: more rows at the bottom means a new message.
    len: usize,
    /// Scroll offset at the end of the last frame: where the list is held while a message menu is open.
    offset: f32,
    /// `restore` is the first unread row: it opens a quarter of the viewport below the top, with some context above.
    pub restore_unread: bool,
    /// The row the «new messages» line stands above (kept until the room is left).
    pub divider: Option<matrix_domain::EventId>,
    /// Height of the reaction pills each row was last laid out with: a row out of view is not measured again, so a change moves its cached height by the difference.
    pills: std::collections::HashMap<matrix_domain::EventId, f32>,
    /// Rows whose bottom edge is in view this frame, as (index, event id): what the read marker may follow.
    pub visible: Vec<(usize, matrix_domain::EventId)>,
    /// Rows that touch the viewport this frame, the members of a drawn album included: the only ones the auto download fetches for.
    pub on_screen: Vec<matrix_domain::EventId>,
    /// Unread rows are in view and their receipt is pending: keep drawing until it goes out.
    pub watching: bool,
    /// Where the history request stands (set by the caller before drawing), and since when the pane / the older page has been loading.
    pub fetch: crate::loading::Fetch,
    /// Older-page request in flight: a new one restarts the «slow» timer.
    pub request: u32,
    opening: crate::loading::Clock,
    paging: crate::loading::Clock,
    /// «Retry» was pressed on a failed load.
    pub retry: bool,
    /// A jump landed on this row: it is held at the middle of the view while the rows around it are measured (they were guessed), until the heights stop changing or the reader scrolls (an older page arriving does not release it). (id, frames laid out, still frames)
    pin: Option<(matrix_domain::EventId, u8, u8)>,
    /// The last frame's anchor row and the height of its date and «New messages» lines.
    lead: Option<(matrix_domain::EventId, f32)>,
}

impl Heights {
    /// Starts the list over with `first` (the first unread) a quarter down, under the «New messages» line.
    pub fn open_at(&mut self, first: matrix_domain::EventId) {
        *self = Self { restore: Some((first.clone(), 0.)), restore_unread: true, divider: Some(first), ..Default::default() };
    }
}

impl Heights {
    /// The reader's position, only when the room is laid out (a half-opened room must not overwrite the saved one).
    pub fn position(&self) -> Option<Option<(matrix_domain::EventId, f32)>> {
        self.ready.then(|| self.pos.clone())
    }
}

/// Reading position per room, kept in `scroll_pos.json` of the account's profile folder: the first visible event id and px offset into it, or at-bottom. Only event ids are stored.
#[derive(Default)]
pub struct ScrollMemory(std::collections::BTreeMap<String, Option<(String, f32)>>);

impl ScrollMemory {
    pub fn from_json(text: &str) -> Self {
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str(text) else { return Self::default() };
        let pos = |v: &serde_json::Value| {
            if v["at_bottom"].as_bool().unwrap_or(true) { return Some(None); }
            Some(Some((v["event"].as_str()?.to_owned(), v["offset"].as_f64()? as f32)))
        };
        Self(map.iter().filter_map(|(room, v)| Some((room.clone(), pos(v)?))).collect())
    }

    pub fn to_json(&self) -> String {
        let map: serde_json::Map<_, _> = self.0.iter().map(|(room, p)| (room.clone(), match p {
            Some((event, offset)) => serde_json::json!({ "event": event, "offset": offset, "at_bottom": false }),
            None => serde_json::json!({ "at_bottom": true }),
        })).collect();
        serde_json::Value::Object(map).to_string()
    }

    pub fn get(&self, room: &str) -> Option<(matrix_domain::EventId, f32)> {
        self.0.get(room)?.as_ref().map(|(e, o)| (matrix_domain::EventId::new(e.as_str()), *o))
    }

    /// True when the stored position changed (so the file needs writing).
    pub fn set(&mut self, room: &str, pos: Option<(matrix_domain::EventId, f32)>) -> bool {
        let new = pos.map(|(e, o)| (e.as_str().to_owned(), o.round()));
        let changed = self.0.get(room) != Some(&new);
        if changed { self.0.insert(room.to_owned(), new); }
        changed
    }
}

/// New rows at the bottom while the reader is at the bottom (not an older page, not opening): keep the end in view.
fn follows_bottom(at_bottom: bool, grew: bool, prepended: usize, opening: bool) -> bool {
    at_bottom && grew && prepended == 0 && !opening
}

/// Opening pass is over: nothing moved and we sit at the bottom, or too many passes (a long room never reaches bottom within tolerance).
fn open_done(changed: bool, at_bottom: bool, passes: u8) -> bool {
    (!changed && at_bottom) || passes >= 8
}

/// True when the message was right-clicked (or long-pressed).
const READER_SIZE: f32 = 15.;
const READER_GAP: f32 = 2.;
const READER_MAX: usize = 5;

/// Width of the circles (plus the «+N» label when over the maximum) so the bubble shrink-wraps around them.
fn readers_width(n: usize) -> f32 {
    let shown = n.min(READER_MAX);
    if n == 0 { 0. } else { 6. + shown as f32 * (READER_SIZE + READER_GAP) + if n > READER_MAX { 16. } else { 0. } }
}

/// Small round avatars of the people whose newest read message is this one; the pointer over them lists who and when.
/// The picture of a sticker row: the message's own, else the one fetched by url for the tab.
fn sticker_picture<'a>(e: &DemoEvent, pictures: &'a Pictures, avatars: &'a Avatars) -> Option<&'a egui::TextureHandle> {
    let own = match &e.id.id { matrix_domain::TimelineId::Server(id) => pictures.get(id), _ => None };
    own.or_else(|| match avatars.get(&e.media.as_ref()?.sticker.as_ref()?.url)? { crate::avatar::Avatar::Ready(tex) => Some(tex), _ => None })
}

/// A picture or video without its thumbnail is drawn as a tile of its shape; a photo nothing is known about, as its label.
fn tiled(e: &DemoEvent, id: &matrix_domain::EventId, ctx: &egui::Context, acts: &Acts) -> bool {
    use matrix_engine::history::MediaKind;
    e.media.as_ref().is_some_and(|m| matches!(m.kind, MediaKind::Image | MediaKind::Video) && (m.dims.is_some() || m.kind == MediaKind::Video || crate::media_cards::is_failed(ctx, id.as_str()) || acts.auto.as_ref().is_some_and(|a| a.button(e).is_some())))
}

/// Sized by the declared size when there is one: the tab's picture is a thumbnail and must not look smaller than the message's.
fn sticker_size(media: &matrix_engine::history::Media, tex: &egui::TextureHandle, avail: f32) -> Vec2 {
    let declared = media.sticker.as_ref().and_then(|s| Some(Vec2::new(s.width? as f32, s.height? as f32))).filter(|s| s.x > 0. && s.y > 0.);
    crate::media_cards::single_size(None, declared.or_else(|| Some(tex.size_vec2())), avail, Vec2::splat(STICKER))
}

fn read_circles(ui: &mut egui::Ui, readers: &[crate::touch_menu::Reader], avatars: &Avatars, t: &DesignTokens) {
    if readers.is_empty() { return; }
    let list = |ui: &mut egui::Ui| { ui.set_width(220.); crate::touch_menu::read_rows(ui, 28., readers, avatars, t) };
    ui.add_space(4.);
    for (r, _) in readers.iter().take(READER_MAX) {
        let name = r.name.as_deref().unwrap_or(&r.id);
        let initials: String = name.trim_start_matches('@').chars().take(1).collect::<String>().to_uppercase();
        let pic = crate::avatar::lookup(avatars, r.avatar.as_deref());
        avatar(ui, READER_SIZE, &pic, &initials, 9., t).on_hover_ui(list);
    }
    if readers.len() > READER_MAX {
        ui.label(RichText::new(format!("+{}", readers.len() - READER_MAX)).size(10.).color(rgb(t.secondary))).on_hover_ui(list);
    }
}

/// The disc of the «call back» icon at the end of a call bubble; the whole bubble is the target.
const CALL_DISC: f32 = 32.;
/// Arrow of an answered call on a dark and on a light bubble: 3:1 on both bubbles of every theme (tested).
// shortcut: two fixed greens picked by the bubble's lightness, no design token; upgrade to a `success` token when another screen needs green.
const CALL_MADE: [Color32; 2] = [Color32::from_rgb(0x5f, 0xd0, 0x7a), Color32::from_rgb(0x1a, 0x7f, 0x37)];

fn call_made(bubble: Color32) -> Color32 {
    let light = 299 * bubble.r() as u32 + 587 * bubble.g() as u32 + 114 * bubble.b() as u32 > 128_000;
    CALL_MADE[light as usize]
}

/// A call is a bubble on the side of who rang, in the colours of that side's messages: who rang, then an arrow (out or in; red when
/// nobody talked, green when they did), the time and how it went. A press calls back; while it is on, «Answer» is in the bubble.
fn call_row(ui: &mut egui::Ui, e: &DemoEvent, id: &matrix_domain::EventId, (mine, live, end): (bool, bool, matrix_engine::status_line::CallEnd), avatars: &Avatars, acts: &mut Acts, group: bool, t: &DesignTokens) {
    use matrix_desktop::row_text::CallTone;
    let m = crate::metrics::get();
    let (title, detail, tone) = matrix_desktop::row_text::call_lines(mine, live, end);
    let said = matrix_desktop::row_text::status_with_time(&detail.as_ref().map_or(title.clone(), |d| format!("{title} · {d}")), &e.time);
    let detail = matrix_desktop::row_text::status_with_time(&e.time, detail.as_deref().unwrap_or_default());
    // Who rang has nothing to answer while it rings. true: answer; false: call back.
    let action = if !live { acts.calls.back.then_some(false) } else { (!mine && acts.calls.answer).then_some(true) };
    let column = group && !mine;
    let inner = bubble_max(ui.available_width(), column) - 2. * PAD_X;
    let fill = rgb(if mine { t.outgoing } else { t.surface });
    let layout = if mine { crate::dir::row_rev(Align::TOP) } else { crate::dir::row(Align::TOP) };
    ui.with_layout(layout, |ui| {
        ui.add_space(12.);
        let column = column.then(|| {
            let rect = ui.allocate_exact_size(Vec2::splat(32.), egui::Sense::hover()).0;
            ui.add_space(8.);
            rect
        });
        let arrow = m.secondary;
        let lay = |text: String, size: f32, color: Color32, width: f32| ui.painter().layout(text, egui::FontId::proportional(size), color, width);
        let (title, detail) = (lay(title, BODY, rgb(t.text), inner), lay(detail, m.secondary, rgb(t.secondary), inner - arrow - 4.));
        let text = Vec2::new(title.size().x.max(arrow + 4. + detail.size().x), title.size().y + 2. + detail.size().y);
        let label = i18n::t("Answer");
        let act = match action {
            Some(true) => {
                let high = crate::metrics::button();
                Vec2::new((ui.painter().layout_no_wrap(label.to_owned(), egui::TextStyle::Button.resolve(ui.style()), Color32::WHITE).size().x + 4. * m.gap).max(2. * high).min(inner), high)
            }
            Some(false) => Vec2::splat(CALL_DISC),
            None => Vec2::ZERO,
        };
        // The button goes under the words where both do not fit on one line (a phone at a large text size).
        let stacked = action.is_some() && text.x + PAD_X + act.x > inner;
        let size = if stacked { Vec2::new(text.x.max(act.x), text.y + m.gap + act.y) } else { Vec2::new(text.x + if action.is_some() { PAD_X + act.x } else { 0. }, text.y.max(act.y)) };
        let frame = egui::Frame::NONE.fill(fill).corner_radius(ROUND).inner_margin(egui::Margin::symmetric(PAD_X as i8, PAD_Y as i8)).show(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let bubble = rect.expand2(Vec2::new(PAD_X, PAD_Y));
            let resp = ui.interact(bubble, ui.scope_id().with(("call", &e.id.id)), if action == Some(false) { egui::Sense::click() } else { egui::Sense::hover() });
            let back = i18n::t("Call back");
            resp.widget_info(|| if action == Some(false) { egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{said}. {back}")) } else { egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &said) });
            let resp = crate::metrics::clickable(resp);
            if resp.has_focus() {
                ui.painter().rect_stroke(bubble, ROUND, egui::Stroke::new(1.5, rgb(t.accent)), egui::StrokeKind::Inside);
            }
            // LTR maths; `flip` puts every piece on its side.
            let top = if stacked { rect.top() } else { rect.center().y - text.y / 2. };
            let at = |x: f32, y: f32, w: f32| crate::dir::place(rect, egui::pos2(rect.left() + x, y), w);
            ui.painter().galley(at(0., top, title.size().x), title.clone(), rgb(t.text));
            let line = top + title.size().y + 2.;
            ui.painter().galley(at(arrow + 4., line, detail.size().x), detail.clone(), rgb(t.secondary));
            let ink = match tone { CallTone::Lost => rgb(t.error), CallTone::Made => call_made(fill), CallTone::Plain => rgb(t.secondary) };
            let cell = crate::dir::flip(rect, egui::Rect::from_min_size(egui::pos2(rect.left(), line + (detail.rows.first().map_or(arrow, |r| r.rect().height()) - arrow) / 2.), Vec2::splat(arrow)));
            call_arrow(ui.painter(), cell, !crate::dir::rtl(), mine, ink);
            let slot = crate::dir::flip(rect, if stacked { egui::Rect::from_min_size(egui::pos2(rect.left(), rect.bottom() - act.y), Vec2::new(rect.width(), act.y)) } else { egui::Rect::from_min_size(egui::pos2(rect.right() - act.x, rect.center().y - act.y / 2.), act) });
            match action {
                Some(true) => {
                    let accent = rgb(t.accent);
                    if crate::invite::button(ui, slot, label, accent, rgb(t.on_accent), accent, true, t) { acts.call = Some((id.clone(), true)); }
                }
                Some(false) => {
                    let disc = egui::Rect::from_center_size(slot.center(), Vec2::splat(CALL_DISC));
                    if resp.hovered() { ui.painter().rect_filled(disc, CALL_DISC / 2., rgb(t.accent).gamma_multiply(0.16)); }
                    crate::icons::paint(ui.painter(), disc.center(), crate::icons::Icon::Phone, resp.hovered(), m.icon, rgb(t.accent));
                    if resp.clicked() && !resp.long_touched() { acts.call = Some((id.clone(), false)); }
                }
                None => {}
            }
        });
        if let (Some(column), Some(s)) = (column, &e.sender) {
            let initials: String = s.name.as_deref().unwrap_or(&s.id).trim_start_matches('@').chars().take(2).collect::<String>().to_uppercase();
            let rect = egui::Rect::from_min_size(egui::pos2(column.left(), frame.response.rect.bottom() - 32.), Vec2::splat(32.));
            paint_avatar(ui, rect, &crate::avatar::lookup(avatars, s.avatar.as_deref()), &initials, 12., t);
            sender_link(ui.interact(rect, ui.scope_id().with(("sender", &e.id.id)), egui::Sense::click()), &s.id, None, acts);
        }
        crate::layout_boxes::mark(ui, frame.response.rect, crate::layout_boxes::Kind::Bubble);
    });
}

/// A diagonal arrow in `cell`: pointing up and away for a call made, down and back for one received. `right`: the side it leans to.
fn call_arrow(p: &egui::Painter, cell: egui::Rect, right: bool, out: bool, color: Color32) {
    let r = cell.shrink(2.);
    let (near, far) = if right { (r.left(), r.right()) } else { (r.right(), r.left()) };
    let (tail, tip) = if out { (egui::pos2(near, r.bottom()), egui::pos2(far, r.top())) } else { (egui::pos2(far, r.top()), egui::pos2(near, r.bottom())) };
    let stroke = egui::Stroke::new(1.5, color);
    let head = 0.6 * (tail - tip);
    p.line_segment([tail, tip], stroke);
    p.line_segment([tip, tip + Vec2::new(head.x, 0.)], stroke);
    p.line_segment([tip, tip + Vec2::new(0., head.y)], stroke);
}

fn row(ui: &mut egui::Ui, e: &DemoEvent, pictures: &Pictures, avatars: &Avatars, acts: &mut Acts, label: Option<&str>, (above, below): (bool, bool), group: bool, album: &[DemoEvent], readers: &[crate::touch_menu::Reader], t: &DesignTokens) -> (Option<egui::Pos2>, bool, bool) {
    if e.status {
        // Quiet centred line: small round avatar + grey text, no bubble.
        let size = crate::metrics::get().secondary;
        let avail = ui.available_width();
        let gap = crate::metrics::get().gap;
        if let (Some(r), matrix_domain::TimelineId::Server(id)) = (&e.status_row, &e.id.id) && let matrix_engine::status_line::Status::Call { mine, live, end } = r.status {
            // The ring says it first: the membership that makes the row live may still be on its way.
            let live = live || acts.calls.ringing.as_deref() == Some(id.as_str());
            call_row(ui, e, id, (mine, live, end), avatars, acts, group, t);
            return (None, false, false);
        }
        // A line longer than the column wraps inside it: unwrapped, it would widen the whole timeline past the visible edge.
        let status_text = e.status_row.as_ref().map_or_else(|| e.text.clone(), matrix_desktop::row_text::status_row_text);
        let status_text = crate::list::clean_single_line(&status_text);
        let lead = if e.sender.is_some() { 18. } else { 0. };
        let text_w = ui.painter().layout(status_text.clone(), egui::FontId::proportional(size), Color32::WHITE, (avail - lead - 2. * gap).max(40.)).size().x;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            let pic = crate::avatar::lookup(avatars, e.sender.as_ref().and_then(|s| s.avatar.as_deref()));
            ui.add_space(((avail - text_w - lead) / 2.).max(0.));
            if let Some(s) = &e.sender {
                let initials: String = s.name.as_deref().unwrap_or(&s.id).trim_start_matches('@').chars().take(2).collect::<String>().to_uppercase();
                avatar(ui, 12., &pic, &initials, 7., t);
            }
            // A point of slack: the label must not wrap a line the measure above kept whole.
            ui.allocate_ui(Vec2::new(text_w + 1., 0.), |ui| ui.add(egui::Label::new(RichText::new(status_text).size(size).color(rgb(t.secondary))).wrap()));
        });
        return (None, false, false);
    }
    if e.redacted {
        // Compact deleted row like the GPUI client: «Name: label … time», no bubble; right-click still opens the menu.
        let gutter = group && !e.outgoing && e.sender.is_some();
        let layout = if e.outgoing { crate::dir::row_rev(Align::Center) } else { crate::dir::row(Align::Center) };
        // Wraps in a column too narrow for name, label and time on one line.
        let r = ui.with_layout(layout.with_main_wrap(true), |ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            ui.add_space(if gutter { 52. } else { 12. });
            let small = |s: &str| RichText::new(s.to_owned()).size(12.).color(rgb(t.secondary));
            if let Some(name) = label {
                // A long name is cut with an ellipsis, leaving room for the label and the time.
                let text_w = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), egui::FontId::proportional(12.), Color32::WHITE).size().x;
                let rest = text_w(i18n::t("Message deleted")) + text_w(&e.time) + 2. * 8. + 12.;
                ui.scope(|ui| {
                    let room = ui.available_width();
                    ui.set_max_width(if room > rest { room - rest } else { room });
                    ui.add(egui::Label::new(RichText::new(matrix_desktop::row_text::redacted_name(name)).size(12.).strong().color(rgb(t.accent))).truncate());
                });
            }
            ui.label(small(i18n::t("Message deleted")));
            ui.label(small(&e.time));
        });
        return (menu_at(ui, r.response.rect, e, acts), false, false);
    }
    // A translated message is drawn from a copy: the event keeps its own words.
    #[cfg(feature = "mt-local")]
    let (original, line, translated) = (e, acts.translate.line(e), acts.translate.shown(e));
    #[cfg(feature = "mt-local")]
    let e = translated.as_ref().unwrap_or(e);
    // The side margin (12) and, in group rooms, the avatar column (32 + 8) are not available to the bubble: without them a wide bubble overflowed a narrow column and every row shifted right.
    let max = bubble_max(ui.available_width(), group && !e.outgoing);
    let layout = if e.outgoing { crate::dir::row_rev(Align::TOP) } else { crate::dir::row(Align::TOP) };
    let mut opened = None;
    // Media with reactions: the pills straddle the media's bottom edge inside the bubble (Telegram), not a line under it.
    let shown = reactions_of(e, &acts.wishes).into_owned();
    let over = pills_over_media(e);
    let inside = pills_inside(e, &shown);
    let mut bubble = egui::Rect::NOTHING;
    let mut save = false;
    let mut thread = false;
    ui.with_layout(layout, |ui| {
        ui.add_space(12.);
        // Group rooms: the sender's round avatar sits beside the last bubble of a group, at its bottom; the others keep its column.
        let column = (group && !e.outgoing).then(|| {
            let rect = ui.allocate_exact_size(Vec2::splat(32.), egui::Sense::hover()).0;
            ui.add_space(8.);
            rect
        });
        let r = |glued: bool| if glued { JOINED } else { ROUND };
        // Only the corners on the sender's side shrink where the bubbles touch.
        let radius = if e.outgoing != crate::dir::rtl() { CornerRadius { nw: ROUND, ne: r(above), sw: ROUND, se: r(below) } } else { CornerRadius { nw: r(above), ne: ROUND, sw: r(below), se: ROUND } };
        let flashed = matches!((&e.id.id, &acts.flash), (matrix_domain::TimelineId::Server(a), Some(b)) if a == b);
        acts.flash_drawn |= flashed;
        // 1-3 emoji alone: Telegram-style big glyph with no bubble (a reply quote keeps the bubble around it).
        let big = big_scale(e);
        // A sticker alone is drawn like on Telegram: no bubble, smaller than a photo. "Sticker" is the engine's label of `m.sticker`.
        let sticker = e.text.is_empty() && e.media.as_ref().is_some_and(|m| m.label == "Sticker");
        let bare = (big.is_some() || sticker) && e.reply_to.is_none() && !e.highlighted && !flashed;
        let fill = if bare { Color32::TRANSPARENT } else {
            let base = if e.highlighted { rgb(t.mention_row) } else if e.outgoing { rgb(t.outgoing) } else { rgb(t.surface) };
            // The accent veil: its alpha is the highlight's opacity (capped, or the text would drown).
            if flashed { base.lerp_to_gamma(rgb(t.accent), 0.35 * acts.flash_alpha) } else { base }
        };
        // A picture with no caption sits closer to the bubble's edge (8 pt a side, not the text's 12).
        let pic_only = e.text.is_empty() && !sticker && album.is_empty() && matches!((&e.media, &e.id.id), (Some(m), matrix_domain::TimelineId::Server(id)) if m.kind == matrix_engine::history::MediaKind::Image && pictures.get(id).is_some());
        let margin = if bare { egui::Margin::symmetric(0, 2) } else { egui::Margin::symmetric(if pic_only { PAD_PIC } else { PAD_X } as i8, PAD_Y as i8) };
        // The copy the touch menu lifts over the dimmed chat (see `show`) casts a soft shadow.
        let lifted = acts.lift.as_ref().filter(|(id, _)| !bare && *id == e.id && ui.layer_id() == crate::touch_menu::lift_layer()).map_or(0., |(_, by)| *by);
        let shadow = egui::Shadow { offset: [0, 4], blur: 20, spread: 0, color: Color32::from_black_alpha((64. * lifted) as u8) };
        let frame = egui::Frame::NONE.fill(fill).corner_radius(radius).inner_margin(margin).shadow(shadow).show(ui, |ui| {
            // Shrink-wrap: as wide as the longest of text, sender and time (at most `max`), not the whole column.
            let preview = (!e.redacted && e.poll.is_none()).then(|| matrix_engine::link_preview::first_url(&e.text)).flatten().and_then(|u| acts.previews.get(u).map(|p| (u, p.clone())));
            let wide = preview.is_some() || e.media.is_some() || e.poll.is_some() || e.location.is_some() || e.thread.is_some() || e.attachment_name.is_some();
            let pad = if pic_only { PAD_PIC } else { PAD_X };
            // Pictures, videos and albums follow the chosen preview size; every other card keeps its column.
            let pictorial = !sticker && (!album.is_empty() || e.media.as_ref().is_some_and(|m| matches!(m.kind, matrix_engine::history::MediaKind::Image | matrix_engine::history::MediaKind::Video)));
            let column = if pictorial { crate::media_cards::column(ui.ctx()) } else { PIC_COLUMN };
            // A single picture or video: the bubble is as wide as what is drawn (or the text beside it), never the whole column.
            let pic_w = match (&e.media, &e.id.id) {
                (Some(m), matrix_domain::TimelineId::Server(id)) if pictorial && album.is_empty() => {
                    let size = |loaded| crate::media_cards::single_size(m.dims, loaded, max - margin.sum().x, crate::media_cards::fit_box(column, m.animated));
                    match pictures.get(id) {
                        // Playing frames keep their own shape inside the thumbnail's box.
                        Some(tex) => {
                            let still = size(Some(tex.size_vec2()));
                            Some(acts.video_frames.get(id).map_or(still.x, |f| f.size_vec2().x * (still / f.size_vec2()).min_elem()))
                        }
                        None => tiled(e, id, ui.ctx(), acts).then(|| size(None).x),
                    }
                }
                _ => None,
            };
            // The limit is settled before any text is wrapped: narrowing the bubble afterwards left the text sticking out of it.
            let inner = max - 2. * pad;
            let inner = if pic_w.is_some() { inner.min(column) } else { inner };
            let measure = |text: &str, size: f32| ui.painter().layout(text.to_owned(), egui::FontId::proportional(size), Color32::WHITE, inner).size().x;
            let (time, mark) = e.stamp_parts();
            let foot_w = foot_width(ui, e, readers.len(), inner);
            let body = (!e.text.is_empty() && e.poll.is_none() && e.location.is_none()).then(|| {
                let size = BODY * big.unwrap_or(1.);
                let mut job = egui::text::LayoutJob::simple(if big.is_some() { e.text.trim().to_owned() } else { e.text.clone() }, egui::FontId::proportional(size), ui.visuals().text_color(), inner);
                job.sections[0].format.line_height = Some(if big.is_some() { size * 1.25 } else { LINE_H });
                let marks = acts.flash_term.as_deref().filter(|_| flashed && big.is_none()).map(|w| crate::highlight::term_ranges(&e.text, w)).unwrap_or_default();
                if !marks.is_empty() {
                    let mark = { let a = rgb(t.accent); Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), (110. * acts.flash_alpha) as u8) };
                    let mut job2 = egui::text::LayoutJob { wrap: egui::text::TextWrapping::wrap_at_width(inner), ..Default::default() };
                    let mut at = 0;
                    for r in &marks {
                        job2.append(&e.text[at..r.start], 0., job.sections[0].format.clone());
                        job2.append(&e.text[r.clone()], 0., egui::TextFormat { background: mark, ..job.sections[0].format.clone() });
                        at = r.end;
                    }
                    job2.append(&e.text[at..], 0., job.sections[0].format.clone());
                    job = job2;
                }
                ui.painter().layout_job(job)
            });
            let (text_w, tail_w) = body.as_ref().map_or((0., 0.), |g| (g.size().x, g.rows.last().map_or(0., |r| r.rect().width())));
            // The time shares the last text line when it fits beside it (the bubble does not grow taller); else it gets its own line.
            let mut inline = body.is_some() && e.thread.is_none() && big.is_none() && tail_w + FOOT_GAP + foot_w <= inner;
            let mut w = text_w.max(if inline { tail_w + FOOT_GAP + foot_w } else { foot_w });
            // The text was measured without the pill avatars: room for them too, or a line that fits gets wrapped.
            let avatars_w = PILL_AVATAR * e.mentions.iter().filter(|m| !matches!(m.kind, matrix_engine::rich_text::MentionKind::AtRoom)).count() as f32;
            if avatars_w > 0. {
                w = (w + avatars_w).min(inner);
                inline &= tail_w + avatars_w + FOOT_GAP + foot_w <= inner;
            }
            // A loaded sticker is wider than the text limit: the bubble is sized for it, or an own one sticks out of a narrow column.
            if sticker && let Some(m) = &e.media && let Some(tex) = sticker_picture(e, pictures, avatars) {
                w = w.max(sticker_size(m, tex, max - margin.sum().x).x);
            }
            if let Some(name) = label {
                w = w.max(ui.painter().layout_no_wrap(name.to_owned(), egui::FontId::proportional(12.), Color32::WHITE).size().x.min(inner));
            }
            if e.forwarded {
                w = w.max(measure(i18n::t("Forwarded"), 12.));
            }
            let quote = e.reply_to.as_ref().map(|r| {
                use matrix_engine::history::ReplyState as S;
                let (Some(author), S::Resolved) = (r.author.as_deref(), r.state) else {
                    return (i18n::t(match r.state { S::Loading => "Loading…", S::Deleted => "Message deleted", S::Encrypted => "Encrypted message", _ => "Message unavailable" }).to_owned(), None);
                };
                (crate::list::clean_single_line(author), r.preview.as_deref().map(|p| crate::list::clean_single_line(if r.placeholder { i18n::t(p) } else { p })))
            });
            if let Some((a, p)) = &quote {
                w = w.max(measure(a, 12.)).max(p.as_deref().map_or(0., |p| measure(p, 12.)).min(220.));
            }
            // Pills inside the bubble: on the last text line or on a row of their own; either way the bubble is wide enough for the row.
            let pill_h = crate::reactions::pill_h();
            let pills_w = if inside { crate::reactions::row_width(ui, &shown) } else { 0. };
            if inside {
                let l = crate::reactions::in_bubble(tail_w, w, pills_w, foot_w, inner + 2. * PAD_X, PAD_X);
                w = w.max(l.width - 2. * PAD_X);
                inline = l.mode == crate::reactions::InBubble::LastLine;
            }
            #[cfg(feature = "mt-local")]
            if let Some(line) = &line {
                let retry = if *line == crate::msg_translate::Line::Failed { measure(i18n::t("Retry"), 12.) + 8. } else { 0. };
                w = w.max((measure(line.label(), 12.) + retry).min(inner));
            }
            let mut last = tail_w;
            let dev = acts.origin_labels;
            ui.set_width(if let Some(p) = pic_w { p.max(w).min(inner) } else if wide { inner.min(column).max(w) } else { w.min(inner) + 1. });
            // The bubble sits on its side by the interface's direction; what is inside follows the message's own.
            let inner_rtl = crate::dir::content_rtl(&e.text);
            ui.with_layout(crate::dir::col_of(inner_rtl), |ui| {
                if let Some(name) = label {
                    // The display name alone; the user id is the tooltip, and stands beside the name (small, grey) only when the engine added it to tell two members apart.
                    let id = e.sender.as_ref().map_or("", |s| s.id.as_str());
                    let (name, twin) = split_id(name, id);
                    let y = ui.cursor().top();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        let sender = egui::Label::new(RichText::new(name).size(12.).strong().color(rgb(t.accent)))
                            .truncate().show_tooltip_when_elided(false).sense(egui::Sense::click());
                        let hit = if twin {
                            // Keep room for the ID that distinguishes two members with the same name.
                            let id_w = ui.painter().layout_no_wrap(id.to_owned(), egui::FontId::proportional(10.), Color32::WHITE).size().x;
                            let width = ui.available_width();
                            let hit = ui.scope(|ui| {
                                ui.set_max_width(width - id_w.min(width / 2.) - ui.spacing().item_spacing.x);
                                ui.add(sender)
                            }).inner;
                            ui.add(egui::Label::new(RichText::new(id).size(10.).color(rgb(t.secondary))).truncate());
                            hit
                        } else {
                            ui.add(sender)
                        };
                        sender_link(hit, id, label, acts).on_hover_text(id);
                    });
                    dev_tag(ui, dev, y, "sender · sender.name", t);
                }
                if e.forwarded {
                    let y = ui.cursor().top();
                    ui.add(egui::Label::new(RichText::new(i18n::t("Forwarded")).size(12.).color(rgb(t.secondary))).truncate().selectable(false));
                    dev_tag(ui, dev, y, "forwarded · forwarded", t);
                }
                if let (Some((author, preview)), Some(r)) = (&quote, &e.reply_to) {
                    // Telegram-style quote: accent bar, original author, one line of its text; a click scrolls to the original.
                    let y = ui.cursor().top();
                    let q = ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.;
                        let (bar, _) = ui.allocate_exact_size(Vec2::new(3., 32.), egui::Sense::hover());
                        ui.painter().rect_filled(bar, 1., rgb(t.accent));
                        ui.with_layout(crate::dir::col_of(inner_rtl), |ui| {
                            ui.spacing_mut().item_spacing.y = 0.;
                            ui.add(egui::Label::new(RichText::new(author).size(12.).strong().color(rgb(t.accent))).truncate());
                            if let Some(p) = preview {
                                ui.add(egui::Label::new(RichText::new(p).size(12.).color(rgb(t.secondary))).truncate());
                            }
                        });
                    });
                    let hit = crate::metrics::clickable(ui.interact(q.response.rect, ui.id().with(("quote", &e.id.id)), egui::Sense::click()));
                    dev_tag(ui, dev, y, "reply_quote · reply_to", t);
                    if hit.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
                    if hit.clicked() { acts.reply_jump = Some(r.event_id.clone()); }
                    ui.add_space(4.);
                }
                // A sticker on its way has no event yet: its picture is the one the tab already holds.
                if sticker && let (Some(media), matrix_domain::TimelineId::Pending(txn)) = (&e.media, &e.id.id) {
                    match sticker_picture(e, pictures, avatars) {
                        Some(tex) => {
                            let size = sticker_size(media, tex, max - margin.sum().x);
                            let rect = ui.add(egui::Image::new(tex).fit_to_exact_size(size).corner_radius(CornerRadius::same(8))).rect;
                            crate::layout_boxes::mark(ui, rect, crate::layout_boxes::Kind::Media);
                        }
                        None => drop(ui.label(RichText::new(i18n::t("Sticker")).color(rgb(t.secondary)))),
                    }
                    if e.send_state == Some(matrix_desktop::DemoSendState::Failed) {
                        ui.horizontal(|ui| {
                            ui.set_min_height(crate::metrics::button());
                            ui.spacing_mut().item_spacing.x = crate::metrics::get().gap;
                            ui.label(RichText::new(i18n::t("Sticker not sent")).color(rgb(t.error)));
                            if ui.add(egui::Button::new(i18n::t("Retry")).min_size(Vec2::splat(crate::metrics::button()))).clicked() {
                                acts.retry = Some(txn.clone());
                            }
                        });
                    }
                }
                if let (Some(media), matrix_domain::TimelineId::Server(id)) = (&e.media, &e.id.id) {
                    use matrix_engine::history::MediaKind;
                    let video = media.kind == MediaKind::Video;
                    let column = crate::media_cards::column(ui.ctx());
                    let fit = if sticker { Vec2::splat(STICKER) } else { crate::media_cards::fit_box(column, media.animated) };
                    let can_save = e.attachment_name.is_some() && !e.redacted;
                    // Reaction pills straddle the media's bottom edge by half their height: the disc stays clear of them.
                    let lift = if over && !shown.is_empty() { pill_h / 2. } else { 0. };
                    // A held-back video keeps its download pill; on Apple the picture opens the viewer even while it downloads.
                    let running = acts.transfer.as_ref().is_some_and(|(t, ..)| t == id);
                    let pill_on = video && (running || acts.auto.as_ref().is_some_and(|a| a.button(e).is_some()));
                    let open = |acts: &mut Acts| {
                        if let (true, Some(s)) = (sticker, &media.sticker) {
                            acts.sticker = Some((id.clone(), s.clone(), media.animated));
                        } else if !pill_on || (video && (cfg!(any(target_os = "ios", target_os = "macos")) || cfg!(test) && {
                            #[cfg(test)]
                            { video_bubble_tests::FORCE_APPLE.get() }
                            #[cfg(not(test))]
                            { false }
                        })) {
                            acts.picture = Some((id.clone(), video, e.attachment_name.clone().unwrap_or_else(|| i18n::t(if video { "video" } else { "image" }).into())));
                        } else if !running {
                            acts.fetch = matrix_desktop::auto_download::Kind::of(media.kind).map(|k| (id.clone(), k));
                        }
                    };
                    let mut save_below = false;
                    let mut disc_hit = None;
                    let y = ui.cursor().top();
                    if !album.is_empty() {
                        crate::layout_boxes::around(ui, crate::layout_boxes::Kind::Media, |ui| crate::media_cards::album(ui, album, pictures, ui.available_width(), acts, t));
                    } else if media.kind == MediaKind::File {
                        // The card below draws it.
                    } else {
                        let media_width = max - margin.sum().x;
                        // A confirmed sticker keeps the tab's picture until its own arrives: no blink after the echo.
                        let media_rect = match pictures.get(id).or_else(|| if sticker { sticker_picture(e, pictures, avatars) } else { None }) {
                            Some(tex) => {
                                let size = if sticker { sticker_size(media, tex, media_width) } else { crate::media_cards::single_size(media.dims, Some(tex.size_vec2()), media_width, fit) };
                                let playing = acts.video_frames.get(id).cloned();
                                let picture = ui.add(egui::Image::new(playing.as_ref().unwrap_or(tex)).fit_to_exact_size(size).corner_radius(CornerRadius::same(8)).sense(egui::Sense::click()));
                                crate::animation::step(ui.ctx(), id.as_str(), tex, ui.is_rect_visible(picture.rect));
                                if video && playing.is_none() { crate::media_cards::video_badge(ui, picture.rect, e); }
                                let rect = picture.rect;
                                // A downloaded video asks to play while its picture is on screen.
                                let held = video && !pill_on && acts.auto.as_ref().is_some_and(|a| a.fetched.contains(id));
                                if held && ui.is_rect_visible(rect) { acts.video_seen.push(id.clone()); }
                                if crate::metrics::clickable(picture).clicked() && matches!(media.kind, MediaKind::Image | MediaKind::Video) {
                                    open(acts);
                                }
                                if held && crate::media_cards::fullscreen_icon(ui, rect, id.as_str()) { open(acts); }
                                if video { crate::media_cards::tile_pill(ui, rect, e, acts); }
                                Some(rect)
                            }
                            None if !sticker && tiled(e, id, ui.ctx(), acts) => {
                                // A tile of the picture's shape with its label, until the thumbnail arrives (or when it cannot).
                                let tile = crate::media_cards::tile(ui, crate::media_cards::single_size(media.dims, None, media_width, fit), t);
                                let rect = tile.rect;
                                let failed = crate::media_cards::is_failed(ui.ctx(), id.as_str());
                                if failed {
                                } else if video {
                                    crate::media_cards::video_badge(ui, rect, e);
                                } else {
                                    crate::media_cards::placeholder_icon(ui.painter(), rect, rgb(t.secondary));
                                }
                                tile.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, media.translated(|k| i18n::t(k).to_owned())));
                                if crate::metrics::clickable(tile).clicked() {
                                    open(acts);
                                }
                                if failed { crate::media_cards::retry_button(ui, rect, id.as_str(), t); }
                                crate::media_cards::tile_pill(ui, rect, e, acts);
                                Some(rect)
                            }
                            None => {
                                let mut label = |ui: &mut egui::Ui| {
                                    if crate::metrics::clickable(ui.add(egui::Label::new(RichText::new(media.translated(|k| i18n::t(k).to_owned())).color(rgb(t.secondary))).sense(egui::Sense::click()))).clicked() && video { acts.picture = Some((id.clone(), true, e.attachment_name.clone().unwrap_or_else(|| i18n::t("video").into()))); }
                                };
                                // No picture to put the disc on: the plain icon beside the label. An audio row has it beside its player.
                                if can_save && e.audio.is_none() {
                                    ui.horizontal(|ui| {
                                        label(ui);
                                        save |= crate::icons::button(ui, crate::icons::Icon::DownloadSimple, false, i18n::t("Save")).clicked();
                                    });
                                } else {
                                    label(ui);
                                }
                                None
                            }
                        };
                        if let Some(rect) = media_rect { crate::layout_boxes::mark(ui, rect, crate::layout_boxes::Kind::Media); }
                        if let Some(rect) = media_rect.filter(|_| can_save && !pill_on) {
                            let inset = 8. + SAVE_DISC / 2.;
                            let c = rect.right_bottom() - Vec2::new(inset, inset + lift);
                            // With pills over a picture shorter than the finger's target, the target shrinks to the picture instead of sending the disc below the pills.
                            let target = crate::mobile::target(SAVE_DISC);
                            let target = if lift > 0. { target.min(rect.width().min(rect.height())).max(SAVE_DISC) } else { target };
                            let c = egui::pos2(c.x, c.y.max(rect.top() + target / 2.));
                            let hit = egui::Rect::from_center_size(c, Vec2::splat(target));
                            // Larger platform targets can extend past the standard inset into the bubble padding.
                            let overhang = (target / 2. - inset).max(0.);
                            if rect.width().min(rect.height()) >= target && rect.expand(overhang).contains_rect(hit) {
                                disc_hit = Some(hit);
                            } else {
                                save_below = true;
                            }
                        }
                    }
                    if media.kind != MediaKind::File || !album.is_empty() { dev_tag(ui, dev, y, if !album.is_empty() { "album · attachment mxc" } else if sticker { "sticker · attachment mxc" } else { "media · attachment mxc" }, t); }
                    if over && !shown.is_empty() {
                        let y = ui.cursor().top();
                        crate::reactions::show(ui, e, &shown, group, true, egui::Rect::NOTHING, acts.press, &mut acts.react, t);
                        dev_tag(ui, dev, y, "reactions · reactions", t);
                    }
                    // Interacted after the pills: on a tiny picture their hit areas reach the disc, and the later widget is the one on top.
                    if let Some(hit) = disc_hit {
                        save |= save_disc(ui, hit, id.as_str());
                    }
                    if save_below {
                        // Leave room for the reaction hit area, which reaches below its painted pill.
                        if lift > 0. {
                            ui.add_space((crate::reactions::HIT - pill_h).max(0.) / 2.);
                        }
                        let (hit, _) = ui.allocate_exact_size(Vec2::splat(crate::mobile::target(SAVE_DISC)), egui::Sense::hover());
                        save |= save_disc(ui, hit, id.as_str());
                    }
                }
                if let (Some(audio), matrix_domain::TimelineId::Server(id)) = (&e.audio, &e.id.id) {
                    let now = acts.now_playing.as_ref().filter(|(p, ..)| p == id);
                    let (playing, progress) = now.map_or((false, 0.), |(_, pl, pr, _)| (*pl, *pr));
                    // The bars move only with new frames; asked here, they go to the viewport that draws the note.
                    if playing { ui.ctx().request_repaint_after(std::time::Duration::from_millis(33)); }
                    // The sender's waveform; else the one of the decode that is playing; else low flat bars.
                    let wave = if !audio.waveform.is_empty() { &audio.waveform } else { now.map_or(&[][..], |n| &n.3) };
                    // One widget id per note: the icon buttons derive theirs from the scope.
                    let y = ui.cursor().top();
                    ui.push_id(("voice", id), |ui| ui.horizontal(|ui| {
                        if crate::icons::button(ui, if playing { crate::icons::Icon::Pause } else { crate::icons::Icon::Play }, true, if playing { i18n::t("Pause") } else { i18n::t("Play") }).clicked() {
                            acts.play = Some(id.clone());
                        }
                        #[cfg(feature = "stt-whisper")]
                        let transcribe = crate::transcription::eligible(e) && crate::transcription::support() != matrix_engine::transcribe::Availability::Unsupported;
                        #[cfg(not(feature = "stt-whisper"))]
                        let transcribe = false;
                        // The third button widens the row where there is room, and takes from the bars where there is not.
                        let extra = if transcribe { crate::metrics::button() + ui.spacing().item_spacing.x } else { 0. };
                        let width = (inner.min(240. + extra) - 2. * crate::metrics::button() - 2. * ui.spacing().item_spacing.x - extra).max(60.);
                        // Drag sense on the bars: the gesture is theirs, the timeline's ScrollArea does not scroll.
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 24.), egui::Sense::click_and_drag());
                        let phase = if resp.drag_started() { Some(Scrub::Start) } else if resp.drag_stopped() { Some(Scrub::End) } else if resp.dragged() { Some(Scrub::Move) } else if resp.clicked() { Some(Scrub::Click) } else { None };
                        if let Some(phase) = phase {
                            // A release without a pointer position (left the window) keeps the playhead where it was: NaN.
                            let frac = resp.interact_pointer_pos().or_else(|| resp.hover_pos()).map_or(f32::NAN, |pos| ((pos.x - rect.left()) / rect.width()).clamp(0., 1.));
                            acts.scrub = Some((id.clone(), if crate::dir::rtl() { 1. - frac } else { frac }, phase));
                        }
                        let bars = matrix_engine::audio_file::bars(if wave.is_empty() { &[0.] } else { wave }, ((width / 4.) as usize).clamp(20, 60));
                        let step = rect.width() / bars.len() as f32;
                        let (on, off) = (rgb(t.text), rgb(t.text).gamma_multiply(0.35));
                        for (i, v) in bars.iter().enumerate() {
                            let h = (v * rect.height()).max(3.);
                            let x = rect.left() + (i as f32 + 0.5) * step;
                            let bar = egui::Rect::from_center_size(egui::pos2(x, rect.center().y), Vec2::new((step - 1.5).max(1.), h));
                            let bar = crate::dir::flip(rect, bar);
                            ui.painter().rect_filled(bar, 1.5, if (i as f32 + 0.5) / bars.len() as f32 <= progress { on } else { off });
                        }
                        if e.attachment_name.is_some() && !e.redacted && crate::icons::button(ui, crate::icons::Icon::DownloadSimple, false, i18n::t("Save")).clicked() {
                            save = true;
                        }
                        // The menu's entry as a button: the states under the note (model, progress, cancel) are the bubble's.
                        #[cfg(feature = "stt-whisper")]
                        if transcribe
                            && let Some(action) = crate::transcription::menu(crate::transcription::support(), acts.speech.rows.get(&e.id))
                            && crate::icons::button(ui, action.icon(), false, action.label(false)).clicked()
                        {
                            acts.speech.action = Some((e.id.clone(), crate::transcription::press(action)));
                        }
                    }));
                    dev_tag(ui, dev, y, "voice · audio", t);
                } else if let (Some(name), Some(media), matrix_domain::TimelineId::Server(id)) = (&e.attachment_name, &e.media, &e.id.id)
                    && media.kind == matrix_engine::history::MediaKind::File
                    && !e.redacted
                {
                    let transfer = acts.transfer.as_ref().filter(|(t, ..)| t == id).map(|(_, got, total)| (*got, total.or(e.attachment_size)));
                    let held = acts.auto.as_ref().and_then(|a| a.button(e));
                    // One widget id per card: the icon buttons derive theirs from the scope.
                    let y = ui.cursor().top();
                    let card = crate::layout_boxes::around(ui, crate::layout_boxes::Kind::Media, |ui| ui.push_id(("file", id), |ui| crate::media_cards::file_card(ui, e.attachment_size, name, transfer, held, acts.saved.contains(id), t)).inner);
                    dev_tag(ui, dev, y, "file_card · attachment_name", t);
                    if card.fetch { acts.fetch = Some((id.clone(), matrix_desktop::auto_download::Kind::File)); }
                    if card.open { acts.open_file = Some((id.clone(), name.clone())); }
                    if card.share { acts.share_file = Some((id.clone(), name.clone())); }
                    if card.reveal { acts.reveal_file = Some(id.clone()); }
                    save |= card.save;
                    acts.cancel_transfer |= card.cancel;
                } else if let Some(name) = &e.attachment_name
                    && !e.redacted
                    && e.media.as_ref().is_none_or(|m| m.kind != matrix_engine::history::MediaKind::Image) // a picture is saved from its viewer or the message menu
                    && album.is_empty() // an album is saved from the viewer, picture by picture
                    && !media_tile(e) // pictures and videos draw their own Save control
                    && ui.button(crate::icons::with_label(crate::icons::Icon::DownloadSimple, name)).clicked()
                {
                    save = true;
                }
                #[cfg(feature = "stt-whisper")]
                if crate::transcription::eligible(e) && let Some(state) = acts.speech.rows.get(&e.id) {
                    ui.push_id(("transcription", &e.id), |ui| {
                        if let Some(action) = crate::transcription::bubble(ui, state, t) {
                            acts.speech.action = Some((e.id.clone(), action));
                        }
                    });
                    if let Some(state) = acts.speech.translations.get(&e.id) {
                        ui.push_id(("translation", &e.id), |ui| {
                            if let Some(press) = crate::transcription::bubble(ui, state, t) {
                                acts.speech.action = Some((e.id.clone(), press.for_translation(i18n::current())));
                            }
                        });
                    }
                }
                if let (Some(fix), matrix_domain::TimelineId::Server(id)) = (&e.location, &e.id.id)
                    && !e.redacted
                {
                    let y = ui.cursor().top();
                    crate::place::show(ui, id.as_str(), fix, &e.text, inner, &mut acts.open_link, t);
                    dev_tag(ui, dev, y, "place · location", t);
                } else if let (Some(poll), matrix_domain::TimelineId::Server(id)) = (&e.poll, &e.id.id)
                    && !e.redacted
                {
                    let y = ui.cursor().top();
                    match crate::poll::bubble(ui, poll, t) {
                        Some(crate::poll::Click::Vote(ix)) => acts.vote = Some((id.clone(), ix)),
                        Some(crate::poll::Click::Votes) => acts.votes = Some(id.clone()),
                        None => {}
                    }
                    dev_tag(ui, dev, y, "poll · poll", t);
                } else if e.redacted {
                    ui.label(RichText::new(i18n::t("Message deleted")).italics().color(rgb(t.secondary)));
                } else if !e.text.is_empty() {
                    let y = ui.cursor().top();
                    let mut pills: Vec<_> = matrix_desktop::mention_gaps::fitting(&e.text, &e.mentions)
                        .filter_map(|m| match &m.kind {
                            matrix_engine::rich_text::MentionKind::User { sender, .. } => Some((m.range.clone(), (sender, None))),
                            matrix_engine::rich_text::MentionKind::Link { url, sender } => Some((m.range.clone(), (sender, Some(url.as_str())))),
                            matrix_engine::rich_text::MentionKind::AtRoom => None,
                        })
                        .collect();
                    pills.sort_by_key(|(r, _)| r.start);
                    let mut at = 0;
                    pills.retain(|(r, _)| { let ok = r.start >= at; if ok { at = r.end; } ok });
                    let parts = link_parts(&e.text);
                    if !pills.is_empty() || parts.iter().any(|(_, url)| url.is_some()) {
                        // Segments between pills keep their links; a pill is avatar + accent name, as in the GPUI client.
                        let mut segs: Vec<(&str, Option<(&matrix_engine::history::HistorySender, Option<&str>)>)> = Vec::new();
                        let mut from = 0;
                        for (r, s) in &pills { segs.push((&e.text[from..r.start], None)); segs.push((&e.text[r.clone()], Some(*s))); from = r.end; }
                        segs.push((&e.text[from..], None));
                        let tail = crate::dir::wrapped(ui, inner_rtl, |ui| {
                            ui.spacing_mut().item_spacing.x = 0.;
                            for (seg, who) in segs {
                                if let Some((s, link)) = who {
                                    let pic = crate::avatar::lookup(avatars, s.avatar.as_deref());
                                    let initials: String = s.name.as_deref().unwrap_or(&s.id).trim_start_matches('@').chars().take(2).collect::<String>().to_uppercase();
                                    let line = ui.max_rect().width();
                                    let width = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::proportional(BODY), Color32::WHITE).size().x;
                                    // With its space: egui moves the whole word down when even the space does not fit.
                                    let word = width(seg.split_inclusive(' ').next().unwrap_or(seg));
                                    let long = PILL_AVATAR + word > line;
                                    // The avatar goes to the next line with its name, unless that word fits no line: then it breaks beside the avatar.
                                    let need = PILL_AVATAR + if long { 2. * PILL_AVATAR } else { word };
                                    let short = ui.available_size_before_wrap().x < need;
                                    let cut = line < 160. && width(seg) > 4. * line;
                                    // Not on an empty line: that would add a blank one.
                                    let started = if inner_rtl { ui.cursor().right() < ui.max_rect().right() } else { ui.cursor().left() > ui.max_rect().left() };
                                    if short && started { ui.end_row(); }
                                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(PILL_AVATAR), egui::Sense::click());
                                    paint_avatar(ui, rect, &pic, &initials, 9., t);
                                    pill_link(resp, &s.id, link, acts);
                                    let mut job = egui::text::LayoutJob::simple_singleline(seg.to_owned(), egui::FontId::proportional(BODY), rgb(t.accent));
                                    job.wrap.break_anywhere = long;
                                    job.sections[0].format.valign = ui.text_valign();
                                    let mut name = egui::Label::new(job).wrap_mode(egui::TextWrapMode::Wrap).sense(egui::Sense::click());
                                    // Under 200 pt of timeline, a name longer than the line is cut: egui lets a word broken after the avatar run past it.
                                    if cut {
                                        name = name.truncate();
                                    }
                                    pill_link(ui.add(name), &s.id, link, acts);
                                    continue;
                                }
                                for (text, url) in link_parts(seg) {
                                    if let Some(url) = url {
                                        if ui.link(RichText::new(text).size(BODY).color(rgb(t.accent)).underline()).clicked() {
                                            acts.open_link = Some(url);
                                        }
                                    } else {
                                        ui.label(RichText::new(text).size(BODY).line_height(Some(LINE_H)));
                                    }
                                }
                            }
                            if inner_rtl { ui.max_rect().right() - ui.cursor().right() } else { ui.cursor().left() - ui.max_rect().left() }
                        }).inner;
                        // Pills and links are laid out here, not in `body`: decide from the real last line.
                        inline = e.thread.is_none() && tail + FOOT_GAP + foot_w <= ui.available_width();
                        last = tail;
                    } else if let Some(body) = body {
                        ui.label(body);
                    }
                    dev_tag(ui, dev, y, "body · body", t);
                }
                if let Some((url, p)) = &preview {
                    ui.add_space(4.);
                    let y = ui.cursor().top();
                    let image = p.image.as_deref().and_then(|m| match avatars.get(m) { Some(crate::avatar::Avatar::Ready(tex)) => Some(tex), _ => None });
                    let card = crate::link_card::show(ui, &crate::link_card::Preview { title: p.title.as_deref().unwrap_or(""), description: p.description.as_deref().unwrap_or(""), image }, t);
                    if card.clicked() && let Some(url) = matrix_desktop::SafeWebUrl::parse(url) {
                        acts.open_link = Some(url);
                    }
                    dev_tag(ui, dev, y, "link_preview · link_preview", t);
                }
                #[cfg(feature = "mt-local")]
                if let Some(line) = &line {
                    let y = ui.cursor().top();
                    last = translation_line(ui, original, line, &mut acts.translate, t);
                    inline = e.thread.is_none() && last + FOOT_GAP + foot_w <= ui.available_width();
                    dev_tag(ui, dev, y, "translation · local", t);
                }
                if let Some(th) = &e.thread {
                    // Rows are drawn a little beyond the view; the hidden frames of an opening room do not count.
                    if ui.is_visible() && let matrix_domain::TimelineId::Server(id) = &e.id.id { acts.thread_seen.push((id.clone(), th.num_replies.is_some())); }
                    let y = ui.cursor().top();
                    ui.horizontal_wrapped(|ui| {
                        if let Some(s) = &th.latest_sender {
                            let pic = crate::avatar::lookup(avatars, s.avatar.as_deref());
                            let initials: String = s.name.as_deref().unwrap_or(&s.id).trim_start_matches('@').chars().take(2).collect::<String>().to_uppercase();
                            avatar(ui, 20., &pic, &initials, 9., t);
                        }
                        if ui.link(matrix_desktop::reply_label(th.num_replies)).clicked() {
                            thread = true;
                        }
                        // Mentions in the accent, the other unread replies muted; nothing once the thread is read.
                        let (mentions, unread) = e.thread_badges();
                        for (text, fill, ink) in [(mentions.map(|m| format!("@{m}")), rgb(t.accent), rgb(t.on_accent)), (unread, rgb(t.secondary), rgb(t.surface))] {
                            if let Some(text) = text {
                                super::list::pill_inline(ui, &text, fill, ink);
                            }
                        }
                    });
                    dev_tag(ui, dev, y, "thread_summary · thread", t);
                }
                // The real last line decides again (links and mentions are laid out here): pills after it, or a row of their own.
                let own_row = inside && crate::reactions::in_bubble(last, 0., pills_w, foot_w, ui.available_width() + 2. * PAD_X, PAD_X).mode == crate::reactions::InBubble::OwnRow;
                // Bottom right of the bubble (the bubble is shrink-wrapped to its widest line, so this is its right edge).
                let foot = |ui: &mut egui::Ui| {
                    ui.spacing_mut().item_spacing.x = READER_GAP;
                    // On the bare chat background the time sits on a small pill of the bubble colour, so contrast is the same in every theme.
                    let pill = if bare { egui::Frame::NONE.fill(rgb(t.surface)).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::symmetric(6, 0)) } else { egui::Frame::NONE };
                    pill.show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = READER_GAP;
                        ui.with_layout(crate::dir::row_of(!inner_rtl, Align::Center), |ui| {
                            // Right to left: the delivery mark is the rightmost, the time left of it.
                            if let Some(mark) = mark {
                                let ink = if mark == matrix_desktop::StampMark::Failed { rgb(t.error) } else { rgb(t.secondary) };
                                ui.label(crate::icons::rich(crate::icons::stamp_icon(mark), false, STAMP + 2.).color(ink));
                            }
                            ui.label(RichText::new(time).size(STAMP).color(rgb(t.secondary)));
                            // Right to left: the circles sit left of the time.
                            read_circles(ui, readers, avatars, t);
                        });
                    });
                };
                // Where the time goes when it shares the last line of pills.
                let mut shared = None;
                let y = ui.cursor().top();
                if inside {
                    inline = !own_row;
                    let (left, right) = (ui.max_rect().left(), ui.max_rect().right());
                    if own_row {
                        ui.add_space(2.);
                        let rows = crate::reactions::own_rows(ui, &shown, right - left, foot_w);
                        let block = ui.allocate_exact_size(Vec2::new(right - left, rows.block), egui::Sense::hover()).0;
                        crate::reactions::show_in(ui, e, &shown, block, inner_rtl, true, acts.press, &mut acts.react, t);
                        shared = (!rows.apart).then(|| egui::Rect::from_min_max(egui::pos2(left, block.bottom() - pill_h), egui::pos2(right, block.bottom())));
                    } else {
                        let gap = crate::reactions::GAP_X;
                        let top = ui.cursor().top() - ui.spacing().item_spacing.y - LINE_H / 2. - pill_h / 2.;
                        let area = if inner_rtl { egui::Rect::from_min_size(egui::pos2(left, top), Vec2::new(right - last - gap - left, pill_h)) } else { egui::Rect::from_min_size(egui::pos2(left + last + gap, top), Vec2::new(right - left - last - gap, pill_h)) };
                        crate::reactions::show_in(ui, e, &shown, area, inner_rtl, false, acts.press, &mut acts.react, t);
                    }
                }
                if let Some(rect) = shared {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(crate::dir::row_of(!inner_rtl, Align::Center)), foot);
                } else {
                    ui.add_space(if inline { -FOOT_H } else if bare { 0. } else { 2. });
                    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), FOOT_H), crate::dir::row_of(!inner_rtl, Align::Max), foot);
                }
                if inside { dev_tag(ui, dev, y - 10., "reactions · reactions", t); }
                let r = ui.max_rect();
                dev_tag_in(ui, dev, y, "stamp · time/status", t, (r.left(), r.right()), true);
            });
        });
        if let (Some(column), false, Some(s)) = (column, below, &e.sender) {
            let initials: String = s.name.as_deref().unwrap_or(&s.id).trim_start_matches('@').chars().take(2).collect::<String>().to_uppercase();
            let pic = crate::avatar::lookup(avatars, s.avatar.as_deref());
            let rect = egui::Rect::from_min_size(egui::pos2(column.left(), frame.response.rect.bottom() - 32.), Vec2::splat(32.));
            paint_avatar(ui, rect, &pic, &initials, 12., t);
            sender_link(ui.interact(rect, ui.scope_id().with(("sender", &e.id.id)), egui::Sense::click()), &s.id, None, acts);
        }
        #[cfg(feature = "mt-local")]
        if ui.is_visible() && ui.is_rect_visible(frame.response.rect) { acts.translate.seen(original); }
        opened = menu_at(ui, frame.response.rect, e, acts);
        bubble = frame.response.rect;
        crate::layout_boxes::mark(ui, bubble, crate::layout_boxes::Kind::Bubble);
    });
    if !over && !inside {
        crate::reactions::show(ui, e, &shown, group, false, bubble, acts.press, &mut acts.react, t);
        if acts.origin_labels && !shown.is_empty() {
            dev_tag_in(ui, true, bubble.bottom(), "reactions · reactions", t, (bubble.left(), bubble.right()), false);
        }
    }
    (opened, save, thread)
}

/// «Show original» and the like under a translated message; returns its width, which the time may share.
#[cfg(feature = "mt-local")]
fn translation_line(ui: &mut egui::Ui, e: &DemoEvent, line: &crate::msg_translate::Line, translate: &mut crate::msg_translate::Frame, t: &DesignTokens) -> f32 {
    use crate::msg_translate::{Click, Line};
    let link = |ui: &mut egui::Ui, text: &str, click: Option<Click>, color: u32| {
        let r = ui.add(egui::Label::new(RichText::new(text).size(12.).color(rgb(color))).selectable(false));
        let click = click?;
        // A finger gets a taller target than the small line.
        let hit = ui.interact(r.rect.expand2(Vec2::new(4., if crate::mobile::touch() { 12. } else { 2. })), ui.id().with(("translation", &e.id.id, text)), egui::Sense::click());
        hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
        crate::metrics::clickable(hit).clicked().then_some(click)
    };
    let row = ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = FOOT_H; // a text line, so the time sits on it
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            match line {
                Line::ShowOriginal | Line::ShowTranslation => link(ui, line.label(), Some(Click::Toggle), t.accent),
                Line::Failed => {
                    link(ui, line.label(), None, t.error);
                    link(ui, i18n::t("Retry"), Some(Click::Retry), t.accent)
                }
                Line::Waiting | Line::Nothing => link(ui, line.label(), None, t.secondary),
            }
        })
    }).inner;
    if let Some(click) = row.inner { translate.click = Some((e.clone(), click)); }
    row.response.rect.width()
}

/// Text of 1-3 emoji alone: drawn big, with no bubble (its reactions stay on the row under it).
fn big_scale(e: &DemoEvent) -> Option<f32> {
    (e.media.is_none() && e.poll.is_none() && e.location.is_none() && e.thread.is_none() && e.attachment_name.is_none() && !e.utd && e.styles.is_empty() && e.mentions.is_empty())
        .then(|| matrix_desktop::big_emoji::scale(&e.text)).flatten()
}

/// The reactions of `e` go inside its bubble: text, or a file or audio with a caption. Pictures, stickers and videos keep them
/// straddling the media's edge; polls, threads, big emoji and captionless files keep the row under the bubble.
fn pills_inside(e: &DemoEvent, shown: &[matrix_engine::history::Reaction]) -> bool {
    !shown.is_empty() && matches!(e.id.id, matrix_domain::TimelineId::Server(_)) && !pills_over_media(e) && !e.redacted
        && e.poll.is_none() && e.location.is_none() && e.thread.is_none() && !e.text.is_empty() && big_scale(e).is_none()
}

/// Width of time, delivery mark and read circles: the foot of a bubble.
fn foot_width(ui: &egui::Ui, e: &DemoEvent, readers: usize, inner: f32) -> f32 {
    let (time, mark) = e.stamp_parts();
    let time_w = ui.painter().layout(time.to_owned(), egui::FontId::proportional(STAMP), Color32::WHITE, inner).size().x;
    time_w + mark.map_or(0., |_| STAMP + 2. + READER_GAP) + readers_width(readers)
}

/// How much taller the bubble of `e` gets with `shown` inside it, in a bubble at most `max` wide: nothing when they fit on the last
/// text line, else a row of their own that the time shares (it takes the place of the time's own row when that was not on the text's).
fn inside_growth(ui: &egui::Ui, e: &DemoEvent, shown: &[matrix_engine::history::Reaction], max: f32, readers: usize) -> f32 {
    let picture = e.media.as_ref().is_some_and(|m| m.kind == matrix_engine::history::MediaKind::Image);
    let max = if picture { max.min(crate::media_cards::column(ui.ctx()) + 2. * PAD_X) } else { max };
    let inner = max - 2. * PAD_X;
    let mut job = egui::text::LayoutJob::simple(e.text.clone(), egui::FontId::proportional(BODY), Color32::WHITE, inner);
    job.sections[0].format.line_height = Some(LINE_H);
    let text = ui.painter().layout_job(job);
    let (tail, foot) = (text.rows.last().map_or(0., |r| r.rect().width()), foot_width(ui, e, readers, inner));
    let l = crate::reactions::in_bubble(tail, text.size().x, crate::reactions::row_width(ui, shown), foot, max, PAD_X);
    if l.mode == crate::reactions::InBubble::LastLine {
        return 0.;
    }
    // What the drawing adds to the foot: 2 and the block of pills (the time shares its last line, else it follows in a row of its own).
    let (s, rows) = (ui.spacing().item_spacing.y, crate::reactions::own_rows(ui, shown, inner, foot));
    let now = 2. + rows.block + s + if rows.apart { 2. + FOOT_H + s } else { 0. };
    now - if tail + FOOT_GAP + foot <= inner { s } else { 2. + FOOT_H + s }
}

/// A picture, sticker or video of the server (not a file or audio): it draws its own Save control.
fn media_tile(e: &DemoEvent) -> bool {
    use matrix_engine::history::MediaKind::{Image, Video};
    matches!(e.id.id, matrix_domain::TimelineId::Server(_)) && e.media.as_ref().is_some_and(|m| matches!(m.kind, Image | Video))
}

/// A `media_tile` without a caption: its reactions straddle the media's bottom edge. With a caption they sit under the text, as in a text bubble.
fn pills_over_media(e: &DemoEvent) -> bool {
    media_tile(e) && e.text.is_empty()
}

/// Draws one row without letting it widen the timeline: the column only advances by the row's height, so a row that
/// sticks out stays its own defect instead of moving every row below past the visible edge.
fn contained<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let column = ui.max_rect().x_range();
    let mut child = ui.new_child(egui::UiBuilder::new());
    let out = add(&mut child);
    ui.advance_cursor_after_rect(egui::Rect::from_x_y_ranges(column, child.min_rect().y_range()));
    out
}

/// The widest a bubble gets in a column `avail` wide (`avatar`: a group's incoming one leaves room for the avatar).
fn bubble_max(avail: f32, avatar: bool) -> f32 {
    let room = avail - 12. - if avatar { 40. } else { 0. };
    // The 120 floor never wins over the room there is (a phone-sized column at zoom 150).
    (room * 0.85).clamp(120., MAX_BUBBLE).min((room - 1.).max(0.))  // 1: the shrink-wrapped width is one point wider than the text
}

/// The cached height of a row whose pills now take `ph`: moved by the difference from what they took when it was last laid out
/// (rows out of view are not measured again). `stored` remembers the pill height per row, only while there are pills.
fn pill_height(ui: &egui::Ui, i: usize, e: &DemoEvent, rows: &mut [f32], stored: &mut std::collections::HashMap<matrix_domain::EventId, f32>, wishes: &[matrix_desktop::Wish], members: u64, readers: usize) -> bool {
    let (matrix_domain::TimelineId::Server(id), false, false) = (&e.id.id, e.status, e.redacted) else { return false };
    let shown = reactions_of(e, wishes);
    let ph = if pills_inside(e, &shown) {
        inside_growth(ui, e, &shown, bubble_max(ui.available_width(), members > 2 && !e.outgoing), readers)
    } else {
        crate::reactions::height(ui, &shown, e.outgoing, members > 2, if pills_over_media(e) { (bubble_max(ui.available_width(), members > 2 && !e.outgoing) - 2. * PAD_X).min(crate::media_cards::column(ui.ctx())) } else { ui.available_width() }, pills_over_media(e))
    };
    let shifted = pill_shift(stored, id, ph, rows[i]);
    let moved = (shifted - rows[i]).abs() > 0.5;
    rows[i] = shifted;
    moved
}

/// Screens of history kept loaded above the reader: the next page is asked for before the top is reached.
const PRELOAD_SCREENS: f32 = 1.5;

fn near_top(offset: f32, view_h: f32) -> bool {
    offset <= PRELOAD_SCREENS * view_h
}

/// What to add to the offset so the anchor row stays where it is: how much the rows above it grew (`now`) from the space they took (`slots`; missing = a new row, none) and the line over the anchor itself.
fn compensation(slots: &[f32], now: &[f32], anchor: usize, lead_delta: f32) -> f32 {
    (0..anchor).map(|i| now.get(i).copied().unwrap_or(0.) - slots.get(i).copied().unwrap_or(0.)).sum::<f32>() + lead_delta
}

fn pill_shift(stored: &mut std::collections::HashMap<matrix_domain::EventId, f32>, id: &matrix_domain::EventId, ph: f32, row: f32) -> f32 {
    let old = stored.get(id).copied().unwrap_or(0.);
    if (ph - old).abs() <= 0.5 {
        return row;
    }
    if ph > 0. { stored.insert(id.clone(), ph); } else { stored.remove(id); }
    (row + ph - old).max(0.)
}

/// The reactions to draw under `e`: the server's with the taps of this session on their way laid over.
fn reactions_of<'a>(e: &'a DemoEvent, wishes: &[matrix_desktop::Wish]) -> std::borrow::Cow<'a, [matrix_engine::history::Reaction]> {
    #[cfg(debug_assertions)]
    if !e.status && !e.redacted && let Some(fake) = crate::reactions::fixture() {
        return fake.into();
    }
    match &e.id.id {
        matrix_domain::TimelineId::Server(id) if !wishes.is_empty() => matrix_desktop::overlay_reactions(wishes, id, &e.reactions).into(),
        _ => (&e.reactions[..]).into(),
    }
}

/// «Name (@id)» as the engine writes an ambiguous sender: the name alone and whether the id was there.
fn split_id<'a>(label: &'a str, id: &str) -> (&'a str, bool) {
    match label.strip_suffix(')').and_then(|l| l.strip_suffix(id)).and_then(|l| l.strip_suffix(" (")) {
        Some(name) if !id.is_empty() => (name, true),
        _ => (label, false),
    }
}

/// «New messages»: accent label and a thin accent line to the right edge, above the first unread row.
/// Gap over the floating date, and roughly its height: a row ending higher up is hidden behind it.
const DAY_TOP: f32 = 8.;
const DAY_UNDER: f32 = 20.;

/// The date of a day, on its own surface: the line between two days and the one held at the top while reading back.
fn day_pill(painter: &egui::Painter, day: &str, t: &DesignTokens) -> (std::sync::Arc<egui::Galley>, Vec2) {
    let galley = painter.layout_no_wrap(day.to_owned(), egui::FontId::proportional(crate::metrics::get().secondary), rgb(t.text));
    let size = galley.size() + Vec2::new(20., 6.);
    (galley, size)
}

fn paint_day_pill(painter: &egui::Painter, rect: egui::Rect, galley: std::sync::Arc<egui::Galley>, t: &DesignTokens) {
    painter.rect(rect, rect.height() / 2., rgb(t.surface), egui::Stroke::new(1., rgb(t.border)), egui::StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2., galley, rgb(t.text));
}

fn new_messages_line(ui: &mut egui::Ui, t: &DesignTokens) {
    let accent = rgb(t.accent);
    let label = i18n::t("New messages");
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.), egui::Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
    let text = ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(crate::metrics::get().secondary), accent);
    let mid = rect.center().y;
    let (from, to) = (rect.left() + 12., rect.right() - 12.);
    let line = |a: f32, b: f32| ui.painter().line_segment([egui::pos2(a, mid), egui::pos2(b, mid)], egui::Stroke::new(1., accent));
    if crate::dir::rtl() {
        ui.painter().galley(egui::pos2(to - text.size().x, mid - text.size().y / 2.), text.clone(), accent);
        line(from, to - text.size().x - 8.);
    } else {
        ui.painter().galley(egui::pos2(from, mid - text.size().y / 2.), text.clone(), accent);
        line(from + text.size().x + 8., to);
    }
}

/// Older page on top: the measured heights move with their rows, else every row takes a neighbour's height and the scroll jumps.
/// `ids` are the rows after the `head` pinned ones (a thread's root stays first while older replies arrive below it).
fn shift_for_prepend<T: PartialEq + Clone>(rows: &mut Vec<f32>, first: &mut Option<T>, ids: &[&T], head: usize) -> usize {
    let at = first.as_ref().and_then(|f| ids.iter().position(|id| *id == f)).unwrap_or(0);
    let head = head.min(rows.len());
    rows.splice(head..head, std::iter::repeat_n(GUESS, at));
    *first = ids.first().map(|id| (*id).clone());
    at
}

/// Draws the rows in view; returns the index of the first one in view, for paging back.
/// `head` is `None` for a room; in a thread it is the number of rows pinned on top (its root) and the rows gather at the bottom, beside the composer.
pub fn show(ui: &mut egui::Ui, unread: u64, events: &[DemoEvent], history: &matrix_desktop::DemoHistory, heights: &mut Heights, pictures: &Pictures, avatars: &Avatars, acts: &mut Acts, members: u64, readers: &std::collections::HashMap<usize, Vec<crate::touch_menu::Reader>>, t: &DesignTokens, jump: Option<usize>, head: Option<usize>) -> (usize, bool, Option<(matrix_domain::ScopedTimelineId, egui::Pos2)>, Option<(matrix_domain::EventId, String)>, Option<matrix_domain::EventId>) {
    // Touch: the 44 pt minimum is for buttons and fields, not for every row of the history.
    if crate::mobile::touch() {
        ui.spacing_mut().interact_size.y = egui::style::Spacing::default().interact_size.y;
    }
    // One long press per frame, and only when it lands on this list (not on a panel, a menu or a viewer above it).
    acts.press = crate::touch_menu::long_press(ui.ctx()).filter(|p| ui.clip_rect().contains(*p) && ui.ctx().layer_id_at(*p) == Some(ui.layer_id()));
    let mut menu = None;
    let mut save = None;
    let mut thread = None;
    // Heights are kept across width changes (rows in view are re-measured): clearing them to GUESS collapsed the content height and the scroll offset jumped on every resize step.
    let pinned = head.unwrap_or(0).min(events.len());
    let prepended = shift_for_prepend(&mut heights.rows, &mut heights.first, &events[pinned..].iter().map(|e| &e.id).collect::<Vec<_>>(), pinned);
    heights.rows.resize(events.len(), GUESS);
    // The rows of an album run are drawn once, on the last: the others take no space (and no gap).
    let roles = crate::media_cards::album_roles(events);
    for (r, role) in heights.rows.iter_mut().zip(&roles) {
        if *role == Role::Hidden { *r = 0.; }
    }
    let hidden = |i: usize| roles[i] == Role::Hidden;
    let jump = jump.map(|j| (j..events.len()).find(|k| !hidden(*k)).unwrap_or(j));
    // Only server ids are looked up by the callers (main.rs resolves a jump from a server id): a local echo is not pinned.
    if let Some(j) = jump && let matrix_domain::TimelineId::Server(id) = &events[j].id.id {
        heights.pin = Some((id.clone(), 0, 0));
    }
    // The reader took over (wheel, drag, touch scroll): let go.
    let key_scrolled = crate::scroll_keys::used(ui.ctx(), heights.area);
    if (key_scrolled || ui.input(|i| i.smooth_scroll_delta != Vec2::ZERO || i.pointer.is_decidedly_dragging())) && jump.is_none() {
        heights.pin = None;
    }
    // Whether the reader is the one moving the list this frame: wheel, finger or button on it, keys, a jump or «go to bottom».
    let list = ui.available_rect_before_wrap();
    let by_hand = key_scrolled || jump.is_some() || heights.pin.is_some() || heights.go_bottom
        || ui.input(|i| i.smooth_scroll_delta != Vec2::ZERO || (i.pointer.any_down() && i.pointer.press_origin().is_some_and(|p| list.contains(p))));
    let new_rows = pinned..pinned + prepended;
    let mut first = 0;
    let hide = !heights.ready && jump.is_none() && !events.is_empty();
    let mut changed = false;
    let mut area = egui::ScrollArea::vertical().auto_shrink(false);
    let mut restoring = false;
    let mut anchor_missing = false;
    // Glued to the nearest drawn row above / below.
    let above = |i: usize| i < events.len() && (0..i).rev().find(|j| !hidden(*j)).is_some_and(|p| joined(group_key(&events[p]), group_key(&events[i]), || matrix_desktop::time_fmt::starts_day(Some(events[p].timestamp_ms), events[i].timestamp_ms)));
    let below = |i: usize| (i + 1..events.len()).find(|j| !hidden(*j)).is_some_and(above);
    let top_of = |rows: &[f32], at: usize| TOP + (0..at).filter(|i| !hidden(*i)).map(|i| rows[i] + if below(i) { TIGHT } else { GAP }).sum::<f32>();
    let position = |id: &matrix_domain::EventId| events.iter().position(|e| e.id.id == matrix_domain::TimelineId::Server(id.clone()));
    let obscured = if head.is_none() && crate::mobile::phone(ui.ctx()) {
        ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::new("phone-composer-height"))).unwrap_or(0.)
    } else { 0. };
    let tail = obscured.max(GAP);
    // Under a menu an older page is taken like one above a reader who scrolled up: its rows take no space this frame and their measured height is added to the offset at the end of the frame (a guessed height would stay on the bubble once they are in view).
    let page_under_menu = !hide && prepended > 0 && acts.lift.is_some();
    let page_at_bottom = !page_under_menu && !hide && prepended > 0 && heights.at_bottom;
    if page_at_bottom {
        // An older page arrived while at the bottom: stay at the bottom (egui would paint this frame at the old offset).
        area = area.vertical_scroll_offset(top_of(&heights.rows, events.len()) + tail - ui.available_height());
    }
    if hide && let Some((id, offset)) = heights.restore.clone() {
        // Saved position: set the offset from the heights known so far, hidden, and re-set it until the rows stop changing; no event in the room yet -> bottom.
        match position(&id) {
            Some(at) => {
                let offset = if heights.restore_unread { -ui.available_height() / 4. } else { offset };
                area = area.vertical_scroll_offset((top_of(&heights.rows, at) + offset).max(0.));
                restoring = true;
            }
            None => {
                // Row not loaded yet: wait hidden at the top (so older pages get requested), never stick to the bottom.
                area = area.vertical_scroll_offset(0.);
                restoring = true;
                anchor_missing = true;
            }
        }
    }
    let pinned = heights.pin.as_ref().and_then(|(id, ..)| position(id));
    // Scrolled up (not at the bottom, not opening, not jumping): rows above the reader keep the space they had and the difference is added to the offset at the end of the frame (see below).
    let row_mode = !hide && heights.ready && (!heights.at_bottom || page_under_menu) && !heights.go_bottom && jump.is_none() && pinned.is_none() && !events.is_empty();
    let previous_lead = heights.lead.take();
    // Animated scrolling would turn the compensation into a target and stop the fling: `scroll_with_delta` on a plain area keeps the velocity.
    area = area.animated(!row_mode);
    if let Some(at) = pinned {
        // Same origin as the rows' real offsets, recomputed from the heights known this frame: the jump lands on guessed heights and the target would drift out of view as the rows above are measured.
        area = area.vertical_scroll_offset((top_of(&heights.rows, at) + heights.rows[at] / 2. - (ui.available_height() - obscured).max(0.) / 2.).max(0.));
    }
    // `at_bottom` has 200 px of slack but egui only follows the end from the exact end: re-glue by hand when new rows arrive.
    // A message menu is open: the list holds still (no fling left over from the finger, no following the end) until it closes.
    let locked = acts.lift.is_some();
    let follow = !heights.detached && follows_bottom(heights.at_bottom, events.len() > heights.len, prepended, hide || restoring || pinned.is_some());
    heights.len = events.len();
    let reglue = !locked && heights.menu_changed;
    if locked {
        // A requested offset also zeroes the velocity that the drag the menu stopped has just handed over.
        area = area.vertical_scroll_offset(heights.offset);
    }
    let go_bottom = heights.go_bottom;
    let now = std::time::Instant::now();
    let motion = crate::loading::motion(ui);
    let pane = crate::loading::pane(heights.fetch, events.len(), !hide);
    let paging = heights.paging.elapsed(pane == crate::loading::Pane::Rows && heights.fetch != crate::loading::Fetch::Done, heights.request, now);
    let mut anchor = None;
    let mut visible = Vec::new();
    let mut on_screen = Vec::new();
    let n = events.len();
    // Space each row takes this frame: its height and gap; the rows of a page that just arrived take none (they are measured and added to the offset below).
    heights.gaps.clear();
    heights.slots.clear();
    for i in 0..n {
        let gap = if hidden(i) { 0. } else if below(i) { TIGHT } else { GAP };
        heights.gaps.push(gap);
        heights.slots.push(if row_mode && new_rows.contains(&i) { 0. } else { heights.rows[i] + gap });
    }
    let mut glued = false;
    // The day of the first row under the floating date, and where the lines between days were painted.
    let mut top_ms = None;
    let day_lines = std::cell::RefCell::new(Vec::new());
    let out = area.stick_to_bottom(!restoring && pinned.is_none() && !heights.detached).show_viewport(ui, |ui, view| {
        ui.spacing_mut().item_spacing = Vec2::new(0., 0.);
        if hide {
            ui.set_invisible();
        }
        // The content ui came out wider than the viewport on a narrow column (the rows then aligned past the visible edge): lay out in the visible width.
        ui.set_max_width(ui.clip_rect().width().min(ui.available_width()));
        let mut y = TOP; // rows start below the top band: the anchor offset must be measured from the same origin as `top_of`
        let mut seen_first = false;
        if head.is_some() {
            // Few replies: no desert under them, they sit at the bottom like a chat (nothing to scroll then, so the offsets below are untouched).
            ui.add_space((view.height() - top_of(&heights.rows, events.len()) - GAP).max(0.));
        }
        // Older page on its way (or failed): ring and line in the top band, drawn again only while the band is in view.
        let band = ui.allocate_exact_size(Vec2::new(ui.available_width(), TOP), egui::Sense::hover()).0;
        if let Some(waited) = paging && !events.is_empty() && ui.is_rect_visible(band) {
            use crate::loading::{Fetch, Line};
            let (line, alpha) = if heights.fetch == Fetch::Failed { (Line::Failed, 1.) } else { let s = crate::loading::stage(waited); (Line::Busy { slow: s.slow }, s.line) };
            heights.retry |= crate::loading::status_line(ui, band, line, false, alpha, motion, t);
            if let (Line::Busy { .. }, Some(d)) = (line, crate::loading::redraw_in(waited, motion.is_none())) {
                ui.ctx().request_repaint_after(d);
            }
        }
        if let Some(link) = acts.previous.clone().filter(|_| ui.is_rect_visible(band)) {
            // One line in the fixed band: the state from the reading side, the button at the far end.
            ui.scope_builder(egui::UiBuilder::new().max_rect(band.shrink2(Vec2::new(12., 0.))).layout(crate::dir::row_rev(Align::Center)), |ui| {
                let label = crate::icons::with_label(crate::icons::Icon::ArrowUp, i18n::t("Previous room"));
                acts.open_previous |= ui.add_enabled(!link.busy, egui::Button::new(label).frame(false)).clicked();
                if let Some(line) = link.line {
                    let color = if link.failed { ui.visuals().error_fg_color } else { ui.visuals().weak_text_color() };
                    ui.with_layout(crate::dir::row(Align::Center), |ui| ui.add(egui::Label::new(RichText::new(line).color(color)).truncate()));
                }
            });
        }
        // The anchor: the first row not entirely above the view (a page that just arrived does not count: the reader stays on the row they were on).
        let mut above_n = 0;
        if row_mode {
            let mut top = TOP;
            while above_n < n && top + heights.slots[above_n] <= view.min.y {
                top += heights.slots[above_n];
                above_n += 1;
            }
            if prepended > 0 {
                above_n = above_n.max(new_rows.end);
            }
            above_n = above_n.min(n - 1);
        }
        let mut lead_delta = 0.;
        // One row, drawn into `ui` where the cursor is; returns the painted height and that of the date and «New messages» lines over the bubble.
        let mut draw = |ui: &mut egui::Ui, i: usize, e: &DemoEvent, acts: &mut Acts, lead_slot: Option<f32>| {
        let top = ui.cursor().top();
        // An album is drawn on its last row only: the lines over it speak for every row of the run.
        let start = if let Role::Leader(start) = roles[i] { start } else { i };
        let divider = heights.divider.as_ref().is_some_and(|d| events[start..=i].iter().any(|e| matches!(&e.id.id, matrix_domain::TimelineId::Server(id) if id == d)));
        let day = history.day_separator(start);
        let paint_lead = |ui: &mut egui::Ui| {
            if divider { new_messages_line(ui, t); }
            if let Some(day) = day.as_deref() {
                ui.add_space(8.);
                let (galley, size) = day_pill(ui.painter(), day, t);
                let (rect, resp) = ui.vertical_centered(|ui| ui.allocate_exact_size(size, egui::Sense::hover())).inner;
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, day));
                paint_day_pill(ui.painter(), rect, galley, t);
                day_lines.borrow_mut().push((rect, day.to_owned()));
                ui.add_space(8.);
            }
            ui.cursor().top() - top
        };
        // On the anchor the lines keep the space they had this frame (like the rows above it): the difference goes to the offset.
        let lead = if let Some(slot) = lead_slot {
            let lead = if divider || day.is_some() {
                let rect = ui.available_rect_before_wrap();
                let clip = egui::Rect::from_min_size(rect.min, Vec2::new(rect.width(), slot)).intersect(ui.clip_rect());
                let mut child = ui.new_child(egui::UiBuilder::new().id_salt("anchor lead").max_rect(rect).layout(*ui.layout()));
                child.set_clip_rect(clip);
                paint_lead(&mut child)
            } else { 0. };
            ui.add_space(slot);
            lead
        } else { paint_lead(ui) };
        // Sender name on the first bubble of a group; deleted rows (no bubble) keep the name rule of the history.
        let album_of = |i: usize| if let Role::Leader(start) = roles[i] { &events[start..=i] } else { &[][..] };
        let label = if e.redacted { history.sender_label(i, members) } else { (members > 2 && !e.outgoing && !above(i)).then(|| e.sender.as_ref().map(|s| s.name.clone().unwrap_or_else(|| s.id.clone()))).flatten() };
        #[cfg(debug_assertions)]
        let hooked = head.is_none() && heights.ready && !hide && debug_press(i, events.len());
        #[cfg(debug_assertions)]
        if hooked {
            acts.lift = Some((e.id.clone(), 0.));
        }
        // The lifted copy below stands in for the bubble (it may have risen): the original keeps its space and is not drawn, so there is no double under the scrim.
        let lifted = acts.lift.as_ref().is_some_and(|(id, _)| *id == e.id);
        let (opened, wants_save, wants_thread) = contained(ui, |ui| {
            if lifted { ui.set_invisible(); }
            row(ui, e, pictures, avatars, acts, label.as_deref(), (above(i), below(i)), members > 2, album_of(i), readers.get(&i).map_or(&[][..], Vec::as_slice), t)
        });
        #[cfg(debug_assertions)]
        let opened = if hooked {
            // GNOBBI_DEBUG_MENU_DESKTOP: the right-click menu at the bubble instead of the long-press one.
            acts.held = acts.lift_rect;
            acts.by_click = matrix_desktop::hooks::var_os("GNOBBI_DEBUG_MENU_DESKTOP").is_some();
            acts.lift_rect.map(|r| r.center())
        } else { opened };
        // Touch menu: the same row once more on a layer above the dimmed chat, where the bubble already is (the menu scales that layer); taps go through it.
        if let Some(lift) = acts.lift.clone().filter(|(id, _)| *id == e.id) && let Some(rect) = acts.lift_rect {
            let (style, line) = (ui.style().clone(), ui.max_rect());
            egui::Area::new(crate::touch_menu::lift_layer().id).order(egui::Order::Foreground).fixed_pos(egui::pos2(line.left(), rect.top())).constrain(false).interactable(false).show(ui.ctx(), |ui| {
            ui.set_style(style);
            // Risen by the block's room: cut at the timeline's edge, where the original would have been.
            if let Some(clip) = ui.ctx().data(|d| d.get_temp::<Option<egui::Rect>>(crate::touch_menu::lift_clip_id())).flatten() { ui.set_clip_rect(clip.intersect(ui.clip_rect())); }
            ui.set_min_width(line.width());
            ui.set_max_width(line.width());
            let mut inert = Acts { #[cfg(feature = "stt-whisper")] speech: acts.speech.frame(), #[cfg(feature = "mt-local")] translate: acts.translate.frame(), now_playing: acts.now_playing.clone(), lift: Some(lift), wishes: acts.wishes.clone(), ..Default::default() };
            row(ui, e, pictures, avatars, &mut inert, label.as_deref(), (above(i), below(i)), members > 2, album_of(i), readers.get(&i).map_or(&[][..], Vec::as_slice), t);
            });
        }
        if let (true, matrix_domain::TimelineId::Server(id)) = (wants_thread, &e.id.id) {
            thread = Some(id.clone());
        }
        if let Some(pos) = opened {
            menu = Some((e.id.clone(), pos));
        }
        if let (true, matrix_domain::TimelineId::Server(id), Some(name)) = (wants_save, &e.id.id, &e.attachment_name) {
            save = Some((id.clone(), name.clone()));
        }
            let measured = ui.cursor().top() - top;
            if jump == Some(i) {
                let rect = egui::Rect::from_min_max(egui::pos2(ui.min_rect().left(), top), egui::pos2(ui.min_rect().right(), ui.cursor().top()));
                ui.scroll_to_rect(rect.translate(Vec2::new(0., obscured.min(view.height()) / 2.)), Some(Align::Center));
            }
            (measured, lead)
        };
        for (i, e) in events.iter().enumerate() {
            if hidden(i) { continue; }
            let gap = heights.gaps[i];
            // Reactions change the row's height wherever it is (rows out of view are not drawn); above the reader the difference goes to the offset below.
            changed |= pill_height(ui, i, e, &mut heights.rows, &mut heights.pills, &acts.wishes, members, readers.get(&i).map_or(0, Vec::len));
            if i < above_n {
                // Above the reader: it keeps the space it had (clipped) and a different height is made up for in the offset at the end of the frame.
                let slot = heights.slots[i];
                if y + slot >= view.min.y - 400. {
                    let clip = egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), slot)).intersect(ui.clip_rect());
                    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("above", i)).max_rect(ui.available_rect_before_wrap()).layout(*ui.layout()));
                    child.set_clip_rect(clip);
                    heights.rows[i] = draw(&mut child, i, e, acts, None).0;
                }
                ui.add_space(slot);
                y += slot;
                continue;
            }
            let h = heights.rows[i];
            // Out of the band (400 px around the view) a row is only space; it is measured when it comes in.
            let painted = if jump != Some(i) && (y + h < view.min.y - 400. || y > view.max.y + 400.) {
                ui.add_space(h + gap);
                h
            } else {
                let anchor_id = match &e.id.id {
                    matrix_domain::TimelineId::Server(id) if row_mode && i == above_n => Some(id),
                    _ => None,
                };
                let lead_slot = previous_lead.as_ref().and_then(|(id, lead)| (Some(id) == anchor_id).then_some(*lead));
                let (painted, lead) = draw(ui, i, e, acts, lead_slot);
                let delta = lead - lead_slot.unwrap_or(lead);
                if let Some(id) = anchor_id {
                    lead_delta = delta;
                    heights.lead = Some((id.clone(), lead));
                }
                changed |= (painted + delta - h).abs() > 0.5;
                heights.rows[i] = painted + delta;
                ui.add_space(gap);
                painted
            };
            if !seen_first && y + h >= view.min.y {
                first = i;
                seen_first = true;
                anchor = Some((i, view.min.y - y));
            }
            if heights.ready && !hide && y + h > view.min.y && y + h <= view.max.y - obscured && let matrix_domain::TimelineId::Server(id) = &e.id.id {
                visible.push((i, id.clone()));
            }
            if heights.ready && !hide && y + h > view.min.y && y < view.max.y {
                let from = if let Role::Leader(start) = roles[i] { start } else { i };
                on_screen.extend(events[from..=i].iter().filter_map(|e| if let matrix_domain::TimelineId::Server(id) = &e.id.id { Some(id.clone()) } else { None }));
            }
            y += painted + gap;
            if top_ms.is_none() && ui.cursor().top() > ui.clip_rect().top() + DAY_TOP + DAY_UNDER {
                top_ms = Some(events[if let Role::Leader(start) = roles[i] { start } else { i }].timestamp_ms);
            }
        }
        ui.add_space(tail);
        if row_mode {
            heights.tops.clear();
            heights.tops.extend((0..above_n).map(|i| heights.rows[i] + heights.gaps[i]));
            let comp = compensation(&heights.slots, &heights.tops, above_n, lead_delta);
            if comp.abs() > 0.5 {
                // The room for the offset to grow into this frame; the fling keeps its speed (the area is not animated).
                ui.add_space(comp.max(0.));
                ui.scroll_with_delta(Vec2::new(0., -comp));
            }
        } else if pinned.is_none() && !heights.detached && (go_bottom || follow || reglue || heights.gluing || (changed && heights.at_bottom && !hide && !restoring)) {
            ui.scroll_to_cursor(Some(Align::BOTTOM));
            glued = true;
        }
    });
    heights.area = Some(out.id);
    heights.visible = visible;
    heights.on_screen = on_screen;
    if let Some((_, frames, still)) = &mut heights.pin {
        (*frames, *still) = (*frames + 1, if changed { 0 } else { *still + 1 });
        if *still >= 3 || *frames >= 60 { heights.pin = None; }
    }
    // The offset is corrected at the start of the next frame: ask for it, or the loop sleeps with the target off screen.
    if heights.pin.is_some() { ui.ctx().request_repaint(); }
    // Nothing to read yet: ghosts while it loads, else «empty» or the failure with its retry.
    let waited = heights.opening.elapsed(pane == crate::loading::Pane::Loading, 0, now).unwrap_or_default();
    heights.retry |= crate::loading::pane_overlay(ui, out.inner_rect, crate::chat_background(t), pane, waited, 20., motion, t);
    if crate::loading::debug_hold(false) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    }
    acts.view = Some(out.inner_rect);
    if heights.watching {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
    }
    let offset = out.state.clamped_offset().y;
    // The offset also changes by itself (older page, new message, growing row, keyboard). What the reader started keeps counting
    // while it goes on (fling, animated jump).
    acts.scrolled = (offset - heights.offset).abs() > 0.5 && (by_hand || heights.by_hand);
    heights.by_hand = by_hand || acts.scrolled;
    heights.offset = offset;
    // Frozen under a menu: whatever changes meanwhile is settled by the glue back to the end when it closes.
    let end_gap = out.content_size.y - (out.state.offset().y + out.inner_rect.height());
    if locked { heights.menu_changed |= (end_gap - heights.end_gap).abs() > 0.5; } else { (heights.end_gap, heights.menu_changed) = (end_gap, false); }
    let near_end = end_gap <= matrix_engine::receipts::ReadVisibility::NEAR_BOTTOM_PX;
    if !locked {
        // The glue is animated and the rows below the band are only guessed: until the end is reached, a gap taller than the slack is not «scrolled up».
        let took_over = key_scrolled || ui.input(|i| i.smooth_scroll_delta != Vec2::ZERO || i.pointer.is_decidedly_dragging());
        heights.gluing = (heights.gluing || glued) && !near_end && !took_over && !hide && pinned.is_none() && jump.is_none();
        heights.at_bottom = near_end || heights.gluing;
    } else {
        heights.gluing = false;
    }
    if hide {
        heights.passes += 1;
        heights.ready = !anchor_missing && open_done(changed, heights.at_bottom || restoring, heights.passes);
        if !heights.ready {
            if anchor_missing { heights.passes = 0; }
            ui.ctx().request_repaint();
        } else {
            heights.restore = None;
        }
    }
    if heights.ready {
        heights.pos = anchor.filter(|_| !heights.at_bottom).and_then(|(i, off)| match &events[i].id.id {
            matrix_domain::TimelineId::Server(id) => Some((id.clone(), off.max(0.))),
            _ => None,
        });
    }
    if heights.at_bottom && !heights.detached {
        heights.go_bottom = false;
    } else if heights.ready && !events.is_empty() {
        // Scrolled back: the day being read stays written at the top, unless its own line is in view.
        // Spoken by the lines between days: this copy is paint only.
        if let Some(ms) = top_ms {
            let painter = ui.painter().with_clip_rect(out.inner_rect);
            let day = matrix_desktop::time_fmt::day_label(ms);
            let (galley, size) = day_pill(&painter, &day, t);
            let rect = egui::Rect::from_min_size(egui::pos2(out.inner_rect.center().x - size.x / 2., out.inner_rect.top() + DAY_TOP), size);
            // Not over another line, nor twice when the day's own line is in view (start of the history).
            if !day_lines.borrow().iter().any(|(line, of)| line.intersects(rect) || (*of == day && line.intersects(out.inner_rect))) {
                paint_day_pill(&painter, rect, galley, t);
            }
        }
        // Round button, bottom right above the composer: more to read below. No text; the screen-reader name is the only label.
        let c = crate::dir::flip_pos(out.inner_rect, out.inner_rect.right_bottom() - Vec2::new(36., 36. + obscured));
        let resp = ui.interact(egui::Rect::from_center_size(c, Vec2::splat(40.)), ui.id().with("to-bottom"), egui::Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, i18n::t("Go to bottom")));
        let ink = if resp.hovered() { ui.visuals().strong_text_color() } else { rgb(t.secondary) };
        ui.painter().circle(c, 20., rgb(t.surface), egui::Stroke::new(1., rgb(t.border)));
        crate::icons::paint(ui.painter(), c, crate::icons::Icon::ArrowDown, false, crate::metrics::get().icon + 2., ink);
        if unread > 0 {
            super::list::badge(ui, c - Vec2::new(0., 26.), unread, t);
        }
        if resp.clicked() {
            if heights.detached { heights.to_live = true; } else { heights.go_bottom = true; }
            heights.pin = None;
            ui.ctx().request_repaint();
        }
    }
    // «Next unread thread», over «go to bottom» while that one is there.
    let above = !(heights.at_bottom && !heights.detached) && heights.ready && !events.is_empty();
    acts.next_thread = crate::thread_list::float(ui, out.inner_rect, obscured, above, acts.threads, t);
    (first, near_top(out.state.offset().y, out.inner_rect.height()), menu, save, thread)
}

#[cfg(test)]
mod open_tests {
    use super::{open_done, ScrollMemory};

    #[test]
    fn groups_break_on_sender_time_day_status_and_deleted_rows() {
        use super::{joined, GroupKey};
        const MIN: u64 = 60_000;
        // Row i is glued above / below; a day separator stands above the rows listed in `days`.
        let shape = |rows: &[GroupKey], days: &[usize]| {
            let glued = |i: usize| i > 0 && i < rows.len() && joined(rows[i - 1], rows[i], || days.contains(&i));
            (0..rows.len()).map(|i| (glued(i), glued(i + 1))).collect::<Vec<_>>()
        };
        let (first, middle, last, single) = ((false, true), (true, true), (true, false), (false, false));
        let (anna, bruno) = (Some("@a:x"), Some("@b:x"));
        // Three from Anna (the third still inside the window), another sender, an own pair, Anna again, then Anna after the window.
        let rows = [(anna, 0, true), (anna, MIN, true), (anna, 11 * MIN, true), (bruno, 11 * MIN, true), (None, 12 * MIN, true), (None, 12 * MIN, true), (anna, 13 * MIN, true), (anna, 24 * MIN, true)];
        assert_eq!(shape(&rows, &[]), [first, middle, last, single, first, last, single, single]);
        // A status or deleted row (no bubble) breaks the group on both sides.
        assert_eq!(shape(&[(anna, 0, true), (anna, 1, false), (anna, 2, true)], &[]), [single, single, single]);
        // A day separator breaks it; an incoming row without a sender never joins.
        assert_eq!(shape(&[(anna, 0, true), (anna, 1, true), (anna, 2, true)], &[1]), [single, first, last]);
        assert_eq!(shape(&[(Some(""), 0, true), (Some(""), 1, true)], &[]), [single, single]);
    }

    #[test]
    fn scroll_memory_roundtrips_and_reports_changes() {
        let mut m = ScrollMemory::default();
        let ev = |s: &str| matrix_domain::EventId::new(s);
        assert!(m.set("!a:x", Some((ev("$1"), 12.4))));
        assert!(!m.set("!a:x", Some((ev("$1"), 12.4))));
        assert!(m.set("!b:x", None));
        let back = ScrollMemory::from_json(&m.to_json());
        assert_eq!(back.get("!a:x"), Some((ev("$1"), 12.)));
        assert_eq!(back.get("!b:x"), None);
        assert_eq!(back.get("!c:x"), None);
        assert!(ScrollMemory::from_json("not json").0.is_empty());
        assert_eq!(ScrollMemory::from_json(r#"{"!a:x":{"at_bottom":false}}"#).get("!a:x"), None);
    }

    #[test]
    fn waits_for_stable_bottom() {
        assert!(!open_done(true, true, 1));
        assert!(!open_done(false, false, 1));
        assert!(open_done(false, true, 2));
        assert!(open_done(true, false, 8));
    }
}

#[cfg(test)]
mod scroll_tests;
#[cfg(test)]
mod design_tests;
