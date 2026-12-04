//! The message menu on touch: a long press lifts the bubble over a dimmed chat, with a bar of quick reactions on one side and the
//! list of actions on the other. The entries are the same list the right-click menu shows (`actions`).
//!
//! Who gets the finger (one rule, in `LongPress` and `long_press`):
//! - only a touch counts (iOS, a touch screen, GNOBBI_EGUI_TOUCH): a held mouse button stays text selection and drag;
//! - a press that starts in the back-swipe strip (`mobile::BACK_EDGE`) belongs to the swipe, never to the menu;
//! - moving more than `SLOP` or any scroll before `HOLD` gives the press back to the timeline (scroll, swipe) for good;
//! - lifting before `HOLD` is a tap: links, pictures and buttons get it as before;
//! - at `HOLD` the menu wins: the drag in progress is stopped and what the timeline reports while the menu is open is dropped,
//!   so the release of the same finger cannot open the link or the picture under it.
use crate::list::rgb;
use crate::icons::Icon;
use crate::session::Session;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Response, Sense, Vec2, pos2, vec2};
use matrix_desktop::{DesignTokens, i18n};
use matrix_engine::operations::MessagePermissions;
use std::time::Instant;

/// Seconds a finger rests on a message before the menu opens.
pub const HOLD: f64 = 0.35;
/// How far it may wander meanwhile.
pub const SLOP: f32 = 10.;
const GAP: f32 = 8.;
const MARGIN: f32 = 16.;
pub const ROW: f32 = 48.;
const CELL: f32 = 44.;
const PAD: f32 = 4.;
const WIDTH: f32 = 280.;
/// Height of the full emoji picker, in the desktop menu and in the touch card.
const PICKER_HEIGHT: f32 = 320.;
const RADIUS: u8 = 14;
const OPEN_SECS: f32 = 0.18;
const CLOSE_SECS: f32 = 0.12;

/// Quick reactions of the bar (name read by screen readers, emoji). shortcut: fixed set, the app keeps no reaction history; fill from it when it does.
pub const QUICK: [(&str, &str); 6] = [("Thumbs up", "👍"), ("Red heart", "❤️"), ("Face with tears of joy", "😂"), ("Face with open mouth", "😮"), ("Crying face", "😢"), ("Folded hands", "🙏")];

/// A finger resting on one spot. Fed once per frame with injected time, so it is testable without a screen.
#[derive(Default, Clone, Copy)]
pub struct LongPress {
    start: Option<(f64, Pos2)>,
    fired: Option<(f64, Pos2)>,
}

impl LongPress {
    /// `pressed`: the finger went down this frame at this point, and whether the spot is free for a long press;
    /// `down`: where it is while it stays down; `scrolled`: the view moved. Returns the pressed point once, when the hold completes
    /// (the same answer for every caller of that frame).
    pub fn step(&mut self, now: f64, pressed: Option<(Pos2, bool)>, down: Option<Pos2>, scrolled: bool) -> Option<Pos2> {
        if let Some((at, p)) = self.fired && at == now {
            return Some(p);
        }
        if let Some((p, free)) = pressed {
            self.start = free.then_some((now, p));
        }
        let (t0, p0) = self.start?;
        match down {
            Some(p) if !scrolled && p.distance(p0) <= SLOP => {
                if now - t0 < HOLD {
                    return None;
                }
                self.start = None;
                self.fired = Some((now, p0));
                Some(p0)
            }
            _ => {
                self.start = None;
                None
            }
        }
    }
}

/// The long press of this frame, if one just completed (see the module comment for what may start one).
pub fn long_press(ctx: &egui::Context) -> Option<Pos2> {
    let id = egui::Id::new("message-long-press");
    let (touch, now, pressed, down, scrolled) = ctx.input(|i| {
        (crate::mobile::touch() || i.any_touches(), i.time, i.pointer.primary_pressed().then(|| i.pointer.press_origin()).flatten(), i.pointer.primary_down().then(|| i.pointer.interact_pos()).flatten(), i.smooth_scroll_delta != Vec2::ZERO)
    });
    if !touch {
        return None;
    }
    let mut state = ctx.data(|d| d.get_temp::<LongPress>(id)).unwrap_or_default();
    let hit = state.step(now, pressed.map(|p| (p, !crate::mobile::in_back_edge(ctx, p))), down, scrolled);
    if state.start.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(30)); // a still finger sends no events: keep the clock running
    }
    ctx.data_mut(|d| d.insert_temp(id, state));
    hit
}

/// One entry of the message menu.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Reply,
    Thread,
    Forward,
    Pin,
    Unpin,
    Copy,
    Edit,
    Sticker,
    Share,
    Save,
    EndPoll,
    /// Takes back the first tap on «Close poll».
    Cancel,
    Report,
    Delete,
}

impl Action {
    fn icon(self) -> Icon {
        match self {
            Action::Reply => Icon::ArrowUUpLeft,
            Action::Thread => Icon::Chats,
            Action::Forward => Icon::ShareFat,
            Action::Pin => Icon::PushPin,
            Action::Unpin => Icon::PushPinSlash,
            Action::Copy => Icon::Copy,
            Action::Edit => Icon::PencilSimple,
            Action::Sticker => Icon::Sticker,
            Action::Share => Icon::Export,
            Action::Save => Icon::DownloadSimple,
            Action::EndPoll => Icon::ChartBarHorizontal,
            Action::Cancel => Icon::X,
            Action::Report => Icon::WarningCircle,
            Action::Delete => Icon::Trash,
        }
    }

    /// `confirm`: the entry was chosen once and waits for the second tap.
    pub fn label(self, confirm: bool) -> &'static str {
        match (self, confirm) {
            (Action::Reply, _) => i18n::t("Reply"),
            (Action::Thread, _) => i18n::t("Reply in thread"),
            (Action::Forward, _) => i18n::t("Forward"),
            (Action::Pin, _) => i18n::t("Pin"),
            (Action::Unpin, _) => i18n::t_ctx("message", "Unpin"),
            (Action::Copy, _) => i18n::t("Copy"),
            (Action::Edit, _) => i18n::t("Edit"),
            (Action::Sticker, _) => i18n::t("Add to my stickers"),
            (Action::Share, _) => i18n::t("Share"),
            (Action::Save, _) => i18n::t("Save"),
            (Action::EndPoll, false) => i18n::t("Close poll"),
            (Action::EndPoll, true) => i18n::t("Confirm closing"),
            (Action::Cancel, _) => i18n::t("Cancel"),
            (Action::Report, _) => i18n::t("Report"),
            (Action::Delete, false) => i18n::t("Delete"),
            (Action::Delete, true) => i18n::t("Confirm deletion"),
        }
    }
}

/// What the menu offers for a message, right-click and long press alike: the engine's permissions, `text` = it has text to copy,
/// `picture` = a picture or sticker that can join the own stickers, `end_poll` = `LiveOperations::can_end_poll`,
/// `pin` = `None` when the user may not pin in this room, else whether the message is pinned now.
pub fn actions(p: MessagePermissions, text: bool, picture: bool, end_poll: bool, pin: Option<bool>) -> Vec<Action> {
    [(p.reply, Action::Reply), (p.reply, Action::Thread), (p.forward, Action::Forward), (pin == Some(false), Action::Pin), (pin == Some(true), Action::Unpin), (text, Action::Copy), (p.edit, Action::Edit), (picture, Action::Sticker), (end_poll, Action::EndPoll), (p.redact, Action::Delete)].into_iter().filter_map(|(on, a)| on.then_some(a)).collect()
}

/// The message the menu is open on.
pub fn selected(s: &Session) -> Option<&matrix_desktop::DemoEvent> {
    let id = s.ops.selection()?;
    s.messages.as_ref()?.events().iter().find(|e| e.id == *id)
}

/// The selected message when it is a picture or a sticker the server knows: it can be added to the own stickers.
fn picture(s: &Session) -> Option<matrix_domain::EventId> {
    match (&selected(s)?.media, &s.ops.selection()?.id) {
        (Some(m), matrix_domain::TimelineId::Server(event)) if m.kind == matrix_engine::history::MediaKind::Image => Some(event.clone()),
        _ => None,
    }
}

pub fn file(e: Option<&matrix_desktop::DemoEvent>) -> Option<(&matrix_domain::EventId, &str)> {
    let e = e?;
    if e.redacted || !e.media.as_ref().is_some_and(|m| m.kind == matrix_engine::history::MediaKind::File) { return None; }
    let matrix_domain::TimelineId::Server(id) = &e.id.id else { return None };
    Some((id, e.attachment_name.as_deref()?))
}

/// The touch actions of a sent file, in both the timeline and the thread.
pub fn file_actions(name: &str) -> impl Iterator<Item = Action> {
    matrix_engine::video_file::openable_name(name).is_some().then_some(Action::Share).into_iter().chain([Action::Save])
}

