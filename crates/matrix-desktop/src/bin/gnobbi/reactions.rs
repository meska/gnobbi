//! Reaction pills under a message: «emoji + count», wrapped onto lines inside the column, our own in the accent colour.
//! A tap adds or takes back ours, a long press or a right click lists who reacted. The line is part of the row: its height
//! comes from `height`, which the timeline also uses for rows out of view, so the cached heights follow a change of reactions.
use eframe::egui::{self, Color32, CornerRadius, Rect, Sense, pos2, vec2};
use matrix_desktop::{DemoEvent, DesignTokens, i18n};
use matrix_engine::history::Reaction;

const PILL_H: f32 = 24.;
pub const GAP_X: f32 = 4.;
const GAP_Y: f32 = 4.;
/// Space between the bubble and the first line.
const TOP: f32 = 4.;
/// Touch target: the pill's hit area is at least this tall and wide.
pub(super) const HIT: f32 = 44.;
const PAD_X: f32 = 8.;
const INNER: f32 = 4.;
/// Names the «who reacted» popup lists before «+N».
pub const MAX_NAMES: usize = 10;

/// Beside the count of a message that many people reacted to: nothing for one, «99+» past 99.
pub fn count_label(n: usize) -> Option<String> {
    match n {
        0 | 1 => None,
        2..=99 => Some(n.to_string()),
        _ => Some("99+".into()),
    }
}

/// Where the pills go: per pill its line and offset from the line's start, and the width of each line.
pub struct Flow {
    pub at: Vec<(usize, f32)>,
    pub lines: Vec<f32>,
}

/// Greedy wrap of pills `widths` wide into lines of at most `avail` (a pill wider than that is cut down to it).
pub fn flow(widths: &[f32], avail: f32, gap: f32) -> Flow {
    let mut at = Vec::with_capacity(widths.len());
    let mut lines: Vec<f32> = Vec::new();
    for w in widths {
        let w = w.min(avail);
        let n = lines.len();
        match lines.last_mut() {
            Some(line) if *line + gap + w <= avail => {
                at.push((n - 1, *line + gap));
                *line += gap + w;
            }
            _ => {
                lines.push(w);
                at.push((n, 0.));
            }
        }
    }
    Flow { at, lines }
}

/// Under a media message the first line rises half its height over the media's bottom edge instead of starting `TOP` below it.
fn lead(over: bool, pill_h: f32) -> f32 {
    if over { -pill_h / 2. } else { TOP }
}

fn block_height(lines: usize, pill_h: f32, over: bool) -> f32 {
    if lines == 0 { 0. } else { lead(over, pill_h) + lines as f32 * pill_h + (lines - 1) as f32 * GAP_Y }
}

/// The room a row leaves for pills, as (start, end) inside a column `[left, right]`: from the bubble's start edge (past the avatar
/// column of a group) to the margin; an own message ends at the margin, an incoming one starts at the bubble.
fn span(left: f32, right: f32, outgoing: bool, group: bool, over: bool) -> (f32, f32) {
    if over {
        return (left + 4., right - 4.);
    }
    (left + 12. + if group && !outgoing { 40. } else { 0. }, right - 12.)
}

fn scale() -> f32 {
    crate::metrics::get().body / 14.
}

/// Height of one pill at the current text size.
pub fn pill_h() -> f32 {
    PILL_H * scale()
}

/// A custom emoji (MSC4027) arrives as an `mxc://` key: never shown as text.
// shortcut: neutral placeholder only, the image needs the media path wired into the pill; upgrade when asked.
fn is_custom(key: &str) -> bool {
    key.starts_with("mxc://")
}

/// What names the reaction in text (accessible label, popup head): the key, or «Emoji» for a custom emoji.
fn name_of(key: &str) -> &str {
    if is_custom(key) { i18n::t("Emoji") } else { key }
}

fn label_of(r: &Reaction) -> String {
    let name = name_of(&r.key);
    let mut s = match count_label(r.count) {
        Some(n) => format!("{name} · {n}"),
        None => name.to_string(),
    };
    if r.mine {
        s.push_str(" · ");
        s.push_str(i18n::t("Your reaction"));
    }
    s
}

