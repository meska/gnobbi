//! How far past a narrow column each kind of row reaches. Fixture for the «timeline grows» reports.
//! `cargo test -p matrix-desktop --bin gnobbi timeline_width -- --ignored --nocapture`
//! The live twin (real app, Synapse or Tuwunel) is the room seed `timeline-width-seed.py`.
use super::*;
use egui::{Pos2, RawInput, Rect, vec2};
use matrix_engine::history::{HistorySender, MediaKind, Reaction, ReplyRef, ReplyState, ThreadInfo};
use matrix_engine::rich_text::{MentionKind, MentionSpan, Style, StyleSpan};

const WIDE: &str = "supercalifragilistichespiralidosocondominiolunghissimosenzaspazisupercalifragilistichespiralidoso";

fn sender(name: &str) -> HistorySender {
    HistorySender { id: "@meska:mecomsrl.com".into(), name: Some(name.into()), avatar: None }
}

fn base(id: &str, text: &str, outgoing: bool) -> DemoEvent {
    let mut e = test_media(id, MediaKind::Image, "Image", None);
    e.media = None;
    e.text = text.into();
    e.outgoing = outgoing;
    e.time = "12:34".into();
    e.sender = (!outgoing).then(|| sender("Marco"));
    e
}

fn with_media(mut e: DemoEvent, kind: MediaKind, label: &str, dims: Option<(u32, u32)>, name: &str) -> DemoEvent {
    e.media = test_media("$m", kind, label, None).media;
    e.media.as_mut().unwrap().dims = dims;
    e.attachment_name = Some(name.into());
    e.attachment_size = Some(123_456_789);
    e
}