/// «Pin»/«Unpin» for the selected message (see `actions`).
/// Hidden without the right on `m.room.pinned_events` and for a message the server does not know yet; the test hook GNOBBI_DEBUG_PIN_ENTRY=pin|unpin forces it.
fn pin(s: &Session) -> Option<bool> {
    if let Ok(v) = matrix_desktop::hooks::var("GNOBBI_DEBUG_PIN_ENTRY") { return Some(v == "unpin"); }
    match &s.ops.selection()?.id {
        matrix_domain::TimelineId::Server(id) => matrix_domain::pinned::pin_action(s.pins_may, s.pins.is_pinned(id.as_str())).map(|a| a == matrix_domain::pinned::PinAction::Unpin),
        _ => None,
    }
}

/// The room, event and sender of the selected message when it is someone else's, sent and not deleted: the only kind that can be reported.
pub fn reportable(s: &Session) -> Option<(matrix_domain::RoomScope, String, String)> {
    let e = selected(s).filter(|e| !e.outgoing && !e.redacted)?;
    match (&e.id.id, &e.sender) {
        (matrix_domain::TimelineId::Server(event), Some(from)) => Some((e.id.scope.clone(), event.as_str().to_owned(), from.id.clone())),
        _ => None,
    }
}

/// The entries for the selected message, with their «waiting for the second tap» state; `None` until the engine has answered.
pub fn entries(s: &Session) -> Option<(MessagePermissions, Vec<(Action, bool)>)> {
    let p = s.ops.details()?.permissions;
    let e = selected(s);
    let text = e.is_some_and(|e| !e.redacted && e.poll.is_none() && !e.text.trim().is_empty());
    let mut list = actions(p, text, picture(s).is_some(), s.ops.can_end_poll(e.and_then(|e| e.poll.as_ref())), pin(s));
    if let Some((_, name)) = file(e) {
        let at = list.iter().position(|a| *a == Action::Delete).unwrap_or(list.len());
        let touch = crate::mobile::touch();
        list.splice(at..at, file_actions(name).filter(|a| *a == Action::Save || touch));
    }
    if reportable(s).is_some() {
        list.insert(list.iter().position(|a| *a == Action::Delete).unwrap_or(list.len()), Action::Report); // Delete stays last
    }
    Some((p, with_state(list, s.confirm_delete, s.confirm_end_poll)))
}

/// Each entry with its «waiting for the second tap» state; a poll waiting to be closed gets «Cancel» right under it.
fn with_state(list: Vec<Action>, confirm_delete: bool, confirm_end_poll: bool) -> Vec<(Action, bool)> {
    let mut out = Vec::with_capacity(list.len() + 1);
    for a in list {
        out.push((a, (a == Action::Delete && confirm_delete) || (a == Action::EndPoll && confirm_end_poll)));
        if a == Action::EndPoll && confirm_end_poll { out.push((Action::Cancel, false)); }
    }
    out
}

/// Who read the selected message (an own one), from the read markers the room already has.
pub fn readers(s: &Session) -> Vec<matrix_engine::history::HistorySender> {
    #[cfg(debug_assertions)]
    if let Some(n) = matrix_desktop::hooks::var("GNOBBI_DEBUG_READERS_FIXTURE").ok().and_then(|v| v.parse::<usize>().ok()) && selected(s).is_some_and(|e| e.outgoing) {
        // Test hook: made-up readers, no server.
        return ["Bruno Ferri", "Carla", "Dario", "Elena", "Fabio"].iter().take(n).map(|name| matrix_engine::history::HistorySender::new(&format!("@{}:example.org", name.to_lowercase()), Some(*name))).collect();
    }
    match (s.ops.selection(), s.messages.as_ref(), s.sidebar.selected()) {
        (Some(id), Some(m), Some(room)) => m.readers_of(id, &room.info.public_read_receipts),
        _ => Vec::new(),
    }
}

/// Row height of the right-click menu (44 on touch); the long-press menu uses `ROW`.
pub fn row_height() -> f32 {
    crate::mobile::target(36.)
}

/// Where the icon and the label of a row `h` tall start.
fn columns(h: f32) -> (f32, f32) {
    if h >= CELL { (24., 52.) } else { (18., 44.) }
}

/// Width of the right-click menu: its widest label (the «confirm» wordings too, so a first tap does not resize it).
pub fn width(ui: &egui::Ui, items: &[(Action, bool)]) -> f32 {
    let font = egui::FontId::proportional(crate::metrics::get().body);
    let text = items.iter().flat_map(|(a, _)| [a.label(false), a.label(true)]).map(|l| ui.painter().layout_no_wrap(l.to_owned(), font.clone(), Color32::WHITE).size().x).fold(0., f32::max);
    crate::dir::fit(ui, (columns(row_height()).1 + text + 20.).max(200.))
}

/// The thin line and the air around it.
const DIVIDER: f32 = 9.;
/// Avatars of the «read by» row.
const READ_MAX: usize = 3;
const READ_SIZE: f32 = 20.;

fn line(ui: &mut egui::Ui, t: &DesignTokens) {
    ui.add_space(2.);
    crate::list::menu_divider(ui, None, t);
    ui.add_space(2.);
}

/// Height `body` takes for these entries.
fn body_height(items: &[(Action, bool)], readers: usize, row: f32) -> f32 {
    let split = items.len() > 1 && items.iter().any(|(a, _)| *a == Action::Delete);
    items.len() as f32 * row + if split { DIVIDER } else { 0. } + if readers == 0 { 0. } else { row + if items.is_empty() { 0. } else { DIVIDER } }
}

/// The body of the message menu, right click and long press alike: full-width rows `row` tall (icon in the secondary colour, label),
/// Delete in red after a thin line, and at the end who read the message. Returns the entry chosen.
pub fn body(ui: &mut egui::Ui, items: &[(Action, bool)], readers: &[matrix_engine::history::HistorySender], avatars: &crate::avatar::Avatars, row: f32, t: &DesignTokens) -> Option<Action> {
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    let mut pick = None;
    for (i, (action, confirm)) in items.iter().enumerate() {
        if *action == Action::Delete && i > 0 { line(ui, t); }
        if entry(ui, row, *action, *confirm, t) { pick = Some(*action); }
    }
    if !readers.is_empty() {
        if !items.is_empty() { line(ui, t); }
        read_row(ui, row, readers, avatars, t);
    }
    pick
}

/// One entry: the whole row lights up under the pointer; waiting for the second tap it is a filled destructive button.
fn entry(ui: &mut egui::Ui, h: f32, action: Action, confirm: bool, t: &DesignTokens) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    let resp = crate::metrics::clickable(resp);
    let label = action.label(confirm);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let (ink, icon_ink) = if confirm { (t.on_accent, t.on_accent) } else if action == Action::Delete { (t.error, t.error) } else { (t.text, t.secondary) };
    let radius = ui.visuals().widgets.hovered.corner_radius;
    if confirm {
        ui.painter().rect_filled(rect, radius, rgb(t.error));
    } else if resp.is_pointer_button_down_on() || resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect, radius, rgb(t.selected));
    }
    let (m, big, (icon_x, text_x)) = (crate::metrics::get(), h >= CELL, columns(h));
    crate::icons::paint(ui.painter(), crate::dir::flip_pos(rect, pos2(rect.left() + icon_x, rect.center().y)), action.icon(), false, m.icon + if big { 2. } else { 0. }, rgb(icon_ink));
    let galley = ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(m.body + if big { 1. } else { 0. }), rgb(ink));
    let at = crate::dir::place(rect, pos2(rect.left() + text_x, rect.center().y - galley.size().y / 2.), galley.size().x);
    ui.painter().galley(at, galley, rgb(ink));
    resp.clicked()
}

/// Who read the message: the name of a single reader or how many they are, their small avatars at the far end. Not an entry: nothing to tap.
fn read_row(ui: &mut egui::Ui, h: f32, readers: &[matrix_engine::history::HistorySender], avatars: &crate::avatar::Avatars, t: &DesignTokens) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let name = |r: &matrix_engine::history::HistorySender| r.name.clone().unwrap_or_else(|| r.id.clone());
    let names = readers.iter().map(name).collect::<Vec<_>>().join(", ");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, i18n::t("Read by {names}").replace("{names}", &names)));
    let (m, big, (icon_x, text_x)) = (crate::metrics::get(), h >= CELL, columns(h));
    crate::icons::paint(ui.painter(), crate::dir::flip_pos(rect, pos2(rect.left() + icon_x, rect.center().y)), Icon::Eye, false, m.icon + if big { 2. } else { 0. }, rgb(t.secondary));
    let shown = readers.len().min(READ_MAX);
    let step = READ_SIZE * 0.7;
    let faces = READ_SIZE + (shown - 1) as f32 * step;
    for (i, r) in readers.iter().take(READ_MAX).enumerate() {
        let c = crate::dir::flip_pos(rect, pos2(rect.right() - 10. - READ_SIZE / 2. - (shown - 1 - i) as f32 * step, rect.center().y));
        let initials: String = name(r).trim_start_matches('@').chars().take(1).collect::<String>().to_uppercase();
        ui.painter().circle_filled(c, READ_SIZE / 2. + 1.5, rgb(t.surface)); // a ring of the menu's colour parts the overlapping faces
        crate::avatar::paint(ui, c, READ_SIZE, rgb(matrix_desktop::AVATAR_FALLBACK), &crate::avatar::lookup(avatars, r.avatar.as_deref()), &initials, 10., rgb(t.avatar_text));
    }
    let text = if readers.len() == 1 { names } else { readers.len().to_string() };
    let mut job = egui::text::LayoutJob::simple_singleline(text, egui::FontId::proportional(m.body + if big { 1. } else { 0. }), rgb(t.text));
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - text_x - faces - 20.).max(0.));
    let galley = ui.painter().layout_job(job);
    let at = crate::dir::place(rect, pos2(rect.left() + text_x, rect.center().y - galley.size().y / 2.), galley.size().x);
    ui.painter().galley(at, galley, rgb(t.text));
}