/// Emoji and count of a pill `max` wide inside its padding: a text key that does not fit is cut with «…».
fn galleys(ui: &egui::Ui, r: &Reaction, ink: Color32, max: f32) -> (std::sync::Arc<egui::Galley>, Option<std::sync::Arc<egui::Galley>>) {
    let k = scale();
    let count = count_label(r.count).map(|n| ui.painter().layout_no_wrap(n, egui::FontId::proportional(12. * k), ink));
    let (text, font) = if is_custom(&r.key) {
        (crate::icons::Icon::Smiley.ch().to_string(), egui::FontId::new(15. * k, crate::icons::family(false)))
    } else {
        (r.key.clone(), egui::FontId::proportional(15. * k))
    };
    let mut job = egui::text::LayoutJob::simple_singleline(text, font, ink);
    // Half a point of slack: a pill sized to its own key must not lose it to rounding.
    job.wrap = egui::text::TextWrapping::truncate_at_width(max - count.as_ref().map_or(0., |c| INNER + c.size().x) + 0.5);
    (ui.painter().layout_job(job), count)
}

fn widths(ui: &egui::Ui, rs: &[Reaction]) -> Vec<f32> {
    rs.iter()
        .map(|r| {
            let (e, c) = galleys(ui, r, Color32::WHITE, f32::INFINITY);
            2. * PAD_X + e.size().x + c.map_or(0., |c| INNER + c.size().x)
        })
        .collect()
}

/// Width of all the pills side by side, gaps included (0 without reactions).
pub fn row_width(ui: &egui::Ui, rs: &[Reaction]) -> f32 {
    let w = widths(ui, rs);
    w.iter().sum::<f32>() + GAP_X * w.len().saturating_sub(1) as f32
}

/// Where the pills of a text bubble go.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum InBubble {
    /// On the last text line, after the text; the time and ticks stay at the right end of that line.
    LastLine,
    /// On a row of their own inside the bubble: pills left, time and ticks right on the same row.
    OwnRow,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct InBubbleLayout {
    pub mode: InBubble,
    /// Final bubble width, padding included, never above `max_w`.
    pub width: f32,
}

/// Layout of the pills inside a text bubble. All widths are in points: `last_line` and `text` of the laid-out text, `pills` from
/// `row_width`, `meta` of time plus ticks, `max_w` the widest the bubble may be (padding included), `pad` the horizontal padding.
/// Pills wider than the room are cut by the drawing code, so the width is capped here.
pub fn in_bubble(last_line: f32, text: f32, pills: f32, meta: f32, max_w: f32, pad: f32) -> InBubbleLayout {
    let room = (max_w - 2. * pad).max(0.);
    if pills <= 0. {
        return InBubbleLayout { mode: InBubble::LastLine, width: text.min(room) + 2. * pad };
    }
    let same_line = last_line + GAP_X + pills + GAP_X + meta;
    if same_line <= room {
        return InBubbleLayout { mode: InBubble::LastLine, width: text.max(same_line) + 2. * pad };
    }
    let own_row = pills + GAP_X + meta;
    InBubbleLayout { mode: InBubble::OwnRow, width: text.max(own_row).min(room) + 2. * pad }
}

/// Height the pills take below a bubble in a column `width` wide (0 without reactions).
pub fn height(ui: &egui::Ui, rs: &[Reaction], outgoing: bool, group: bool, width: f32, over: bool) -> f32 {
    if rs.is_empty() {
        return 0.;
    }
    let (l, r) = span(0., width, outgoing, group, over);
    block_height(flow(&widths(ui, rs), r - l, GAP_X).lines.len(), pill_h(), over)
}

/// What a pill asked for this frame.
#[derive(Default)]
pub struct Acts {
    /// Tapped: the message, the emoji, and whether it is ours now (a tap then takes it back).
    pub toggle: Option<(matrix_domain::EventId, String, bool)>,
    /// Long press or right click: the pill's rectangle and what to list.
    pub who: Option<(Rect, Reaction)>,
}

/// A long press that opened the popup must not also toggle when the finger lifts.
fn suppress_id() -> egui::Id {
    egui::Id::new("reaction-suppress-click")
}

fn target(e: &DemoEvent) -> Option<matrix_domain::EventId> {
    match &e.id.id {
        matrix_domain::TimelineId::Server(id) => Some(id.clone()),
        _ => None,
    }
}

/// A new press starts a new gesture: the last long press no longer swallows a tap.
fn forget_suppress(ui: &egui::Ui) {
    if ui.input(|i| i.pointer.any_pressed()) {
        ui.data_mut(|d| d.remove_temp::<bool>(suppress_id()));
    }
}