/// The candidates of the report, each as (name, event).
fn candidates() -> Vec<(&'static str, DemoEvent)> {
    let fix = |acc| matrix_domain::Fix::new(45.573544, 11.930632, acc).unwrap();
    let url = format!("https://example.invalid/{WIDE}/{WIDE}?q={WIDE}");
    let mention = "Marco (@meska:mecomsrl.com)";
    let mut out: Vec<(&'static str, DemoEvent)> = Vec::new();
    let mut add = |n, e| out.push((n, e));
    for outgoing in [true, false] {
        let t = |s: &str| base("$c", s, outgoing);
        let tag = |a: &'static str, b: &'static str| if outgoing { a } else { b };
        add(tag("out short", "in short"), t("ciao"));
        let mut e = t(""); e.location = Some(fix(Some(8.))); add(tag("out location ±8", "in location ±8"), e);
        let mut e = t(""); e.location = Some(fix(None)); add(tag("out location", "in location"), e);
        let mut e = t("Camposampiero, via con un nome lunghissimo 12345, Padova, Veneto, Italia"); e.location = Some(fix(Some(8.))); add(tag("out location named", "in location named"), e);
        add(tag("out sticker", "in sticker"), with_media(t(""), MediaKind::Image, "Sticker", Some((512, 512)), "s.webp"));
        add(tag("out long word", "in long word"), t(WIDE));
        add(tag("out long url", "in long url"), t(&url));
        let text = format!("{mention} guarda qui");
        let mut e = t(&text); e.mentions = vec![MentionSpan { range: 0..mention.len(), kind: MentionKind::User { sender: sender(mention), me: false } }]; add(tag("out mention long id", "in mention long id"), e);
        let long_mention = format!("Marco (@{WIDE}:{WIDE}.example)");
        let mut e = t(&long_mention); e.mentions = vec![MentionSpan { range: 0..long_mention.len(), kind: MentionKind::User { sender: sender(&long_mention), me: false } }]; add(tag("out mention huge id", "in mention huge id"), e);
        add(tag("out text with mxid, no pill", "in text with mxid, no pill"), t(&format!("{mention} ci vediamo domani alle nove davanti al solito bar, porta i documenti")));
        add(tag("out image huge dims", "in image huge dims"), with_media(t(""), MediaKind::Image, "Image", Some((100_000, 10)), "a.png"));
        add(tag("out image no dims", "in image no dims"), with_media(t(""), MediaKind::Image, "Image", None, "a.png"));
        add(tag("out video huge dims", "in video huge dims"), with_media(t(""), MediaKind::Video, "Video", Some((100_000, 10)), "a.mp4"));
        add(tag("out file long name", "in file long name"), with_media(t(""), MediaKind::File, "File", None, &format!("{WIDE}.pdf")));
        let code = format!("fn main() {{ println!(\"{WIDE}\"); }}\n    let x = 1;                                                                                                   // fine");
        let mut e = t(&code); e.styles = vec![StyleSpan { range: 0..code.len(), style: Style::Code }]; add(tag("out code block", "in code block"), e);
        let quote = format!("| colonna | {WIDE} |\ncitazione {WIDE}");
        let mut e = t(&quote); e.styles = vec![StyleSpan { range: 0..quote.len(), style: Style::Quote }]; add(tag("out table/quote", "in table/quote"), e);
        add(tag("out long formatted", "in long formatted"), t(&"testo lungo e formattato con molte parole ".repeat(20)));
        let mut e = t("risposta"); e.reply_to = Some(ReplyRef { event_id: matrix_domain::EventId::new("$q"), author: Some(mention.repeat(4)), preview: Some(url.clone()), placeholder: false, state: ReplyState::Resolved }); add(tag("out reply", "in reply"), e);
        let mut e = t("root"); e.thread = Some(ThreadInfo { num_replies: Some(1234), latest_sender: Some(sender(mention)), unread: 500, mentions: 500 }); add(tag("out thread", "in thread"), e);
        let mut e = t("inoltrato"); e.forwarded = true; add(tag("out forwarded", "in forwarded"), e);
        let mut e = t("ok"); e.reactions = ["👍", "❤️", "😂", "🎉", "🔥", "😮", "😢", "🙏", "👏", "🤔", "👀", "💯"].map(|k| Reaction { key: k.into(), count: 3, senders: Vec::new(), mine: false, pending: false }).into(); add(tag("out reactions 12", "in reactions 12"), e);
        let mut e = t("ok"); e.reactions = vec![Reaction { key: WIDE.into(), count: 3, senders: Vec::new(), mine: false, pending: false }]; add(tag("out reaction long key", "in reaction long key"), e);
        let mut e = t("Domanda lunga: dove andiamo a mangiare stasera con tutti quanti?"); e.poll = Some(matrix_domain::Poll { question: e.text.clone(), answers: vec![matrix_domain::PollAnswer { id: "a".into(), text: WIDE.into(), votes: 1, own: false, voted_by: Vec::new() }], max_selections: 1, multiple: false, disclosed: true, ended: false, voters: 1, can_end: true }); add(tag("out poll", "in poll"), e);
        add(tag("out image tall dims", "in image tall dims"), with_media(t(""), MediaKind::Image, "Image", Some((10, 100_000)), "a.png"));
        add(tag("out image zero dims", "in image zero dims"), with_media(t(""), MediaKind::Image, "Image", Some((0, 0)), "a.png"));
        let mut e = t(""); e.redacted = true; e.sender = Some(sender(&mention.repeat(3))); add(tag("out redacted", "in redacted"), e);
    }
    let mut e = base("$c", &format!("{WIDE} è entrato"), false); e.status = true; add("status", e);
    out
}

/// `rows` drawn one under the other in a column `width` wide, as `show` lays them: for each, how far past the column the
/// content ui has grown once it is drawn. `tex`: size of the loaded thumbnail of every picture (None: not loaded yet).
fn growth(rows: &[&DemoEvent], width: f32, label: Option<&str>, tex: Option<[usize; 2]>) -> Vec<f32> {
    let ctx = crate::icons::test_context();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
    let mut pictures = Pictures::new();
    if let Some(size) = tex {
        for e in rows {
            if let matrix_domain::TimelineId::Server(id) = &e.id.id {
                pictures.insert(id.clone(), ctx.load_texture(id.as_str(), egui::ColorImage::filled(size, egui::Color32::GRAY), Default::default()));
            }
        }
    }
    let mut grown = Vec::new();
    for _ in 0..5 {
        let mut out = ctx.run_ui(RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 2000.))), ..Default::default() }, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, _| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                ui.set_max_width(ui.clip_rect().width().min(ui.available_width()));
                let column = ui.max_rect();
                grown = rows.iter().map(|e| {
                    row(ui, e, &pictures, &Default::default(), &mut Acts::default(), label, (false, false), true, &[], &[], &matrix_desktop::DARK);
                    (ui.min_rect().right() - column.right()).max(column.left() - ui.min_rect().left())
                }).collect();
            });
        });
        out.textures_delta.clear();
    }
    grown
}