/// Runs a chosen entry. Delete and «close poll» act on the second tap.
pub fn apply(ctx: &egui::Context, s: &mut Session, action: Action) {
    match action {
        Action::Reply | Action::Edit => {
            s.begin(if action == Action::Reply { crate::composer::Mode::Reply } else { crate::composer::Mode::Edit });
            crate::composer::ask_focus(ctx, "");
        }
        Action::Thread => {
            let root = s.ops.selection().and_then(|id| match &id.id {
                matrix_domain::TimelineId::Server(id) => Some(id.clone()),
                _ => None,
            });
            s.close_menu();
            if let Some(root) = root {
                s.open_thread(root);
                crate::composer::ask_focus(ctx, crate::composer::THREAD);
            }
        }
        Action::Forward => {
            let from = s.ops.selection().and_then(|id| match &id.id {
                matrix_domain::TimelineId::Server(event) => Some((id.scope.clone(), event.clone())),
                _ => None,
            });
            s.close_menu();
            s.forward = from.map(|(scope, event)| crate::forward_picker::Open::new(scope, event));
        }
        Action::Copy => {
            if let Some(e) = selected(s) {
                ctx.copy_text(e.text.clone());
            }
            s.close_menu();
        }
        Action::Sticker => {
            let id = picture(s);
            let media = selected(s).and_then(|e| e.media.as_ref());
            let (animated, encrypted) = media.map_or((false, false), |m| (m.animated, m.encrypted));
            s.close_menu();
            if let Some(id) = id {
                s.sticker_from_message(id, animated, encrypted);
            }
        }
        Action::Share | Action::Save => {
            let file = file(selected(s)).map(|(id, name)| (id.clone(), name.to_owned()));
            s.close_menu();
            if let Some((id, name)) = file {
                if action == Action::Save { s.save(ctx, id, &name); }
                else if matrix_engine::video_file::openable_name(&name).is_some() { s.open_file(id, name); }
            }
        }
        Action::Pin | Action::Unpin => {
            let id = s.ops.selection().and_then(|id| match &id.id {
                matrix_domain::TimelineId::Server(id) => Some(id.clone()),
                _ => None,
            });
            s.close_menu();
            if let Some(id) = id {
                s.set_pin(id, action == Action::Pin);
            }
        }
        Action::EndPoll if s.confirm_end_poll => s.end_poll(),
        Action::EndPoll => s.confirm_end_poll = true,
        Action::Cancel => s.confirm_end_poll = false,
        Action::Report => {
            let found = reportable(s);
            s.close_menu();
            s.report = found.map(|(scope, event, sender)| crate::report::Dialog::new(scope, Some(event), sender));
        }
        Action::Delete if s.confirm_delete => s.delete(),
        Action::Delete => s.confirm_delete = true,
    }
}

/// Where the reaction bar and the action list go around a lifted bubble that stays where it is.
/// `area` is the room they may use (margins already taken off), `bar` and `list` their sizes.
/// Enough room on both sides: bar above, list below. Message near the bottom: both above it; near the top: both below.
/// A message taller than the room: over its visible part, bar at the top end and list at the bottom end.
pub fn place(area: Rect, bubble: Rect, bar: Vec2, list: Vec2) -> (Rect, Rect) {
    let bar = vec2(bar.x.min(area.width()), bar.y);
    let list = vec2(list.x.min(area.width()), list.y.min((area.height() - bar.y - GAP).max(ROW)));
    // The part of the bubble in view.
    let top = bubble.top().clamp(area.top(), area.bottom());
    let bottom = bubble.bottom().clamp(top, area.bottom());
    let (above, below) = (top - area.top(), area.bottom() - bottom);
    let (bh, lh) = (bar.y + GAP, list.y + GAP);
    let (bar_y, list_y) = if above >= bh && below >= lh {
        (top - bh, bottom + GAP)
    } else if above >= bh + lh {
        (top - bh, top - bh - lh)
    } else if below >= bh + lh {
        (bottom + GAP, bottom + GAP + bh)
    } else {
        let list_y = if below >= lh { bottom + GAP } else { area.bottom() - list.y };
        let bar_y = if above >= bh { top - bh } else { area.top() }.min(list_y - bh).max(area.top());
        (bar_y, list_y.max(bar_y + bh))
    };
    // On the bubble's side of the chat (own messages sit on the far side), never past the margins.
    let far = bubble.center().x > area.center().x;
    let x = |w: f32| if far { bubble.right() - w } else { bubble.left() }.clamp(area.left(), (area.right() - w).max(area.left()));
    (Rect::from_min_size(pos2(x(bar.x), bar_y), bar), Rect::from_min_size(pos2(x(list.x), list_y), list))
}

/// Opacity and scale of the menu `open` seconds after it appeared and `closing` seconds into its dismissal.
/// In: a short spring (ease-out-back from 0.9). Out: a fade. Reduce Motion: fades only.
pub fn anim(open: f32, closing: Option<f32>, reduce_motion: bool) -> (f32, f32) {
    let x = (open / OPEN_SECS).clamp(0., 1.);
    let (c1, c3) = (1.70158, 2.70158);
    let back = 1. + c3 * (x - 1.).powi(3) + c1 * (x - 1.).powi(2);
    let alpha = (1. - (1. - x).powi(3)) * closing.map_or(1., |c| 1. - (c / CLOSE_SECS).clamp(0., 1.));
    (alpha, if reduce_motion || closing.is_some() { 1. } else { 0.9 + 0.1 * back })
}

/// A long-pressed message: lifted over the dimmed chat until the menu is gone.
pub struct Lift {
    pub id: matrix_domain::ScopedTimelineId,
    /// The bubble on screen, followed every frame (new messages may push it).
    pub rect: Rect,
    /// The timeline's viewport: where the menu may go.
    pub view: Rect,
    opened: Instant,
    /// The engine answered and the bar and list came in.
    shown: Option<Instant>,
    closing: Option<Instant>,
    /// The full emoji grid replaced the list («+»).
    pub picker: bool,
    /// What was on screen last: drawn inert while it fades out (the selection is gone by then).
    react: bool,
    own: [bool; QUICK.len()],
    items: Vec<(Action, bool)>,
    readers: Vec<matrix_engine::history::HistorySender>,
}

impl Lift {
    pub fn new(id: matrix_domain::ScopedTimelineId, rect: Rect, view: Rect) -> Self {
        Self { id, rect, view, opened: Instant::now(), shown: None, closing: None, picker: false, react: false, own: [false; QUICK.len()], items: Vec::new(), readers: Vec::new() }
    }

    fn alpha(&self, now: Instant) -> f32 {
        anim((now - self.opened).as_secs_f32(), self.closing.map(|c| (now - c).as_secs_f32()), true).0
    }

    /// How far the bubble is lifted (0..1), for the timeline that draws it.
    pub fn lifted(&self) -> f32 {
        self.alpha(Instant::now())
    }
}

/// The layer the timeline paints the lifted bubble on.
pub fn lift_layer() -> egui::LayerId {
    egui::LayerId::new(egui::Order::Foreground, egui::Id::new("message-lift"))
}

/// A rounded card of the menu on its own layer; returns what `add` returns.
/// Its shadow goes on `under` (the scrim's layer): on the card's own layer it would darken the other card and the lifted bubble next to it.
fn card<R>(ctx: &egui::Context, under: &egui::Painter, name: &'static str, rect: Rect, radius: u8, alpha: f32, to_global: egui::emath::TSTransform, t: &DesignTokens, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let radius = CornerRadius::same(radius);
    under.add(egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha((56. * alpha) as u8) }.as_shape(rect, radius));
    let area = egui::Area::new(egui::Id::new(name)).order(egui::Order::Tooltip).fixed_pos(rect.min).constrain(false).sense(Sense::hover()).show(ctx, |ui| {
        ui.set_opacity(alpha);
        let (r, _) = ui.allocate_exact_size(rect.size(), Sense::hover());
        ui.painter().rect_filled(r, radius, rgb(t.surface));
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink(PAD)).layout(crate::dir::col()));
        inner.spacing_mut().item_spacing = Vec2::ZERO;
        add(&mut inner)
    });
    ctx.set_transform_layer(area.response.layer_id, to_global);
    ctx.move_to_top(area.response.layer_id);
    area.inner
}