/// Draws the pills of `e` at the column's current cursor: below its bubble, or (`over`, media inside the bubble) straddling the media's
/// bottom edge, the cursor being just under it. `rs` already has the pending taps laid over.
pub fn show(ui: &mut egui::Ui, e: &DemoEvent, rs: &[Reaction], group: bool, over: bool, bubble: Rect, press: Option<egui::Pos2>, out: &mut Acts, t: &DesignTokens) {
    let target = target(e);
    let pill_h = pill_h();
    let (left, width) = (ui.cursor().left(), ui.available_width());
    let (l, r) = span(left, left + width, e.outgoing, group, over);
    let widths = widths(ui, rs);
    let f = flow(&widths, r - l, GAP_X);
    let h = block_height(f.lines.len(), pill_h, over);
    // The spacing the media left before the cursor is part of the way up.
    let sp = if over { ui.spacing().item_spacing.y } else { 0. };
    let (block, _) = ui.allocate_exact_size(vec2(width, (h - sp).max(0.)), Sense::hover());
    let block = block.translate(vec2(0., -sp));
    forget_suppress(ui);
    let column = Rect::from_min_size(block.min, vec2(width, h));
    if !rs.is_empty() { crate::layout_boxes::mark(ui, column, crate::layout_boxes::Kind::Reactions); }
    #[cfg(debug_assertions)]
    let log = matrix_desktop::hooks::var_os("GNOBBI_DEBUG_REACTIONS_FIXTURE").is_some();
    #[cfg(not(debug_assertions))]
    let _ = bubble;
    #[cfg(debug_assertions)]
    if log {
        // Test hook: the geometry in points, for the scripts that measure the screenshots.
        let g = |r: Rect| format!("{:.1},{:.1},{:.1},{:.1}", r.left(), r.top(), r.right(), r.bottom());
        matrix_domain::qeprintln!("reaction-block frame {} zoom {:.2} col {} bubble {} block {} out {} clip {}", ui.ctx().cumulative_pass_nr(), ui.ctx().zoom_factor(), g(Rect::from_min_max(pos2(l, block.top()), pos2(r, block.bottom()))), g(bubble), g(block), u8::from(e.outgoing), g(ui.clip_rect()));
    }
    for ((r_, w), (line, x)) in rs.iter().zip(&widths).zip(&f.at) {
        let w = w.min(r - l);
        // An own message's lines end at the margin; an incoming one's start at the bubble.
        let start = if e.outgoing { r - f.lines[*line] } else { l };
        let min = pos2(start + x, block.top() + lead(over, pill_h) + *line as f32 * (pill_h + GAP_Y));
        let pill = crate::dir::flip(column, Rect::from_min_size(min, vec2(w, pill_h)));
        paint(ui, &target, r_, pill, None, press, out, t);
    }
}