#[test]
fn timeline_width_per_candidate() {
    let mut bad = Vec::new();
    for (name, e) in candidates() {
        for label in [None, Some("Marco (@meska:mecomsrl.com)")] {
            if label.is_some() && e.outgoing { continue; }
            // 157: a 1280 window at zoom 150 with the info panel open.
            for width in [157., 300., 464., 535., 700.] {
                let grown = growth(&[&e], width, label, Some([800, 600]))[0];
                if grown > 0.5 { bad.push(format!("{name} label={} column {width}: {grown:+.0}", label.is_some() as u8)); }
            }
        }
    }
    assert!(bad.is_empty(), "rows wider than the column:\n{}", bad.join("\n"));
}

/// Whatever a row does, the rows below are laid out in the real column.
#[test]
fn an_overflowing_row_does_not_widen_the_column() {
    let ctx = crate::icons::test_context();
    let mut widths = (0., 0.);
    let mut out = ctx.run_ui(RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400., 400.))), ..Default::default() }, |ui| {
        widths.0 = ui.available_width();
        contained(ui, |ui| { ui.allocate_exact_size(vec2(900., 10.), egui::Sense::hover()); });
        widths.1 = ui.available_width();
    });
    out.textures_delta.clear();
    assert_eq!(widths.0, widths.1);
}

/// An own picture with a caption longer than the picture is wide: the caption is wrapped at the bubble's text width, then
/// the bubble is narrowed to 320 pt, so the text sticks out and every row below is laid out in the wider column.
#[test]
fn captioned_picture_stays_inside_the_column() {
    let caption = "Marco (@meska:mecomsrl.com) questa è la foto del cancello di stamattina, guarda bene il lato destro e dimmi se va bene così prima che chiami il fabbro per il preventivo";
    let mut bad = Vec::new();
    for (outgoing, reacted) in [(true, false), (false, false), (true, true), (false, true)] {
        let rows: Vec<DemoEvent> = ["$p1", "$p2", "$p3"].iter().map(|id| {
            let mut e = with_media(base(id, caption, outgoing), MediaKind::Image, "Image", Some((800, 600)), "p.png");
            if reacted { e.reactions = vec![Reaction { key: "👍".into(), count: 3, senders: Vec::new(), mine: false, pending: false }]; }
            e
        }).collect();
        let rows: Vec<&DemoEvent> = rows.iter().collect();
        for width in [300., 464., 535., 700.] {
            let grown = growth(&rows, width, None, Some([800, 600]));
            println!("column {width} outgoing={outgoing} reacted={reacted}: grown by {grown:?} after 1, 2, 3 captioned pictures");
            if grown.iter().any(|g| *g > 0.5) { bad.push((width, outgoing, reacted, grown)); }
        }
    }
    assert!(bad.is_empty(), "the column grew: {bad:?}");
}

/// Every candidate in one real timeline, drawn by `show`: two days, each with a position (with and without accuracy), and
/// captioned pictures in between. The history only supplies the dates and names; `show` draws `events`.
struct Room {
    events: Vec<DemoEvent>,
    history: matrix_desktop::DemoHistory,
    ctx: egui::Context,
    heights: Heights,
    pictures: Pictures,
    time: f64,
    theme: matrix_desktop::DesignTokens,
}