/// The cards of the right-click menu (pill, list) as drawn, and the strip between two consecutive cards: where a press stays in the menu.
/// The corner beside a narrower card is outside.
pub fn in_menu(cards: &[Rect], at: Pos2) -> bool {
    cards.iter().any(|r| r.contains(at))
        || cards.windows(2).any(|w| Rect::from_min_max(pos2(w[0].left().max(w[1].left()), w[0].bottom()), pos2(w[0].right().min(w[1].right()), w[1].top())).contains(at))
}

/// A press this frame that is not in the menu (`in_menu` on the cards as drawn): what closes the right-click menu.
pub fn pressed_outside(ctx: &egui::Context, cards: &[Rect]) -> bool {
    let pressed = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos())).flatten();
    pressed.is_some_and(|p| !in_menu(cards, p))
}

/// Smallest rect around the cards: what the menu blocks from the timeline under it.
/// It also covers the corner beside a narrower card: a press there closes the menu and does not reach the timeline.
pub fn hull(cards: &[Rect]) -> Rect {
    cards.iter().fold(Rect::NOTHING, |a, r| a.union(*r))
}

/// Where `desktop_menu` keeps the hull of the previous frame.
pub fn hull_id() -> egui::Id {
    egui::Id::new("message-menu-hull")
}

/// The area of the right-click menu at `pos`, pushed back inside the window, with the cards `add` pushes into the Vec.
/// Over the cards it puts a blocking widget (no focus: it must not take a Tab) so a click on the gap or the margin never reaches the timeline;
/// the hull is saved for the next frame. Also returns the area's response (hit-tests the rect it had before the push, see `in_menu`) and whether a press landed outside the cards: the one close rule, for the app and the tests.
pub fn desktop_menu(ctx: &egui::Context, pos: Pos2, add: impl FnOnce(&mut egui::Ui, &mut Vec<Rect>)) -> (Vec<Rect>, Response, bool) {
    let mut cards = vec![];
    let area = egui::Area::new(egui::Id::new("message-menu")).order(egui::Order::Foreground).fixed_pos(pos).constrain_to(ctx.content_rect().shrink(8.)).show(ctx, |ui| crate::dir::popup(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 6.;
        if let Some(hull) = ui.data(|d| d.get_temp::<Rect>(hull_id())).filter(|h| h.is_positive()) { ui.interact(hull, hull_id().with("block"), Sense::CLICK | Sense::DRAG); }
        add(ui, &mut cards);
    }));
    ctx.data_mut(|d| d.insert_temp(hull_id(), hull(&cards)));
    let outside = pressed_outside(ctx, &cards);
    (cards, area.response, outside)
}

/// The round chevron that unfolds the full emoji grid: down, up once it is open.
fn more_button(ui: &mut egui::Ui, rect: Rect, id: egui::Id, open: bool, label: &str, t: &DesignTokens) -> bool {
    let resp = crate::metrics::clickable(ui.interact(rect, id, Sense::click()));
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, open, label));
    let hot = resp.hovered() || resp.has_focus() || resp.is_pointer_button_down_on();
    let r = (rect.width().min(rect.height()) / 2. - 5.).min(15.);
    ui.painter().circle_filled(rect.center(), r, rgb(if hot { t.selected } else { t.input }));
    if resp.has_focus() {
        ui.painter().circle_stroke(rect.center(), r, ui.visuals().selection.stroke);
    }
    crate::icons::paint(ui.painter(), rect.center(), if open { Icon::CaretUp } else { Icon::CaretDown }, false, r * 1.1, rgb(if hot { t.text } else { t.secondary }));
    resp.clicked()
}

/// State of the expand button; the menu clears it each time it opens.
pub const MORE_ID: &str = "message-menu-react-more";
/// Space between the emoji of the right-click menu.
pub const QUICK_GAP: f32 = 2.;

/// The full grid is unfolded under the quick row.
pub fn more_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new(MORE_ID))).unwrap_or(false) || (cfg!(debug_assertions) && matrix_desktop::hooks::var_os("GNOBBI_DEBUG_REACTIONS_MORE").is_some())
}

/// Side of an emoji of the right-click menu, cut down so eight of them fit a narrow phone screen.
pub fn quick_side(ui: &egui::Ui) -> f32 {
    let wanted = crate::metrics::button().max(38.);
    wanted.min((crate::dir::fit(ui, 8. * wanted + 7. * QUICK_GAP) - 7. * QUICK_GAP) / 8.)
}

/// The reactions of the desktop message menu: the quick row always shown, ending in a chevron that opens the full grid in place.
/// `own` tells which emoji the user already reacted with. Returns the emoji tapped.
pub fn reaction_rows(ui: &mut egui::Ui, own: &dyn Fn(&str) -> bool, t: &DesignTokens) -> Option<&'static str> {
    ui.spacing_mut().item_spacing = Vec2::splat(QUICK_GAP);
    let side = quick_side(ui);
    let id = egui::Id::new(MORE_ID);
    let open = more_open(ui.ctx());
    let (cell, mut pick) = (vec2(side, side), None);
    ui.horizontal(|ui| {
        for (name, emoji) in QUICK {
            if crate::metrics::emoji_cell(ui, cell, (cell.x.min(cell.y) * 0.68).clamp(22., 30.), name, emoji, own(emoji), true, t).clicked() { pick = Some(emoji); }
        }
        let (rect, _) = ui.allocate_exact_size(cell, Sense::hover());
        if more_button(ui, rect, id.with("button"), open, i18n::t("More reactions"), t) {
            ui.data_mut(|d| d.insert_temp(id, !open));
        }
    });
    if open && let Some(emoji) = crate::emoji_picker::picker(ui, id.with("picker"), vec2(8. * side + 7. * QUICK_GAP, (ui.ctx().content_rect().height() - 80. - side).clamp(120., PICKER_HEIGHT)), Default::default(), own, t) {
        pick = Some(emoji);
    }
    pick
}