/// One pill at `pill` (`inside`: in a bubble, with the fill of the pills that are not ours): fill, content, and what a tap, a long press or a right click on it asks for.
fn paint(ui: &mut egui::Ui, target: &Option<matrix_domain::EventId>, r_: &Reaction, pill: Rect, inside: Option<u32>, press: Option<egui::Pos2>, out: &mut Acts, t: &DesignTokens) {
    let rgb = |c: u32| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
    let pill_h = pill_h();
    let ink = if r_.mine { rgb(t.on_accent) } else { rgb(t.text) };
    #[cfg(debug_assertions)]
    if matrix_desktop::hooks::var_os("GNOBBI_DEBUG_REACTIONS_FIXTURE").is_some() {
        matrix_domain::qeprintln!("reaction-pill frame {} zoom {:.2} pill {:.1},{:.1},{:.1},{:.1} mine {}", ui.ctx().cumulative_pass_nr(), ui.ctx().zoom_factor(), pill.left(), pill.top(), pill.right(), pill.bottom(), u8::from(r_.mine));
    }
    // Inside a bubble the text is right above and beside the pill: the touch target stops at its edge.
    let hit = if inside.is_some() { pill } else { Rect::from_center_size(pill.center(), vec2(pill.width().max(HIT), HIT)) };
    let resp = target.as_ref().map(|id| ui.interact(hit, ui.id().with(("reaction", id, &r_.key)), Sense::click()));
    let hot = resp.as_ref().is_some_and(|r| r.hovered() || r.is_pointer_button_down_on());
    let dim = |c: Color32| if r_.pending { c.gamma_multiply(0.6) } else { c };
    let fill = if r_.mine { rgb(t.accent) } else if hot { rgb(t.selected) } else { rgb(inside.unwrap_or(t.surface)) };
    let painter = ui.painter().with_clip_rect(pill);
    painter.rect_filled(pill, CornerRadius::same((pill_h / 2.) as u8), dim(fill));
    let (emoji, count) = galleys(ui, r_, dim(ink), pill.width() - 2. * PAD_X);
    let content = emoji.size().x + count.as_ref().map_or(0., |c| INNER + c.size().x);
    let mut x = pill.center().x - content.min(pill.width() - 2. * PAD_X).max(0.) / 2.;
    if crate::dir::rtl() {
        x = pill.center().x + content.min(pill.width() - 2. * PAD_X).max(0.) / 2. - emoji.size().x;
    }
    painter.galley(pos2(x, pill.center().y - emoji.size().y / 2.), emoji.clone(), ink);
    if let Some(c) = count {
        let cx = if crate::dir::rtl() { x - INNER - c.size().x } else { x + emoji.size().x + INNER };
        painter.galley(pos2(cx, pill.center().y - c.size().y / 2.), c, dim(ink));
    }
    let (Some(resp), Some(id)) = (resp, target) else { return };
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, r_.mine, label_of(r_)));
    crate::metrics::clickable(resp.clone());
    let held = press.is_some_and(|p| hit.contains(p) && ui.is_rect_visible(hit));
    if held || resp.secondary_clicked() {
        out.who = Some((pill, r_.clone()));
        if held {
            ui.data_mut(|d| d.insert_temp(suppress_id(), true));
        }
    } else if resp.clicked() {
        if ui.data_mut(|d| d.remove_temp::<bool>(suppress_id())).unwrap_or(false) {
            return;
        }
        out.toggle = Some((id.clone(), r_.key.clone(), r_.mine));
    }
}

/// Pills of a text bubble that got a row of their own, wrapped onto lines `room` wide: the lines, the height of the block, and
/// whether the time (`meta` wide) does not fit after the last line and takes a line below.
pub struct OwnRows {
    pub block: f32,
    pub apart: bool,
}

pub fn own_rows(ui: &egui::Ui, rs: &[Reaction], room: f32, meta: f32) -> OwnRows {
    let flow = flow(&widths(ui, rs), room, GAP_X);
    let n = flow.lines.len();
    OwnRows { block: n as f32 * pill_h() + n.saturating_sub(1) as f32 * GAP_Y, apart: flow.lines.last().is_some_and(|l| l + GAP_X + meta > room) }
}

/// Draws the pills of `e` inside the bubble, from the top left of `area` (its top right when `rtl`, text that reads right to left):
/// wrapped onto lines as wide as `area` (`wrap`), or all on one line, cutting the one that does not fit.
pub fn show_in(ui: &mut egui::Ui, e: &DemoEvent, rs: &[Reaction], area: Rect, rtl: bool, wrap: bool, press: Option<egui::Pos2>, out: &mut Acts, t: &DesignTokens) {
    let target = target(e);
    forget_suppress(ui);
    if !rs.is_empty() { crate::layout_boxes::mark(ui, area, crate::layout_boxes::Kind::Reactions); }
    let h = pill_h();
    // The bubble's own colour would swallow the pill: the chat background shows on an incoming bubble, the incoming bubble's colour on ours.
    let rest = if e.outgoing { t.surface } else { t.timeline };
    let widths = widths(ui, rs);
    let f = flow(&widths, if wrap { area.width() } else { f32::MAX }, GAP_X);
    for ((r_, w), (line, x)) in rs.iter().zip(&widths).zip(&f.at) {
        let w = w.min(area.width());
        let x = if rtl { area.right() - x - w } else { area.left() + x };
        paint(ui, &target, r_, Rect::from_min_size(pos2(x, area.top() + *line as f32 * (h + GAP_Y)), vec2(w, h)), Some(rest), press, out, t);
    }
}

