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
            for width in [300., 464., 535., 700.] {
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