/// What a tap in the menu chose.
enum Pick {
    React(&'static str),
    Picker,
    Do(Action),
}

/// Draws the touch menu of the lifted message, if any, and runs what is chosen.
pub fn show(ctx: &egui::Context, s: &mut Session, t: &DesignTokens) {
    let Some(mut lift) = s.lift.take() else { return };
    let now = Instant::now();
    let reset = |ctx: &egui::Context| ctx.set_transform_layer(lift_layer(), egui::emath::TSTransform::IDENTITY);
    if s.menu.is_some() && s.ops.selection() == Some(&lift.id) && s.ops.inspection_error().is_some() {
        s.close_menu(); // the engine offers nothing for this event: let the bubble down
    }
    let open = s.menu.is_some() && s.ops.selection() == Some(&lift.id);
    if !open && lift.closing.is_none() {
        lift.closing = Some(now);
    }
    if lift.closing.is_some_and(|c| (now - c).as_secs_f32() >= CLOSE_SECS) {
        return reset(ctx);
    }
    if open && let Some((p, items)) = entries(s) {
        (lift.react, lift.items, lift.readers) = (p.react, items, readers(s));
        lift.own = QUICK.map(|(_, emoji)| s.reacted(emoji));
        lift.shown.get_or_insert(now);
    }
    #[cfg(debug_assertions)]
    if matrix_desktop::hooks::var_os("GNOBBI_DEBUG_LONGPRESS_PICKER").is_some() {
        lift.picker = true; // test hook: the emoji grid, for screenshots
    }
    let reduce = crate::mobile::reduce_motion();
    let dim = lift.alpha(now);
    // Dimmed chat under everything of the menu: a tap or a pull down on it closes the menu. shortcut: no blur (egui has none); dim only.
    let screen = ctx.viewport_rect();
    // Three orders keep the stack fixed whatever was created or touched first: scrim (Middle) < bubble (Foreground) < cards (Tooltip).
    let scrim = egui::Area::new(egui::Id::new("message-scrim")).order(egui::Order::Middle).fixed_pos(screen.min).constrain(false).sense(Sense::hover()).show(ctx, |ui| {
        let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
        // The dialogs' scrim; a dark theme needs more of it for the lifted bubble to stand out. Own painter: the area's stops at the safe area.
        let strength = (matrix_desktop::SCRIM & 0xff) as f32 * if ui.visuals().dark_mode { 1.5 } else { 1. };
        egui::Painter::new(ui.ctx().clone(), ui.layer_id(), screen).rect_filled(rect, 0., Color32::from_black_alpha((strength * dim) as u8));
        resp
    });
    ctx.move_to_top(scrim.response.layer_id);
    let under = egui::Painter::new(ctx.clone(), scrim.response.layer_id, screen);
    // The bubble (painted by the timeline on its own layer): slightly bigger, around its centre.
    let grow = if reduce { 1. } else { 1. + 0.02 * dim };
    ctx.set_transform_layer(lift_layer(), egui::emath::TSTransform::new(lift.rect.center().to_vec2() * (1. - grow), grow));
    ctx.move_to_top(lift_layer());
    let mut pick = None;
    if let Some(shown) = lift.shown {
        let (alpha, scale) = anim((now - shown).as_secs_f32(), lift.closing.map(|c| (now - c).as_secs_f32()), reduce);
        // Room for the menu: the timeline's viewport inside the safe area; when that is too short (keyboard up) it may cover the composer.
        let safe = ctx.content_rect();
        let rows = if lift.picker { PICKER_HEIGHT } else { body_height(&lift.items, lift.readers.len(), ROW) };
        let bar_size = if lift.react { vec2((QUICK.len() + 1) as f32 * CELL + 2. * PAD, CELL + 2. * PAD) } else { Vec2::ZERO };
        let list_size = if rows > 0. { vec2(WIDTH, rows + 2. * PAD) } else { Vec2::ZERO };
        let mut area = lift.view.intersect(safe).shrink2(vec2(MARGIN, GAP));
        if area.height() < bar_size.y + list_size.y + 2. * GAP {
            area.max.y = safe.bottom() - MARGIN;
        }
        let (bar, list) = place(area, lift.rect, bar_size, list_size);
        #[cfg(debug_assertions)]
        if matrix_desktop::hooks::var_os("GNOBBI_DEBUG_LONGPRESS_MSG").is_some() {
            // Test hook: the geometry in points, for the scripts that measure the screenshots.
            let r = |r: Rect| format!("{:.1},{:.1},{:.1},{:.1}", r.left(), r.top(), r.right(), r.bottom());
            matrix_domain::qeprintln!("touch-menu zoom {:.2} screen {} safe {} view {} bubble {} bar {} list {}", ctx.zoom_factor(), r(screen), r(safe), r(lift.view), r(lift.rect), r(bar), r(list));
        }
        // Both cards grow out of the bubble's corner between them.
        let pivot = pos2(if lift.rect.center().x > area.center().x { bar.right() } else { bar.left() }, lift.rect.center().y.clamp(area.top(), area.bottom()));
        let spring = egui::emath::TSTransform::new(pivot.to_vec2() * (1. - scale), scale);
        if lift.react {
            card(ctx, &under, "message-reactions", bar, (bar.height() / 2.) as u8, alpha, spring, t, |ui| {
                ui.horizontal(|ui| {
                    let size = vec2(ui.available_width() / (QUICK.len() + 1) as f32, CELL);
                    for ((name, emoji), on) in QUICK.into_iter().zip(lift.own) {
                        if crate::metrics::emoji_cell(ui, size, (size.x.min(size.y) * 0.68).clamp(22., 30.), name, emoji, on, true, t).clicked() {
                            pick = Some(Pick::React(emoji));
                        }
                    }
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    if more_button(ui, rect, ui.id().with("more"), lift.picker, i18n::t("Emoji"), t) {
                        pick = Some(Pick::Picker);
                    }
                });
            });
        }
        if rows > 0. {
            card(ctx, &under, "message-actions", list, RADIUS, alpha, spring, t, |ui| {
                let mine: Vec<String> = s.selected_reactions().into_iter().filter(|r| r.mine).map(|r| r.key).collect();
                if lift.picker {
                    let own = |e: &str| mine.iter().any(|k| k == e);
                    if let Some(emoji) = crate::emoji_picker::picker(ui, egui::Id::new("message-picker"), vec2(ui.available_width(), PICKER_HEIGHT), Default::default(), &own, t) {
                        pick = Some(Pick::React(emoji));
                    }
                    return;
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if let Some(action) = body(ui, &lift.items, &lift.readers, &s.avatars, ROW, t) {
                        pick = Some(Pick::Do(action));
                    }
                });
            });
        }
    }
    if dim < 1. || lift.closing.is_some() || lift.shown.is_none_or(|at| (now - at).as_secs_f32() < OPEN_SECS) {
        ctx.request_repaint();
    }
    if !open {
        s.lift = Some(lift);
        return;
    }
    let pulled = scrim.inner.dragged() && ctx.input(|i| i.pointer.press_origin().zip(i.pointer.interact_pos())).is_some_and(|(from, to)| to.y - from.y > 40.);
    match pick {
        Some(Pick::Picker) => lift.picker = !lift.picker,
        Some(Pick::React(emoji)) => s.react(emoji),
        Some(Pick::Do(action)) => {
            apply(ctx, s, action);
        }
        None if scrim.inner.clicked() || pulled => s.close_menu(),
        None => {}
    }
    s.lift = Some(lift);
}

#[cfg(test)]
mod tests {
    #[test]
    fn forward_uses_share_fat_icon() {
        assert_eq!(super::Action::Forward.icon().ch(), '\u{ed52}');
    }

    use super::*;

    const P: Pos2 = pos2(100., 300.);

    #[test]
    fn long_press_fires_once_after_the_hold() {
        let mut lp = LongPress::default();
        assert_eq!(lp.step(0., Some((P, true)), Some(P), false), None);
        assert_eq!(lp.step(0.2, None, Some(P + vec2(3., -4.)), false), None, "too early");
        assert_eq!(lp.step(0.36, None, Some(P + vec2(3., -4.)), false), Some(P), "fires at the pressed point");
        assert_eq!(lp.step(0.36, None, Some(P), false), Some(P), "the same frame gives the same answer to a second timeline");
        assert_eq!(lp.step(0.5, None, Some(P), false), None, "once per press");
        assert_eq!(lp.step(2., None, Some(P), false), None);
    }

    #[test]
    fn long_press_gives_way_to_tap_scroll_and_back_swipe() {
        // A tap: released before the hold.
        let mut lp = LongPress::default();
        lp.step(0., Some((P, true)), Some(P), false);
        assert_eq!(lp.step(0.1, None, None, false), None);
        assert_eq!(lp.step(0.5, None, None, false), None);
        // The finger drags (scroll or swipe): past the slop the press is lost for good, even if it comes back.
        let mut lp = LongPress::default();
        lp.step(0., Some((P, true)), Some(P), false);
        assert_eq!(lp.step(0.1, None, Some(P + vec2(0., SLOP + 1.)), false), None);
        assert_eq!(lp.step(0.5, None, Some(P), false), None);
        // The view scrolled under a still finger (wheel, momentum).
        let mut lp = LongPress::default();
        lp.step(0., Some((P, true)), Some(P), false);
        assert_eq!(lp.step(0.1, None, Some(P), true), None);
        assert_eq!(lp.step(0.5, None, Some(P), false), None);
        // Pressed in the back-swipe strip: never a long press.
        let mut lp = LongPress::default();
        lp.step(0., Some((pos2(5., 300.), false)), Some(pos2(5., 300.)), false);
        assert_eq!(lp.step(0.5, None, Some(pos2(5., 300.)), false), None);
        // A new press starts a new count.
        assert_eq!(lp.step(1., Some((P, true)), Some(P), false), None);
        assert_eq!(lp.step(1.35, None, Some(P), false), Some(P));
    }

    fn area() -> Rect {
        Rect::from_min_max(pos2(16., 100.), pos2(386., 760.))
    }
    const BAR: Vec2 = vec2(316., 52.);
    const LIST: Vec2 = vec2(280., 248.);

    fn inside(outer: Rect, r: Rect) -> bool {
        outer.contains_rect(r)
    }

    #[test]
    fn menu_goes_around_a_message_in_the_middle() {
        let bubble = Rect::from_min_max(pos2(200., 300.), pos2(378., 340.)); // own message, on the right
        let (bar, list) = place(area(), bubble, BAR, LIST);
        assert_eq!((bar.bottom(), list.top()), (300. - GAP, 340. + GAP));
        assert_eq!((bar.right(), list.right()), (378., 378.), "aligned to the bubble's far edge");
        assert!(inside(area(), bar) && inside(area(), list));
        // Someone else's message: aligned to its near edge, pushed inside the margin when the bar is wider than the room left.
        let theirs = Rect::from_min_max(pos2(60., 300.), pos2(180., 340.));
        let (bar, list) = place(area(), theirs, BAR, LIST);
        assert_eq!((bar.left(), list.left()), (60., 60.));
        let (bar, _) = place(area(), theirs.translate(vec2(40., 0.)), BAR, LIST);
        assert_eq!(bar.right(), 386.);
    }