/// Who reacted: the popup of a pill, up to `MAX_NAMES` names and «+N». Returns false once it should close.
pub fn popup(ctx: &egui::Context, anchor: Rect, r: &Reaction, fresh: bool, t: &DesignTokens) -> bool {
    let rgb = |c: u32| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
    let area = egui::Area::new(egui::Id::new("reaction-who")).order(egui::Order::Tooltip).fixed_pos(pos2(anchor.left(), anchor.bottom() + 4.)).constrain(true).show(ctx, |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.set_max_width(260.);
            let head = match count_label(r.count) {
                Some(n) => format!("{}  {n}", name_of(&r.key)),
                None => name_of(&r.key).to_string(),
            };
            ui.label(egui::RichText::new(head).strong().color(rgb(t.text)));
            for s in r.senders.iter().take(MAX_NAMES) {
                ui.add(egui::Label::new(egui::RichText::new(s.name.as_deref().unwrap_or(&s.user_id)).color(rgb(t.text))).truncate());
            }
            let more = r.count.saturating_sub(r.senders.len().min(MAX_NAMES));
            if more > 0 {
                ui.label(egui::RichText::new(format!("+{more}")).color(rgb(t.secondary)));
            }
        });
    });
    let outside = !fresh && ctx.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer();
    !(outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)))
}