/// One frame of the room: the column it was drawn in and the rectangles of the own bubbles, texts and day lines painted.
struct Painted {
    column: Rect,
    bubbles: Vec<Rect>,
    texts: Vec<(String, Rect)>,
    fills: Vec<(egui::Color32, Rect)>,
}

const DAY_MS: u64 = 86_400_000;

impl Room {
    fn new(loaded: bool) -> Self {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let caption = "Marco (@meska:mecomsrl.com) questa è la foto del cancello di stamattina, guarda bene il lato destro e dimmi se va bene così";
        let mut events = Vec::new();
        let mut second = 0;
        for (day, accuracy) in [(0, Some(8.)), (1, None)] {
            second = events.len();
            let mut e = base("", "", true);
            e.location = matrix_domain::Fix::new(45.573544, 11.930632, accuracy);
            events.push(e);
            events.extend(candidates().into_iter().skip(day).step_by(2).map(|c| c.1));
            events.push(with_media(base("", caption, true), MediaKind::Image, "Image", Some((800, 600)), "p.png"));
        }
        let mut pictures = Pictures::new();
        let mut history = matrix_desktop::DemoHistory::new(events[0].id.scope.clone(), 0);
        let mut rows = Vec::new();
        for (i, e) in events.iter_mut().enumerate() {
            let id = matrix_domain::EventId::new(format!("$w{i}:fixture.invalid"));
            e.id.id = matrix_domain::TimelineId::Server(id.clone());
            e.timestamp_ms = 1_790_000_000_000 + if i < second { 0 } else { 3 * DAY_MS } + i as u64;
            if loaded && e.media.is_some() {
                pictures.insert(id.clone(), ctx.load_texture(id.as_str(), egui::ColorImage::filled([800, 600], egui::Color32::GRAY), Default::default()));
            }
            rows.push(matrix_engine::history::HistoryEvent {
                forwarded: false, poll: None, location: None, redacted: false, event_id: id, body: "x".into(), outgoing: e.outgoing, timestamp_ms: e.timestamp_ms,
                sender: HistorySender::new("@anna:fixture.invalid", Some("Anna")), video: None, audio: None, styles: Vec::new(), mentions: Vec::new(),
                highlighted: false, thread_root: None, reply_to: None, status: false, status_row: None, thread: None, reactions: Vec::new(), utd: false,
                attachment_name: None, attachment_size: None, media: None,
            });
        }
        history.prepend_server(rows);
        Room { events, history, ctx, heights: Heights::default(), pictures, time: 0., theme: matrix_desktop::DARK }
    }