    #[test]
    fn menu_flips_at_the_ends_of_the_screen() {
        // Last message, just above the composer: bar next to it, list above the bar.
        let low = Rect::from_min_max(pos2(200., 710.), pos2(378., 750.));
        let (bar, list) = place(area(), low, BAR, LIST);
        assert_eq!(bar.bottom(), 710. - GAP);
        assert_eq!(list.bottom(), bar.top() - GAP);
        assert!(inside(area(), bar) && inside(area(), list));
        // First message under the header: bar below it, list below the bar.
        let high = Rect::from_min_max(pos2(60., 104.), pos2(180., 144.));
        let (bar, list) = place(area(), high, BAR, LIST);
        assert_eq!((bar.top(), list.top()), (144. + GAP, 144. + GAP + BAR.y + GAP));
        assert!(inside(area(), bar) && inside(area(), list));
    }

    #[test]
    fn menu_covers_the_visible_part_of_a_message_taller_than_the_screen() {
        let tall = Rect::from_min_max(pos2(60., -400.), pos2(340., 1500.));
        let (bar, list) = place(area(), tall, BAR, LIST);
        assert_eq!((bar.top(), list.bottom()), (100., 760.));
        assert!(!bar.intersects(list));
        // Its end is in view with room for the list only: the list goes under it, the bar stays at the top of the screen.
        let (bar, list) = place(area(), tall.translate(vec2(0., -1020.)), BAR, LIST);
        assert_eq!((bar.top(), list.top()), (100., 480. + GAP));
        // Room for both under its end.
        let (bar, list) = place(area(), tall.translate(vec2(0., -1100.)), BAR, LIST);
        assert_eq!((bar.top(), list.top()), (400. + GAP, 400. + GAP + BAR.y + GAP));
        // Scrolled out below the room (cannot happen with a press, must not panic or leave the room).
        let (bar, list) = place(area(), tall.translate(vec2(0., 1300.)), BAR, LIST);
        assert!(inside(area(), bar) && inside(area(), list));
    }

    #[test]
    fn menu_fits_a_narrow_or_short_room() {
        // 300 pt wide screen: nothing is wider than the room between the margins.
        let narrow = Rect::from_min_max(pos2(16., 100.), pos2(284., 760.));
        let (bar, list) = place(narrow, Rect::from_min_max(pos2(150., 300.), pos2(276., 340.)), BAR, LIST);
        assert_eq!((bar.width(), list.width()), (268., 268.));
        assert!(inside(narrow, bar) && inside(narrow, list));
        // Keyboard up: the list is cut to the room (it scrolls) and never overlaps the bar.
        let short = Rect::from_min_max(pos2(16., 100.), pos2(386., 300.));
        let (bar, list) = place(short, Rect::from_min_max(pos2(200., 180.), pos2(378., 220.)), BAR, LIST);
        assert!(inside(short, bar) && inside(short, list) && !bar.intersects(list), "{bar:?} {list:?}");
    }

    /// The full emoji grid (the picker replaces the entries) under a long press on the last message of a 436 pt phone, own message in the bottom right corner.
    #[test]
    fn the_emoji_grid_of_the_last_message_stays_in_the_room_on_a_phone() {
        let room = Rect::from_min_max(pos2(16., 100.), pos2(420., 760.));
        let grid = vec2(WIDTH, PICKER_HEIGHT + 2. * PAD);
        for bubble in [Rect::from_min_max(pos2(250., 710.), pos2(418., 750.)), Rect::from_min_max(pos2(20., 710.), pos2(200., 750.)), Rect::from_min_max(pos2(250., 600.), pos2(418., 760.))] {
            let (bar, list) = place(room, bubble, BAR, grid);
            assert!(inside(room, bar) && inside(room, list) && !bar.intersects(list), "{bubble:?}: {bar:?} {list:?}");
        }
    }

    #[test]
    fn entries_follow_permissions_and_message_type() {
        use Action::*;
        let none = MessagePermissions::default();
        let all = MessagePermissions { reply: true, edit: true, redact: true, react: true, forward: false };
        // Own text message.
        assert_eq!(actions(all, true, false, false, None), [Reply, Thread, Copy, Edit, Delete]);
        // A forwardable message gets «Forward» right after the replies.
        assert_eq!(actions(MessagePermissions { forward: true, ..all }, true, false, false, None), [Reply, Thread, Forward, Copy, Edit, Delete]);
        // Someone else's text: no edit, no delete; a moderator may delete it.
        let theirs = MessagePermissions { reply: true, react: true, ..none };
        assert_eq!(actions(theirs, true, false, false, None), [Reply, Thread, Copy]);
        assert_eq!(actions(MessagePermissions { redact: true, ..theirs }, true, false, false, None), [Reply, Thread, Copy, Delete]);
        // A file without a caption: nothing to copy.
        assert_eq!(actions(theirs, false, false, false, None), [Reply, Thread]);
        // A picture or a sticker: it can join the own stickers; with a caption the caption can be copied.
        assert_eq!(actions(theirs, false, true, false, None), [Reply, Thread, Sticker]);
        assert_eq!(actions(MessagePermissions { edit: false, ..all }, true, true, false, None), [Reply, Thread, Copy, Sticker, Delete]);
        // Own open poll.
        assert_eq!(actions(MessagePermissions { edit: false, ..all }, false, false, true, None), [Reply, Thread, EndPoll, Delete]);
        // Read-only room, deleted message.
        // Pinning: no entry without the right, else «Pin» or «Unpin» right after «Forward».
        assert_eq!(actions(MessagePermissions { forward: true, ..all }, true, false, false, Some(false)), [Reply, Thread, Forward, Pin, Copy, Edit, Delete]);
        assert_eq!(actions(theirs, false, false, false, Some(true)), [Reply, Thread, Unpin]);
        assert_eq!(actions(none, false, false, false, None), []);
        assert_eq!(actions(none, true, false, false, None), [Copy]);
    }

    #[test]
    fn delete_is_always_the_last_entry_and_nothing_repeats() {
        // Every mix of permissions and message kind (text, picture or sticker, own poll).
        for bits in 0..128u32 {
            let on = |n: u32| bits & (1 << n) != 0;
            let p = MessagePermissions { reply: on(0), edit: on(1), redact: on(2), react: on(3), forward: false };
            let list = actions(p, on(4), on(5), on(6), None);
            assert_eq!(list.contains(&Action::Delete), p.redact);
            assert!(list.iter().position(|a| *a == Action::Delete).is_none_or(|i| i == list.len() - 1), "{list:?}");
            assert!(list.iter().all(|a| list.iter().filter(|b| *b == a).count() == 1), "{list:?}");
            // The states of the second tap keep the order: «Cancel» only right under a poll waiting to be closed.
            for (delete, poll) in [(false, false), (true, false), (false, true), (true, true)] {
                let rows = with_state(list.clone(), delete, poll);
                assert_eq!(rows.iter().map(|(a, _)| *a).filter(|a| *a != Action::Cancel).collect::<Vec<_>>(), list);
                assert_eq!(rows.last().map(|(a, c)| (*a, *c)).filter(|(a, _)| *a == Action::Delete), p.redact.then_some((Action::Delete, delete)));
                let cancel = rows.iter().position(|(a, _)| *a == Action::Cancel);
                assert_eq!(cancel.is_some(), poll && on(6));
                assert!(cancel.is_none_or(|i| rows[i - 1] == (Action::EndPoll, true)));
            }
        }
    }