/// Debug builds, GNOBBI_DEBUG_REACTIONS_FIXTURE=<1|2|3>: every message shows made-up reactions (survives the live refreshes), no server:
/// 1 = ours and another's, 2 = many (a wrapped line, 9, 10, 99+), 3 = only others'.
#[cfg(debug_assertions)]
pub fn fixture() -> Option<Vec<Reaction>> {
    let set: &[(&str, usize, bool)] = match matrix_desktop::hooks::var("GNOBBI_DEBUG_REACTIONS_FIXTURE").ok()?.as_str() {
        "1" => &[("👍", 2, true), ("❤️", 1, false)],
        "2" => &[("👍", 12, true), ("❤️", 1, false), ("😂", 3, false), ("😮", 9, false), ("😢", 10, false), ("🙏", 1, true), ("🎉", 100, false), ("🔥", 2, false), ("👀", 1, false)],
        "3" => &[("👍", 1, false), ("🎉", 3, false)],
        _ => return None,
    };
    Some(set.iter().map(|(key, count, mine)| Reaction {
        key: (*key).into(),
        count: *count,
        mine: *mine,
        pending: false,
        senders: (0..(*count).min(12)).map(|n| matrix_engine::history::ReactionSender { user_id: format!("@p{n}:example.org"), name: Some(format!("Persona {n}")) }).collect(),
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_is_hidden_for_one_and_capped() {
        assert_eq!([0, 1, 2, 9, 10, 99, 100, 4000].map(count_label), [None, None, Some("2".into()), Some("9".into()), Some("10".into()), Some("99".into()), Some("99+".into()), Some("99+".into())]);
    }

    #[test]
    fn pills_wrap_inside_the_column_whatever_its_width() {
        // 20 pills of 40..=64 wide (a count of one, ten, 99+) in the columns the app has: 300, 402 and 600 pt, at zoom 1.0 / 1.15 / 1.34
        // (the zoom shrinks the column in points).
        let widths: Vec<f32> = (0..20).map(|i| 40. + (i % 4) as f32 * 8.).collect();
        for column in [300., 402., 600.] {
            for zoom in [1.0, 1.15, 1.34] {
                let avail = (column / zoom - 24.) as f32;
                let f = flow(&widths, avail, GAP_X);
                for ((line, x), w) in f.at.iter().zip(&widths) {
                    assert!(x + w <= avail + 0.01 && *x >= 0., "pill leaves the column at {column}/{zoom}");
                    assert!(*line < f.lines.len());
                }
                assert!(f.lines.iter().all(|w| *w <= avail + 0.01));
                assert_eq!(f.at.iter().map(|(l, _)| *l).max(), Some(f.lines.len() - 1));
                let h = block_height(f.lines.len(), PILL_H, false);
                assert_eq!(h, TOP + f.lines.len() as f32 * PILL_H + (f.lines.len() - 1) as f32 * GAP_Y);
            }
        }
    }

    #[test]
    fn a_line_holds_what_fits_and_the_next_starts_at_zero() {
        let f = flow(&[50., 50., 50.], 110., 4.);
        assert_eq!(f.at, [(0, 0.), (0, 54.), (1, 0.)]);
        assert_eq!(f.lines, [104., 50.]);
        // Wider than the column: cut down to it, alone on its line.
        let f = flow(&[200., 30.], 100., 4.);
        assert_eq!(f.at, [(0, 0.), (1, 0.)]);
        assert_eq!(f.lines, [100., 30.]);
        assert!(flow(&[], 100., 4.).lines.is_empty());
        assert_eq!(block_height(0, PILL_H, false), 0.);
        assert_eq!(block_height(1, PILL_H, false), TOP + PILL_H);
        assert_eq!(block_height(1, PILL_H, true), PILL_H / 2., "over the media: half the pill hangs below its edge");
        assert_eq!(block_height(2, PILL_H, true), PILL_H * 1.5 + GAP_Y);
    }

    #[test]
    fn the_room_for_pills_follows_the_bubble_side() {
        assert_eq!(span(0., 300., false, false, false), (12., 288.));
        assert_eq!(span(0., 300., false, true, false), (52., 288.), "incoming in a group: past the avatar");
        assert_eq!(span(0., 300., true, true, false), (12., 288.));
        assert_eq!(span(0., 300., false, true, true), (4., 296.), "inside a media bubble: no avatar column");
    }

    #[test]
    fn pills_stay_on_the_last_line_when_they_fit() {
        let l = in_bubble(60., 200., 50., 40., 400., 10.);
        assert_eq!(l, InBubbleLayout { mode: InBubble::LastLine, width: 220. });
    }

    #[test]
    fn pills_take_their_own_row_when_they_do_not_fit() {
        // 180 + 4 + 50 + 4 + 40 = 278 > 180 of room.
        let l = in_bubble(180., 180., 50., 40., 200., 10.);
        assert_eq!(l, InBubbleLayout { mode: InBubble::OwnRow, width: 200. });
    }

    #[test]
    fn the_bubble_grows_to_the_pills_up_to_the_maximum() {
        // Short text, wide pills: the bubble widens to line, pills and time; past the maximum they take their own row.
        let l = in_bubble(50., 50., 120., 40., 400., 10.);
        assert_eq!((l.mode, l.width), (InBubble::LastLine, 50. + 4. + 120. + 4. + 40. + 20.));
        let l = in_bubble(50., 50., 300., 40., 200., 10.);
        assert_eq!((l.mode, l.width), (InBubble::OwnRow, 200.));
        let l = in_bubble(50., 50., 120., 40., 220., 10.);
        assert_eq!((l.mode, l.width), (InBubble::OwnRow, 120. + 4. + 40. + 20.));
    }

    #[test]
    fn the_line_may_fill_the_room_exactly() {
        // 100 + 4 + 50 + 4 + 40 = 198 = 218 - 2 * 10: it fits; a hair less room and it does not.
        assert_eq!(in_bubble(100., 100., 50., 40., 218., 10.), InBubbleLayout { mode: InBubble::LastLine, width: 218. });
        assert_eq!(in_bubble(100., 100., 50., 40., 217.9, 10.).mode, InBubble::OwnRow);
    }

    #[test]
    fn a_custom_emoji_key_never_reaches_the_text() {
        let r = Reaction { key: "mxc://example.org/abc".into(), count: 2, mine: true, pending: false, senders: Vec::new() };
        assert!(!label_of(&r).contains("mxc://"));
        assert!(!name_of(&r.key).contains("mxc://"));
        assert_eq!(name_of("👍"), "👍");
        let ctx = crate::icons::test_context();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let (e, _) = galleys(ui, &r, Color32::WHITE, f32::INFINITY);
            assert_eq!(e.text(), crate::icons::Icon::Smiley.ch().to_string());
        });
        out.textures_delta.clear();
    }

    #[test]
    fn no_reactions_leave_the_bubble_alone() {
        assert_eq!(in_bubble(80., 120., 0., 40., 400., 10.), InBubbleLayout { mode: InBubble::LastLine, width: 140. });
    }

    #[test]
    fn text_at_the_maximum_width_puts_pills_on_their_own_row() {
        let l = in_bubble(380., 380., 50., 40., 400., 10.);
        assert_eq!(l, InBubbleLayout { mode: InBubble::OwnRow, width: 400. });
    }

    #[test]
    fn an_outgoing_message_with_ticks_needs_more_room_for_the_time() {
        // Same text and pills: with ticks (meta 56) the line no longer holds them, without (meta 36) it does.
        assert_eq!(in_bubble(100., 100., 60., 36., 230., 10.).mode, InBubble::LastLine);
        assert_eq!(in_bubble(100., 100., 60., 56., 230., 10.).mode, InBubble::OwnRow);
    }
}