    /// One frame of a `window` wide screen with side panels `list` and `info` wide, as the app lays out its three columns.
    fn frame(&mut self, window: egui::Vec2, list: f32, info: f32, wheel: f32) -> Painted {
        self.time += 0.05;
        let mut input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, window)), time: Some(self.time), ..Default::default() };
        if wheel != 0. {
            input.events.push(egui::Event::PointerMoved(Pos2::new(list + 100., window.y / 2.)));
            input.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0., wheel), modifiers: Default::default(), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel });
        }
        let mut column = Rect::NOTHING;
        let mut out = self.ctx.run_ui(input, |ui| {
            egui::Panel::left("list").exact_size(list).resizable(false).frame(egui::Frame::NONE).show(ui, |_| {});
            if info > 0. {
                egui::Panel::right("info").exact_size(info).resizable(false).frame(egui::Frame::NONE).show(ui, |_| {});
            }
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                column = ui.max_rect();
                super::show(ui, 0, &self.events, &self.history, &mut self.heights, &self.pictures, &Default::default(), &mut Acts::default(), 3, &Default::default(), &self.theme, None, None);
            });
        });
        out.textures_delta.clear();
        let mut painted = Painted { column, bubbles: Vec::new(), texts: Vec::new(), fills: Vec::new() };
        fn walk(s: &egui::Shape, into: &mut Painted) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                egui::Shape::Rect(r) => {
                    into.fills.push((r.fill, r.rect));
                    if r.fill == crate::list::rgb(matrix_desktop::DARK.outgoing) { into.bubbles.push(r.rect); }
                }
                egui::Shape::Text(t) => into.texts.push((t.galley.text().to_owned(), t.galley.rect.translate(t.pos.to_vec2()))),
                _ => {}
            }
        }
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut painted));
        painted
    }

    /// Settles the layout, then wheels up to the top and back down, checking every frame: no own bubble or text past the
    /// column, the day lines centred on it. Returns the column width and how far the own bubbles reach from its right edge.
    fn sweep(&mut self, window: egui::Vec2, list: f32, info: f32) -> (f32, f32) {
        for _ in 0..8 {
            self.frame(window, list, info, 0.);
        }
        let days: Vec<String> = (0..self.events.len()).filter_map(|i| self.history.day_separator(i)).collect();
        assert_eq!(days.len(), 2, "the fixture spans two days");
        let (mut reach, mut seen, mut bubbles, mut width) = (f32::MIN, std::collections::HashSet::new(), 0, 0.);
        for wheel in std::iter::repeat_n(150., 200).chain(std::iter::repeat_n(-150., 200)) {
            let p = self.frame(window, list, info, wheel);
            width = p.column.width();
            for b in &p.bubbles {
                assert!(b.left() >= p.column.left() - 0.5 && b.right() <= p.column.right() + 0.5, "own bubble {b:?} outside column {:?}", p.column);
                reach = reach.max(b.right() - p.column.right());
                bubbles += 1;
            }
            for (text, r) in p.texts.iter().filter(|(_, r)| r.center().x > p.column.left() && r.center().x < window.x - info) {
                assert!(r.right() <= p.column.right() + 0.5, "text {text:?} {r:?} past column {:?}", p.column);
                if let Some(day) = days.iter().find(|d| *d == text) {
                    assert!((r.center().x - p.column.center().x).abs() <= 1., "day {day} centred at {} in column {:?}", r.center().x, p.column);
                    seen.insert(day.clone());
                }
            }
        }
        assert!(bubbles > 0, "no own bubble painted");
        assert_eq!(seen.len(), days.len(), "both day lines were scrolled into view");
        (width, reach)
    }
}

/// Column, scrolling, window resize and info panel: the own bubbles stay inside the real column and come back to the same place.
#[test]
fn the_shown_timeline_stays_in_its_column_through_scroll_resize_and_info_panel() {
    for loaded in [true, false] {
        let mut room = Room::new(loaded);
        let mut reaches = Vec::new();
        // window, room list, info panel (0 = closed)
        for (window, list, info) in [(1160., 300., 325.), (1160., 300., 0.), (1600., 300., 325.), (772., 300., 0.), (436., 0., 0.), (1160., 300., 325.)] {
            let (width, reach) = room.sweep(vec2(window, 800.), list, info);
            println!("loaded={loaded} window {window} info {info}: column {width}, own bubbles end {reach:+.1} from its right edge");
            assert_eq!(width, window - list - info);
            reaches.push(reach);
        }
        // Same window and panels again after scrolling, resizing and toggling the panel: same place as the first time.
        assert!((reaches[5] - reaches[0]).abs() <= 0.5, "right margin changed: {reaches:?}");
    }
}

/// A long status line wraps inside the column, away from both edges; it is never cut.
#[test]
fn a_long_status_line_wraps_with_a_margin() {
    let line = "Marco ha cambiato l'argomento della stanza in «Ricette, spesa e turni della settimana per tutto il condominio»";
    let mut e = base("$c", line, false);
    e.status = true;
    let ctx = crate::icons::test_context();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
    for width in [291., 436.] {
        let mut texts = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.))), ..Default::default() }, |ui| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                    row(ui, &e, &Default::default(), &Default::default(), &mut Acts::default(), None, (false, false), true, &[], &[], &matrix_desktop::DARK);
                });
            });
            out.textures_delta.clear();
            texts = out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) if t.galley.text() == line => Some((t.galley.rows.len(), t.galley.elided, t.visual_bounding_rect())), _ => None }).collect();
        }
        let [(rows, elided, rect)] = texts[..] else { panic!("{width}: {texts:?}") };
        assert!(rows > 1 && !elided, "{width}: {rows} rows, elided {elided}");
        let gap = crate::metrics::get().gap;
        assert!(rect.left() >= gap - 1. && rect.right() <= width - gap + 1., "{width}: {rect:?}");
    }
}