    #[test]
    fn touch_file_entries_preserve_forward_pin_and_delete() {
        use matrix_domain::TimelineId;
        use matrix_engine::operations::{MessageDetails, OperationResult};
        use matrix_engine::history::MediaKind;
        crate::mobile::FORCE_TOUCH.set(true);
        let dir = std::env::temp_dir().join(format!("gnobbi-file-menu-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        s.pins_may = true;
        for (name, redacted, expected) in [
            ("a.pdf", false, vec!["Reply", "Reply in thread", "Forward", "Pin", "Share", "Save", "Delete"]),
            ("a.exe", false, vec!["Reply", "Reply in thread", "Forward", "Pin", "Save", "Delete"]),
            ("a.pdf", true, vec!["Reply", "Reply in thread", "Forward", "Pin", "Delete"]),
        ] {
            let mut e = crate::timeline::test_media("$file", MediaKind::File, "File", Some(1024));
            e.attachment_name = Some(name.into());
            e.outgoing = true;
            e.redacted = redacted;
            e.text.clear();
            let TimelineId::Server(target) = e.id.id.clone() else { unreachable!() };
            let id = e.id.clone();
            s.messages = Some(matrix_desktop::DemoHistory::seeded(id.scope.clone(), e));
            assert!(s.ops.select(id));
            let tag = s.ops.selection_tag().unwrap().clone();
            let permissions = MessagePermissions { reply: true, forward: true, redact: true, ..Default::default() };
            assert!(s.ops.apply(OperationResult::Inspected { tag, target, details: Ok(MessageDetails { body: String::new(), permissions }) }));
            let (_, rows) = entries(&s).unwrap();
            assert_eq!(rows.iter().map(|(a, confirm)| a.label(*confirm)).collect::<Vec<_>>(), expected);
            s.close_menu();
        }
        let items = [(Action::Share, false), (Action::Save, false)];
        let (names, _) = crate::media_cards::probe::press(vec2(360., 200.), None, |ui| {
            body(ui, &items, &[], &Default::default(), CELL, &matrix_desktop::DARK);
        });
        assert_eq!(names, ["Share", "Save"]);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn entries_by_kind_of_message() {
        use Action::*;
        let own = MessagePermissions { reply: true, edit: true, redact: true, react: true, forward: false };
        let theirs = MessagePermissions { reply: true, edit: false, redact: false, react: true, forward: false };
        // (permissions, text to copy, picture or sticker) as `entries` reads them from the message.
        assert_eq!(actions(own, true, false, false, None), [Reply, Thread, Copy, Edit, Delete], "own text");
        assert_eq!(actions(theirs, true, false, false, None), [Reply, Thread, Copy], "someone else's text");
        assert_eq!(actions(MessagePermissions { edit: false, ..own }, false, true, false, None), [Reply, Thread, Sticker, Delete], "own sticker");
        assert_eq!(actions(theirs, false, true, false, None), [Reply, Thread, Sticker], "someone else's sticker");
    }

    #[test]
    fn the_body_is_as_tall_as_its_rows_lines_and_readers() {
        let rows = |n: usize, delete: bool| (0..n).map(|i| (if delete && i == n - 1 { Action::Delete } else { Action::Reply }, false)).collect::<Vec<_>>();
        assert_eq!(body_height(&rows(3, false), 0, 36.), 108.);
        assert_eq!(body_height(&rows(3, true), 0, 36.), 108. + DIVIDER, "a line before Delete");
        assert_eq!(body_height(&rows(1, true), 0, 36.), 36., "Delete alone: no line");
        assert_eq!(body_height(&rows(3, true), 2, 48.), 4. * 48. + 2. * DIVIDER, "readers: a line and a row");
        assert_eq!(body_height(&[], 1, 48.), 48.);
        // What is drawn takes exactly that (the long-press card is sized from it).
        let ctx = crate::icons::test_context();
        let readers = [matrix_engine::history::HistorySender::new("@b:t", Some("Bruno"))];
        for (items, readers) in [(rows(3, true), &readers[..]), (rows(2, false), &[][..]), (rows(1, true), &readers[..])] {
            let mut h = 0.;
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400., 600.))), ..Default::default() }, |ui| {
                let top = ui.cursor().top();
                body(ui, &items, readers, &Default::default(), 36., &matrix_desktop::DARK);
                h = ui.cursor().top() - top;
            });
            out.textures_delta.clear();
            assert_eq!(h, body_height(&items, readers.len(), 36.));
        }
    }

    #[test]
    fn animation_springs_in_fades_out_and_respects_reduce_motion() {
        let near = |(a, s): (f32, f32), (ea, es): (f32, f32)| (a - ea).abs() < 1e-4 && (s - es).abs() < 1e-4;
        assert!(near(anim(0., None, false), (0., 0.9)));
        let (alpha, scale) = anim(OPEN_SECS * 0.7, None, false);
        assert!(alpha > 0.9 && scale > 1., "overshoots before settling: {alpha} {scale}");
        assert!(near(anim(1., None, false), (1., 1.)));
        assert!(near(anim(1., Some(CLOSE_SECS / 2.), false), (0.5, 1.)));
        assert!(near(anim(1., Some(1.), false), (0., 1.)));
        // Reduce Motion: opacity only.
        assert_eq!(anim(0., None, true).1, 1.);
        assert_eq!(anim(OPEN_SECS / 2., None, true).1, 1.);
    }

    #[test]
    fn quick_reactions_have_translated_names() {
        // The names are dynamic keys the coverage scan cannot see.
        for (name, emoji) in QUICK {
            assert_ne!(matrix_desktop::i18n::tr("it", "", name), name, "{emoji} {name} lacks an Italian name");
        }
    }

    /// What one frame of the stand-in menu showed and did.
    struct Out { pill: Rect, list: Rect, timeline_clicked: bool, closed: bool, closed_by_old_rule: bool }

    /// Draws the right-click menu through `desktop_menu`, the function `message_menu` uses (stand-in cards), over a clickable background,
    /// with the close rule `desktop_menu` returns; `closed_by_old_rule` is the rule before the fix (`area.response.contains_pointer()`).
    fn frame(ctx: &egui::Context, size: Vec2, events: Vec<egui::Event>, at: Pos2) -> Out {
        frame_with(ctx, size, events, at, 0.)
    }

    /// `frame` with the entries card `list_h` tall at least (the real one is about 200 pt, the stand-in has no entries).
    fn frame_with(ctx: &egui::Context, size: Vec2, events: Vec<egui::Event>, at: Pos2, list_h: f32) -> Out {
        let t = matrix_desktop::Theme::Dark.tokens();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), events, ..Default::default() };
        let mut out = Out { pill: Rect::NOTHING, list: Rect::NOTHING, timeline_clicked: false, closed: false, closed_by_old_rule: false };
        let mut full = ctx.run_ui(input, |ui| {
            out.timeline_clicked = ui.interact(ui.max_rect(), egui::Id::new("timeline"), Sense::click()).clicked();
            let ctx = ui.ctx().clone();
            let (rects, area, outside) = desktop_menu(&ctx, at, |ui, rects| {
                let card = egui::Frame::menu(ui.style());
                rects.push(card.show(ui, |ui| reaction_rows(ui, &|_| false, &t)).response.rect);
                rects.push(card.show(ui, |ui| { ui.set_width(200.); ui.set_min_height(list_h); }).response.rect);
            });
            out.closed = outside;
            out.closed_by_old_rule = ctx.input(|i| i.pointer.any_pressed()) && !area.contains_pointer();
            (out.pill, out.list) = (rects[0], rects[1]);
        });
        full.textures_delta.clear();
        out
    }

    fn press(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    /// A menu opened at `at` in a window of `size`, settled after a few frames.
    fn open_at(size: Vec2, at: Pos2) -> (egui::Context, Out) {
        let ctx = egui::Context::default();
        let mut last = frame(&ctx, size, vec![], at);
        for _ in 0..3 { last = frame(&ctx, size, vec![], at); }
        (ctx, last)
    }

    fn quick_side_for_test() -> f32 {
        crate::metrics::button().max(38.)
    }

    /// Where the chevron (last cell of the pill) and the first emoji are; 8 is the pill's inner margin (`Frame::menu`).
    fn arrow(pill: Rect) -> Pos2 { pos2(pill.right() - 8. - quick_side_for_test() / 2., pill.top() + 8. + quick_side_for_test() / 2.) }
    fn first_emoji(pill: Rect) -> Pos2 { pos2(pill.left() + 8. + quick_side_for_test() / 2., pill.top() + 8. + quick_side_for_test() / 2.) }

    /// Clicks `target`; returns (menu closed on the press, timeline reached by press or release).
    fn click(ctx: &egui::Context, size: Vec2, at: Pos2, target: Pos2) -> (bool, bool) {
        frame(ctx, size, vec![egui::Event::PointerMoved(target)], at);
        let down = frame(ctx, size, vec![press(target, true)], at);
        let up = frame(ctx, size, vec![press(target, false)], at);
        (down.closed || up.closed, down.timeline_clicked || up.timeline_clicked)
    }

    #[test]
    fn the_reaction_pill_stays_clickable_and_blocks_the_timeline_at_every_edge() {
        let size = vec2(400., 600.);
        for at in [pos2(20., 300.), pos2(380., 300.), pos2(5., 300.), pos2(200., 3.), pos2(200., 595.), pos2(380., 595.)] {
            let (ctx, Out { pill, list, .. }) = open_at(size, at);
            assert!(Rect::from_min_size(Pos2::ZERO, size).shrink(8.).contains_rect(pill.union(list)), "8 pt margin at {at:?}: {pill:?} {list:?}");
            // The arrow, an emoji, and the strip of the pill margin above the cells.
            for target in [arrow(pill), first_emoji(pill), pos2(pill.center().x, pill.top() + 1.)] {
                assert!(in_menu(&[pill, list], target), "{target:?} outside the menu at {at:?}");
                let (closed, reached) = click(&ctx, size, at, target);
                assert!(!closed && !reached, "the click on {target:?} closed the menu ({closed}) or reached the timeline ({reached}) at {at:?}");
            }
            // The gap between the cards neither closes the menu nor reaches the timeline.
            let gap = pos2(pill.center().x, (pill.bottom() + list.top()) / 2.);
            let (closed, reached) = click(&ctx, size, at, gap);
            assert!(!closed && !reached, "the click in the gap {gap:?} closed the menu ({closed}) or reached the timeline ({reached}) at {at:?}");
        }
    }

    #[test]
    fn a_press_in_the_gap_between_the_cards_keeps_the_menu() {
        let size = vec2(400., 600.);
        for at in [pos2(20., 300.), pos2(380., 300.)] {
            let (ctx, Out { pill, list, .. }) = open_at(size, at);
            let gap = pos2(pill.center().x, (pill.bottom() + list.top()) / 2.);
            assert!(!click(&ctx, size, at, gap).0, "the press in the gap {gap:?} closed the menu at {at:?}");
        }
    }

    #[test]
    fn the_arrow_at_the_right_edge_opens_the_grid_and_keeps_the_menu() {
        let size = vec2(400., 600.);
        let at = pos2(390., 300.);
        let (ctx, Out { pill, .. }) = open_at(size, at);
        assert!(!more_open(&ctx));
        let (closed, reached) = click(&ctx, size, at, arrow(pill));
        assert!(!closed && !reached, "arrow click: closed {closed}, reached the timeline {reached}");
        assert!(more_open(&ctx), "the grid did not open");
        let mut grown = frame(&ctx, size, vec![], at);
        for _ in 0..5 { grown = frame(&ctx, size, vec![], at); }
        assert!(grown.pill.height() > pill.height() * 2., "the pill did not grow into the grid: {pill:?} -> {:?}", grown.pill);
        assert!(Rect::from_min_size(Pos2::ZERO, size).shrink(8.).contains_rect(grown.pill.union(grown.list)), "the open grid leaves the window: {:?}", grown.pill);
        // The grid is part of the pill: a second click on the chevron folds it back, still not closing the menu.
        // The open grid is wider than the quick row: the chevron stays on the row, at the same offset from the pill's left edge.
        let chevron = pos2(grown.pill.left() + (arrow(pill).x - pill.left()), arrow(pill).y - pill.top() + grown.pill.top());
        let (closed, reached) = click(&ctx, size, at, chevron);
        assert!(!closed && !reached && !more_open(&ctx), "second arrow click: closed {closed}, reached {reached}, open {}", more_open(&ctx));
    }

    #[test]
    fn a_press_really_outside_closes_the_menu_and_one_beside_the_narrow_list_too() {
        let size = vec2(400., 600.);
        let at = pos2(390., 300.);
        let (ctx, Out { pill, list, .. }) = open_at(size, at);
        assert!(pill.right() > list.right() + 20., "the stand-in list must be narrower than the pill: {pill:?} {list:?}");
        for far in [pos2(2., 2.), pos2(pill.left() - 5., pill.center().y), pos2(pill.center().x, pill.top() - 5.), pos2(pill.center().x, list.bottom() + 5.), pos2(pill.right() - 5., list.center().y)] {
            assert!(!in_menu(&[pill, list], far), "{far:?} is inside");
            assert!(click(&ctx, size, at, far).0, "the press at {far:?} did not close the menu");
        }
    }

    #[test]
    fn the_old_rule_misses_the_arrow_of_a_pushed_menu_but_not_a_menu_that_was_not_pushed() {
        let size = vec2(400., 600.);
        for (at, pushed) in [(pos2(390., 300.), true), (pos2(20., 300.), false)] {
            let (ctx, Out { pill, .. }) = open_at(size, at);
            frame(&ctx, size, vec![egui::Event::PointerMoved(arrow(pill))], at);
            let down = frame(&ctx, size, vec![press(arrow(pill), true)], at);
            assert!(!down.closed, "the fixed rule must keep the menu at {at:?}");
            // Canary for the premise of the fix: if egui stops shifting the hit-test rect, the extra block and `in_menu` can go.
            assert_eq!(down.closed_by_old_rule, pushed, "old rule at {at:?}");
        }
    }

    /// The grid opened from the chevron of a menu at the bottom edge, the right edge and the bottom right corner of a 1280x800 window:
    /// the press is not an outside press (the area is pushed up, so `Response::contains_pointer` still sees the rect before the push),
    /// the grid opens and the cards end up inside the window.
    #[test]
    fn the_arrow_opens_the_grid_inside_the_window_at_the_bottom_and_the_corner() {
        let size = vec2(1280., 800.);
        let window = Rect::from_min_size(Pos2::ZERO, size).shrink(8.);
        for at in [pos2(600., 480.), pos2(600., 722.), pos2(600., 795.), pos2(1270., 400.), pos2(1270., 722.), pos2(1275., 795.)] {
            let ctx = egui::Context::default();
            let run = |events: Vec<egui::Event>| frame_with(&ctx, size, events, at, 200.);
            let mut o = run(vec![]);
            for _ in 0..3 { o = run(vec![]); }
            assert!(window.expand(0.5).contains_rect(o.pill.union(o.list)), "closed menu leaves the window at {at:?}: {:?} {:?}", o.pill, o.list);
            let pushed = o.pill.min != at;
            run(vec![egui::Event::PointerMoved(arrow(o.pill))]);
            let down = run(vec![press(arrow(o.pill), true)]);
            let up = run(vec![press(arrow(o.pill), false)]);
            assert!(!down.closed && !up.closed && !down.timeline_clicked && !up.timeline_clicked, "the arrow click closed the menu or reached the timeline at {at:?}");
            assert_eq!(down.closed_by_old_rule, pushed, "old rule at {at:?}: it misses the arrow exactly when the menu was pushed");
            assert!(more_open(&ctx), "the grid did not open at {at:?}");
            for _ in 0..5 { o = run(vec![]); }
            assert!(o.pill.height() > 150., "the pill did not grow into the grid at {at:?}: {:?}", o.pill);
            assert!(window.expand(0.5).contains_rect(o.pill.union(o.list)), "the open grid leaves the window at {at:?}: {:?} {:?}", o.pill, o.list);
        }
    }

    #[test]
    fn the_menu_stays_inside_a_narrow_or_short_window_with_the_grid_open() {
        for size in [vec2(320., 600.), vec2(300., 500.), vec2(436., 300.), vec2(400., 700.)] {
            for at in [pos2(size.x - 4., size.y / 2.), pos2(4., size.y / 2.), pos2(size.x / 2., 2.), pos2(size.x / 2., size.y - 2.), pos2(size.x - 4., size.y - 2.)] {
                let (ctx, _) = open_at(size, at);
                ctx.data_mut(|d| d.insert_temp(egui::Id::new(MORE_ID), true));
                let mut o = frame(&ctx, size, vec![], at);
                for _ in 0..10 { o = frame(&ctx, size, vec![], at); }
                let window = Rect::from_min_size(Pos2::ZERO, size).shrink(8.);
                // 0.5 pt of slack: with the grid open the list ends 0.2 pt under the margin; that comes from egui rounding `AreaState::rect()` (`round_ui`), not from our code, and is not visible.
                // A window shorter than the open grid cannot hold it; then the pill must still start inside.
                assert!(window.contains(o.pill.left_top()) && o.pill.right() <= window.right() + 0.5, "pill {:?} leaves {window:?} at {at:?}", o.pill);
                if o.pill.union(o.list).height() <= window.height() { assert!(window.expand(0.5).contains_rect(o.pill.union(o.list)), "{:?} {:?} leave {window:?} at {at:?} in {size:?}", o.pill, o.list); }
                let (closed, reached) = click(&ctx, size, at, arrow(o.pill));
                assert!(!closed && !reached || !window.contains(arrow(o.pill)), "arrow click at {at:?} in {size:?}: closed {closed}, reached {reached}");
            }
        }
    }

    #[test]
    fn no_cards_means_no_menu_and_nothing_to_block() {
        assert!(!in_menu(&[], pos2(1., 1.)));
        assert!(!hull(&[]).is_positive());
    }

    #[test]
    fn a_press_is_in_the_menu_when_it_is_in_a_card() {
        let (pill, list) = (Rect::from_min_max(pos2(100., 300.), pos2(392., 352.)), Rect::from_min_max(pos2(100., 358.), pos2(314., 400.)));
        assert!(in_menu(&[pill, list], pos2(380., 326.)), "the pill sticks out to the right of the list");
        assert!(!in_menu(&[pill, list], pos2(380., 380.)), "the corner beside the narrower list is not the menu");
        assert_eq!(hull(&[pill, list]), Rect::from_min_max(pos2(100., 300.), pos2(392., 400.)));
    }

    #[test]
    fn tab_never_stops_on_the_blocking_widget() {
        let size = vec2(400., 600.);
        let at = pos2(20., 300.);
        let (ctx, _) = open_at(size, at);
        let tab = egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let block = hull_id().with("block");
        for _ in 0..8 {
            frame(&ctx, size, vec![tab.clone()], at);
            assert_ne!(ctx.memory(|m| m.focused()), Some(block), "Tab stopped on the blocking widget");
        }
    }

    #[test]
    fn a_press_in_the_gap_counts_as_inside_but_not_beside_the_narrow_card() {
        let (pill, list) = (Rect::from_min_max(pos2(100., 300.), pos2(392., 352.)), Rect::from_min_max(pos2(100., 358.), pos2(314., 400.)));
        assert!(in_menu(&[pill, list], pos2(200., 355.)));
        assert!(!in_menu(&[pill, list], pos2(380., 355.)), "beside the narrower list, in the gap row");
    }
}