/// Three days of plain messages «d<day> m<n>», drawn by `show`: scrolled back, the day in view stays written at the top,
/// on its own pill, in both themes, also after an older page arrives.
#[test]
fn the_day_in_view_stays_at_the_top_while_reading_older_messages() {
    use matrix_desktop::{DARK, LIGHT};
    let window = vec2(436., 800.);
    let at = |day: u64, n: u64| 1_790_000_000_000 + day * 3 * DAY_MS + n * 1000;
    let row = |day: u64, n: u64| {
        let mut e = base("", &format!("d{day} m{n}"), false);
        e.id.id = matrix_domain::TimelineId::Server(matrix_domain::EventId::new(format!("$d{day}m{n}:fixture.invalid")));
        e.timestamp_ms = at(day, n);
        e
    };
    let history_of = |events: &[DemoEvent]| {
        let mut history = matrix_desktop::DemoHistory::new(events[0].id.scope.clone(), 0);
        history.prepend_server(events.iter().map(|e| matrix_engine::history::HistoryEvent {
            forwarded: false, poll: None, location: None, redacted: false, event_id: match &e.id.id { matrix_domain::TimelineId::Server(id) => id.clone(), _ => unreachable!() }, body: "x".into(), outgoing: false, timestamp_ms: e.timestamp_ms,
            sender: HistorySender::new("@anna:fixture.invalid", Some("Anna")), video: None, audio: None, styles: Vec::new(), mentions: Vec::new(),
            highlighted: false, thread_root: None, reply_to: None, status: false, status_row: None, thread: None, reactions: Vec::new(), utd: false,
            attachment_name: None, attachment_size: None, media: None,
        }).collect());
        history
    };
    let labels: Vec<String> = (0..3).map(|d| matrix_desktop::time_fmt::day_label(at(d, 0))).collect();
    for theme in [DARK, LIGHT] {
        let events: Vec<DemoEvent> = (1..3).flat_map(|d| (0..30).map(move |n| (d, n))).map(|(d, n)| row(d, n)).collect();
        let mut room = Room { history: history_of(&events), events, ctx: crate::icons::test_context(), heights: Heights::default(), pictures: Pictures::new(), time: 0., theme };
        crate::metrics::apply(&room.ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut top_day = |room: &mut Room, wheel: f32| {
            let p = room.frame(window, 0., 0., wheel);
            for (text, r) in p.texts.iter().filter(|(text, _)| labels.contains(text)) {
                assert!(p.fills.iter().any(|(fill, b)| *fill == crate::list::rgb(theme.surface) && b.contains_rect(*r)), "day {text} is bare text on the wallpaper");
            }
            let pinned = p.texts.iter().find(|(text, r)| labels.contains(text) && r.top() >= p.column.top() && r.top() < p.column.top() + 24.).map(|x| x.0.clone());
            // The first message wholly under the pill.
            let below = p.texts.iter().filter(|(text, r)| text.starts_with('d') && text.contains(" m") && r.top() > p.column.top() + 36.)
                .min_by(|a, b| a.1.top().total_cmp(&b.1.top())).map(|x| x.0[1..x.0.find(' ').unwrap()].parse::<usize>().unwrap());
            (pinned, below)
        };
        for _ in 0..8 {
            top_day(&mut room, 0.);
        }
        assert_eq!(top_day(&mut room, 0.).0, None, "at the bottom no date floats over the newest messages");
        let mut check = |room: &mut Room, wheels: usize| {
            let mut checked = 0;
            for _ in 0..wheels {
                top_day(room, 200.);
                // Settle the wheel's smoothing, then read the frame.
                for _ in 0..12 {
                    top_day(room, 0.);
                }
                let (pinned, below) = top_day(room, 0.);
                // At a day change the next day's own line is near the top instead of the floating one.
                if let (Some(pinned), Some(day)) = (&pinned, below) {
                    assert!(*pinned == labels[day] || *pinned == labels[day - 1], "top says {pinned}, reading day {}", labels[day]);
                    checked += 1;
                }
            }
            checked
        };
        assert!(check(&mut room, 6) >= 4, "scrolled back in the newest day, its date is at the top");
        let older: Vec<DemoEvent> = (0..30).map(|n| row(0, n)).collect();
        room.events.splice(0..0, older);
        room.history = history_of(&room.events);
        assert!(check(&mut room, 30) >= 5, "the date follows into older days and pages");
        // Right at the start the first day's own line is in view: no second copy over it.
        for _ in 0..40 {
            room.frame(window, 0., 0., 600.);
        }
        for _ in 0..12 {
            room.frame(window, 0., 0., 0.);
        }
        let p = room.frame(window, 0., 0., 0.);
        assert_eq!(p.texts.iter().filter(|(text, r)| *text == labels[0] && r.top() >= p.column.top() && r.bottom() <= p.column.bottom()).count(), 1, "the first day is written once");
    }
}

/// An album sent across midnight is one bubble on the older day: the rows after it still get the new day's line.
#[test]
fn a_day_started_inside_an_album_still_gets_its_line() {
    use chrono::TimeZone;
    let midnight = chrono::Local.with_ymd_and_hms(2026, 3, 10, 0, 0, 0).unwrap().timestamp_millis() as u64;
    let events: Vec<DemoEvent> = [-60_000i64, -2000, -1000, 1000, 2000, 60_000].iter().enumerate().map(|(i, off)| {
        let mut e = base("", &format!("m{i}"), false);
        if (1..5).contains(&i) {
            e = with_media(e, MediaKind::Image, "Image", Some((400, 300)), "p.png");
            e.text = String::new();
            e.media.as_mut().unwrap().album = Some(matrix_engine::sending::Album { id: "a".into(), index: i as u8 - 1, count: 4 });
        }
        e.id.id = matrix_domain::TimelineId::Server(matrix_domain::EventId::new(format!("$a{i}:fixture.invalid")));
        e.timestamp_ms = midnight.checked_add_signed(*off).unwrap();
        e
    }).collect();
    let mut history = matrix_desktop::DemoHistory::new(events[0].id.scope.clone(), 0);
    history.prepend_server(events.iter().map(|e| matrix_engine::history::HistoryEvent {
        forwarded: false, poll: None, location: None, redacted: false, event_id: match &e.id.id { matrix_domain::TimelineId::Server(id) => id.clone(), _ => unreachable!() }, body: "x".into(), outgoing: false, timestamp_ms: e.timestamp_ms,
        sender: HistorySender::new("@anna:fixture.invalid", Some("Anna")), video: None, audio: None, styles: Vec::new(), mentions: Vec::new(),
        highlighted: false, thread_root: None, reply_to: None, status: false, status_row: None, thread: None, reactions: Vec::new(), utd: false,
        attachment_name: None, attachment_size: None, media: None,
    }).collect());
    let mut room = Room { history, events, ctx: crate::icons::test_context(), heights: Heights::default(), pictures: Pictures::new(), time: 0., theme: matrix_desktop::DARK };
    crate::metrics::apply(&room.ctx, &matrix_desktop::Preferences::default(), 1.);
    for _ in 0..8 {
        room.frame(vec2(436., 1600.), 0., 0., 0.);
    }
    let texts: Vec<String> = room.frame(vec2(436., 1600.), 0., 0., 0.).texts.into_iter().map(|t| t.0).collect();
    let day = matrix_desktop::time_fmt::day_label(midnight);
    assert!(texts.contains(&day), "no line for {day}: {texts:?}");
}
