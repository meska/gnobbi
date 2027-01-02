//! The message menu: one block (a row of quick reactions, a line, then the entries or the emoji grid) next to the message's bubble, which
//! is lifted over a dimmed chat. A long press puts the block under the bubble (`phone_block`), a right click puts it under the bubble, or over it when there is no room
//! below, across at the click (`desktop_block`).
//! The entries are the same list on both (`actions`).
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
pub const ROW: f32 = crate::mobile::TOUCH;
const CELL: f32 = 44.;
const PAD: f32 = 4.;
/// Height of the full emoji picker (`emoji_picker::picker`) in the block: the grid state reserves it, so the arrow moves nothing.
pub const PICKER_HEIGHT: f32 = 320.;
/// The picker never gets less than this (search and tabs still fit), as on the desktop menu.
const MIN_PICKER: f32 = 120.;
/// Columns of the quick row (6 reactions and the arrow) and of the emoji grid: the grid opens under the row without widening the block.
pub const COLS: usize = 7;
/// A sliver of chat that stays visible under the phone block.
const SLIVER: f32 = 56.;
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
    let (touch, now, pressed, down, scrolled, dt) = ctx.input(|i| {
        (crate::mobile::touch() || i.any_touches(), i.time, i.pointer.primary_pressed().then(|| i.pointer.press_origin()).flatten(), i.pointer.primary_down().then(|| i.pointer.interact_pos()).flatten(), i.smooth_scroll_delta != Vec2::ZERO, i.unstable_dt)
    });
    if !touch {
        return None;
    }
    let mut state = ctx.data(|d| d.get_temp::<LongPress>(id)).unwrap_or_default();
    let before = state.start;
    let hit = state.step(now, pressed.map(|p| (p, !crate::mobile::in_back_edge(ctx, p))), down, scrolled);
    if matrix_desktop::hooks::menu_trace_on() {
        match (before, state.start, hit) {
            (_, _, Some(_)) => matrix_desktop::menu_trace!("gesture fired dt={dt:.3}"),
            (Some((t0, _)), None, None) => matrix_desktop::menu_trace!("gesture reset held={:.3} down={} scrolled={scrolled} dt={dt:.3}", now - t0, down.is_some()),
            (_, Some(_), None) if pressed.is_some() => matrix_desktop::menu_trace!("gesture press dt={dt:.3}"),
            _ => {}
        }
    }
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
    /// «Add to my stickers» of a moving picture: the same slot and icon, saved in the GIF pack.
    Gif,
    Share,
    Save,
    #[cfg(feature = "stt-whisper")]
    Transcribe,
    #[cfg(feature = "stt-whisper")]
    HideTranscript,
    #[cfg(feature = "stt-whisper")]
    Translate,
    #[cfg(feature = "stt-whisper")]
    HideTranslation,
    /// A written message into the reading language, and back.
    #[cfg(feature = "mt-local")]
    TranslateText,
    #[cfg(feature = "mt-local")]
    ShowOriginal,
    EndPoll,
    /// Takes back the first tap on «Close poll».
    Cancel,
    Report,
    /// The picture of a captioned message («Copy» is its caption).
    CopyImage,
    /// Debug mode: the message's raw JSON onto the clipboard.
    CopyJson,
    Delete,
}

impl Action {
    pub(crate) fn icon(self) -> Icon {
        match self {
            Action::Reply => Icon::ArrowUUpLeft,
            Action::Thread => Icon::Chats,
            Action::Forward => Icon::ShareFat,
            Action::Pin => Icon::PushPin,
            Action::Unpin => Icon::PushPinSlash,
            Action::Copy | Action::CopyImage => Icon::Copy,
            Action::Edit => Icon::PencilSimple,
            Action::Sticker | Action::Gif => Icon::Sticker,
            Action::Share => Icon::Export,
            Action::Save => Icon::DownloadSimple,
            #[cfg(feature = "stt-whisper")]
            Action::Transcribe | Action::HideTranscript => Icon::VoiceToText,
            #[cfg(feature = "stt-whisper")]
            Action::Translate | Action::HideTranslation => Icon::Globe,
            #[cfg(feature = "mt-local")]
            Action::TranslateText | Action::ShowOriginal => Icon::Globe,
            Action::EndPoll => Icon::ChartBarHorizontal,
            Action::Cancel => Icon::X,
            Action::Report => Icon::WarningCircle,
            Action::CopyJson => Icon::Copy,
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
            (Action::CopyImage, _) => i18n::t("Copy image"),
            (Action::Edit, _) => i18n::t("Edit"),
            (Action::Sticker, _) => i18n::t("Add to my stickers"),
            (Action::Gif, _) => i18n::t("Add to my GIFs"),
            (Action::Share, _) => i18n::t("Share"),
            (Action::Save, _) => i18n::t("Save"),
            #[cfg(feature = "stt-whisper")]
            (Action::Transcribe, _) => i18n::t("Transcribe"),
            #[cfg(feature = "stt-whisper")]
            (Action::HideTranscript, _) => i18n::t("Hide transcription"),
            #[cfg(feature = "stt-whisper")]
            (Action::Translate, _) => i18n::t("Translate"),
            #[cfg(feature = "stt-whisper")]
            (Action::HideTranslation, _) => i18n::t("Hide translation"),
            #[cfg(feature = "mt-local")]
            (Action::TranslateText, _) => i18n::t("Translate"),
            #[cfg(feature = "mt-local")]
            (Action::ShowOriginal, _) => i18n::t("Show original"),
            (Action::EndPoll, false) => i18n::t("Close poll"),
            (Action::EndPoll, true) => i18n::t("Confirm closing"),
            (Action::Cancel, _) => i18n::t("Cancel"),
            (Action::Report, _) => i18n::t("Report"),
            (Action::CopyJson, _) => i18n::t("Copy JSON source"),
            (Action::Delete, false) => i18n::t("Delete"),
            (Action::Delete, true) => i18n::t("Confirm deletion"),
        }
    }
}

/// What the menu offers for a message, right-click and long press alike: the engine's permissions, `text` = it has text to copy,
/// `picture` = a picture or sticker that can join the own stickers, `end_poll` = `LiveOperations::can_end_poll`,
/// `pin` = `None` when the user may not pin in this room, else whether the message is pinned now.
pub fn actions(p: MessagePermissions, text: bool, picture: bool, end_poll: bool, pin: Option<bool>) -> Vec<Action> {
    [(p.reply, Action::Reply), (p.reply, Action::Thread), (p.forward, Action::Forward), (pin == Some(false), Action::Pin), (pin == Some(true), Action::Unpin), (text, Action::Copy), (p.edit, Action::Edit), (picture, Action::Save), (picture, Action::Sticker), (end_poll, Action::EndPoll), (p.redact, Action::Delete)].into_iter().filter_map(|(on, a)| on.then_some(a)).collect()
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

/// The selected short video, which «Add to my GIFs» takes as it is.
fn short_video(s: &Session) -> Option<matrix_domain::EventId> {
    match (gif_video(selected(s)?), &s.ops.selection()?.id) {
        (true, matrix_domain::TimelineId::Server(event)) => Some(event.clone()),
        _ => None,
    }
}

/// A video message small and short enough to be saved as a GIF.
fn gif_video(e: &matrix_desktop::DemoEvent) -> bool {
    let video = e.media.as_ref().is_some_and(|m| m.kind == matrix_engine::history::MediaKind::Video);
    // The bubble's «m:ss».
    let seconds = e.video.as_ref().and_then(|v| v.duration.as_deref()).and_then(|d| d.split_once(':')).and_then(|(m, s)| Some(m.parse::<u64>().ok()? * 60 + s.parse::<u64>().ok()?));
    video && matrix_engine::clip::fits(e.attachment_size, seconds.map(|s| s * 1000))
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
    // An undecryptable row's text is the placeholder, not a message: nothing to copy or pin.
    let utd = e.is_some_and(|e| e.utd);
    let text = e.is_some_and(has_text);
    let mut list = actions(p, text, picture(s).is_some(), s.ops.can_end_poll(e.and_then(|e| e.poll.as_ref())), pin(s).filter(|_| !utd));
    if matrix_desktop::clipboard_image::SUPPORTED && shown_picture(s).is_some() {
        with_copy_image(&mut list, text);
    }
    #[cfg(feature = "stt-whisper")]
    if let Some(e) = e.filter(|e| crate::transcription::eligible(e)) {
        let transcript = s.speech.rows.get(&e.id);
        let offered = [
            crate::transcription::menu(crate::transcription::support(), transcript),
            crate::transcription::translation_menu(cfg!(feature = "mt-local"), i18n::current(), transcript, s.speech.translations.get(&e.id)),
        ];
        for action in offered.into_iter().flatten() {
            list.insert(list.iter().position(|a| *a == Action::Delete).unwrap_or(list.len()), action);
        }
    }
    #[cfg(feature = "mt-local")]
    if let Some(shown) = e.and_then(|e| s.translate.menu(e)) {
        list.insert(list.iter().position(|a| *a == Action::Delete).unwrap_or(list.len()), if shown { Action::ShowOriginal } else { Action::TranslateText });
    }
    if let Some((_, name)) = file(e) {
        let at = list.iter().position(|a| *a == Action::Delete).unwrap_or(list.len());
        let touch = crate::mobile::touch();
        list.splice(at..at, file_actions(name).filter(|a| *a == Action::Save || touch));
    }
    if let (Some(e), true) = (e, list.contains(&Action::Sticker)) && e.media.as_ref().zip(picture(s)).is_some_and(|(m, id)| s.moving(m, &id)) {
        list.iter_mut().for_each(|a| if *a == Action::Sticker { *a = Action::Gif });
    }
    if short_video(s).is_some() {
        list.insert(list.iter().position(|a| *a == Action::Delete).unwrap_or(list.len()), Action::Gif);
    }
    if reportable(s).is_some() {
        list.insert(list.iter().position(|a| *a == Action::Delete).unwrap_or(list.len()), Action::Report); // Delete stays last
    }
    if s.developer && json_source(s).is_some() {
        with_json(&mut list);
    }
    Some((p, with_state(list, s.confirm_delete, s.confirm_end_poll)))
}

fn has_text(e: &matrix_desktop::DemoEvent) -> bool {
    !e.redacted && !e.utd && e.poll.is_none() && !e.text.trim().is_empty()
}

/// The selected picture or sticker once it is on screen: the only one whose image can be copied.
fn shown_picture(s: &Session) -> Option<matrix_domain::EventId> {
    selected(s).filter(|e| !e.redacted && !e.utd)?;
    picture(s).filter(|id| s.pictures.contains_key(id))
}

/// A bare picture gets «Copy»; a captioned one keeps it for the caption and adds «Copy image» after it.
fn with_copy_image(list: &mut Vec<Action>, text: bool) {
    let (entry, after_copy) = if text { (Action::CopyImage, list.iter().position(|a| *a == Action::Copy)) } else { (Action::Copy, None) };
    let at = after_copy.map(|i| i + 1).or_else(|| list.iter().position(|a| matches!(a, Action::Edit | Action::Save | Action::Delete))).unwrap_or(list.len());
    list.insert(at, entry);
}

/// «Copy JSON source» goes right after «Report» (else before «Delete», which stays last).
fn with_json(list: &mut Vec<Action>) {
    let at = list.iter().position(|a| *a == Action::Report).map(|i| i + 1).or_else(|| list.iter().position(|a| *a == Action::Delete)).unwrap_or(list.len());
    list.insert(at, Action::CopyJson);
}

/// The room and event of the selected message when the server knows it: the only kind with a source to copy.
fn json_source(s: &Session) -> Option<(matrix_domain::RoomScope, matrix_domain::EventId)> {
    let e = selected(s)?;
    match &e.id.id {
        matrix_domain::TimelineId::Server(id) => Some((e.id.scope.clone(), id.clone())),
        _ => None,
    }
}

// Every session and clipboard action runs on the egui thread, which owns the shared clipboard.
thread_local! { static COPY_GENERATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) }; }

pub(crate) fn copy_generation() -> u64 { COPY_GENERATION.with(|n| n.get()) }

pub(crate) fn note_copy() {
    COPY_GENERATION.with(|n| n.set(n.get().checked_add(1).expect("clipboard counter exhausted")));
}

/// The one way a message menu entry puts text on the clipboard («Copy», «Copy JSON source»).
pub fn copy_message(ctx: &egui::Context, text: String) {
    note_copy();
    ctx.copy_text(text);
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
/// A reader and the time of their read marker.
pub type Reader = (matrix_engine::history::HistorySender, Option<u64>);

pub fn readers(s: &Session) -> Vec<Reader> {
    #[cfg(debug_assertions)]
    if let Some(n) = matrix_desktop::hooks::var("GNOBBI_DEBUG_READERS_FIXTURE").ok().and_then(|v| v.parse::<usize>().ok()) && selected(s).is_some_and(|e| e.outgoing) {
        // Test hook: made-up readers, no server.
        return ["Bruno Ferri", "Carla", "Dario", "Elena", "Fabio"].iter().take(n).enumerate().map(|(i, name)| (matrix_engine::history::HistorySender::new(&format!("@{}:example.org", name.to_lowercase()), Some(*name)), (i != 3).then(|| matrix_desktop::time_fmt::now_ms() - i as u64 * 3_600_000 * 7))).collect();
    }
    match (s.ops.selection(), s.messages.as_ref(), s.sidebar.selected()) {
        (Some(id), Some(m), Some(room)) => m.readers_at(id, &room.info.public_read_receipts),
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
pub fn width(ctx: &egui::Context, items: &[(Action, bool)]) -> f32 {
    let font = egui::FontId::proportional(crate::metrics::get().body);
    let painter = ctx.layer_painter(egui::LayerId::background());
    let text = items.iter().flat_map(|(a, _)| [a.label(false), a.label(true)]).map(|l| painter.layout_no_wrap(l.to_owned(), font.clone(), Color32::WHITE).size().x).fold(0., f32::max);
    fit(ctx, (columns(row_height()).1 + text + 20.).max(200.))
}

/// `wanted` cut to the window (`dir::fit` without a `Ui`).
fn fit(ctx: &egui::Context, wanted: f32) -> f32 {
    wanted.min((ctx.content_rect().width() - 32.).max(120.))
}

/// The thin line and the air around it.
const DIVIDER: f32 = 9.;
/// Avatar of a reader row.
const READ_SIZE: f32 = 20.;

fn line(ui: &mut egui::Ui, t: &DesignTokens) {
    ui.add_space(2.);
    crate::list::menu_divider(ui, None, t);
    ui.add_space(2.);
}

/// Height `body` takes for these entries.
fn body_height(items: &[(Action, bool)], readers: usize, row: f32) -> f32 {
    let split = items.len() > 1 && items.iter().any(|(a, _)| *a == Action::Delete);
    items.len() as f32 * row + if split { DIVIDER } else { 0. } + if readers == 0 { 0. } else { read_lines(readers) as f32 * row + if items.is_empty() { 0. } else { DIVIDER } }
}

/// The body of the message menu, right click and long press alike: full-width rows `row` tall (icon in the secondary colour, label),
/// Delete in red after a thin line, and at the end who read the message. Returns the entry chosen.
pub fn body(ui: &mut egui::Ui, items: &[(Action, bool)], readers: &[Reader], avatars: &crate::avatar::Avatars, row: f32, t: &DesignTokens) -> Option<Action> {
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    let mut pick = None;
    for (i, (action, confirm)) in items.iter().enumerate() {
        if *action == Action::Delete && i > 0 { line(ui, t); }
        if entry(ui, row, *action, *confirm, t) { pick = Some(*action); }
    }
    if !readers.is_empty() {
        if !items.is_empty() { line(ui, t); }
        read_rows(ui, row, readers, avatars, t);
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

/// Rows the readers take: the first `READERS_SHOWN`, and one for the «+N» of the rest.
fn read_lines(readers: usize) -> usize {
    readers.min(matrix_engine::receipts::READERS_SHOWN) + usize::from(readers > matrix_engine::receipts::READERS_SHOWN)
}

/// Who read the message, newest first: avatar, name and time of each (just the name without a time), «+N» for those past the eighth. Not entries: nothing to tap.
pub fn read_rows(ui: &mut egui::Ui, h: f32, readers: &[Reader], avatars: &crate::avatar::Avatars, t: &DesignTokens) {
    let (shown, rest) = matrix_engine::receipts::shown_and_rest(readers);
    let (m, big, (icon_x, text_x)) = (crate::metrics::get(), h >= CELL, columns(h));
    let font = egui::FontId::proportional(m.body + if big { 1. } else { 0. });
    let name = |r: &matrix_engine::history::HistorySender| r.name.clone().unwrap_or_else(|| r.id.clone());
    for (r, ts) in shown {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let (who, when) = (name(r), ts.map(matrix_desktop::time_fmt::receipt_time));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, i18n::t("Read by {names}").replace("{names}", &when.as_ref().map_or(who.clone(), |w| format!("{who} {w}")))));
        let c = crate::dir::flip_pos(rect, pos2(rect.left() + icon_x, rect.center().y));
        let initials: String = who.trim_start_matches('@').chars().take(1).collect::<String>().to_uppercase();
        crate::avatar::paint(ui, c, READ_SIZE, rgb(matrix_desktop::AVATAR_FALLBACK), &crate::avatar::lookup(avatars, r.avatar.as_deref()), &initials, 10., rgb(t.avatar_text));
        let time = when.map(|w| ui.painter().layout_no_wrap(w, font.clone(), rgb(t.secondary)));
        let time_w = time.as_ref().map_or(0., |g| g.size().x + 10.);
        if let Some(g) = time {
            let at = crate::dir::place(rect, pos2(rect.right() - 10. - g.size().x, rect.center().y - g.size().y / 2.), g.size().x);
            ui.painter().galley(at, g, rgb(t.secondary));
        }
        let mut job = egui::text::LayoutJob::simple_singleline(who, font.clone(), rgb(t.text));
        job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - text_x - time_w - 10.).max(0.));
        let galley = ui.painter().layout_job(job);
        let at = crate::dir::place(rect, pos2(rect.left() + text_x, rect.center().y - galley.size().y / 2.), galley.size().x);
        ui.painter().galley(at, galley, rgb(t.text));
    }
    if rest > 0 {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let galley = ui.painter().layout_no_wrap(format!("+{rest}"), font, rgb(t.secondary));
        let at = crate::dir::place(rect, pos2(rect.left() + text_x, rect.center().y - galley.size().y / 2.), galley.size().x);
        ui.painter().galley(at, galley, rgb(t.secondary));
    }
}

/// Runs a chosen entry. Delete and «close poll» act on the second tap.
pub fn apply(ctx: &egui::Context, s: &mut Session, action: Action) {
    match action {
        #[cfg(feature = "stt-whisper")]
        Action::Transcribe | Action::HideTranscript | Action::Translate | Action::HideTranslation => {
            s.speech.action = s.ops.selection().cloned().map(|id| (id, crate::transcription::press(action)));
            s.close_menu();
        }
        #[cfg(feature = "mt-local")]
        Action::TranslateText | Action::ShowOriginal => {
            if let Some(e) = selected(s).cloned() {
                s.translate.choose(e);
                ctx.request_repaint();
            }
            s.close_menu();
        }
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
        Action::Copy | Action::CopyImage => {
            let image = shown_picture(s).filter(|_| action == Action::CopyImage || !selected(s).is_some_and(has_text));
            if let Some(id) = image {
                s.copy_picture(id);
            } else if let Some(e) = selected(s) {
                copy_message(ctx, e.text.clone());
            }
            s.close_menu();
        }
        Action::CopyJson => {
            let found = json_source(s);
            s.close_menu();
            if let Some((scope, target)) = found {
                s.request_json(scope, target); // the answer (`Session::json_copy`) goes out through `copy_message` on the next poll
            }
        }
        Action::Sticker | Action::Gif => {
            let id = picture(s).or_else(|| short_video(s));
            let media = selected(s).and_then(|e| e.media.as_ref());
            let (animated, encrypted) = media.map_or((false, false), |m| (action == Action::Gif, m.encrypted));
            s.close_menu();
            if let Some(id) = id {
                s.sticker_from_message(id, animated, encrypted);
            }
        }
        Action::Share | Action::Save => {
            let name = selected(s).and_then(|e| e.attachment_name.clone()).unwrap_or_else(|| "image".to_owned());
            let file = file(selected(s)).map(|(id, name)| (id.clone(), name.to_owned()));
            let image = if file.is_none() && action == Action::Save { picture(s) } else { None };
            s.close_menu();
            if let Some(id) = image { s.save(ctx, id, &name); }
            if let Some((id, name)) = file {
                if action == Action::Save { s.save(ctx, id, &name); }
                else if matrix_engine::video_file::openable_name(&name).is_some() { s.share_file(id, name); }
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

/// The room the phone block may use: the timeline's viewport inside the safe area, margins off. Too short for the block plus a sliver of
/// chat (keyboard up): down to the bottom of the safe area, over the composer.
pub fn phone_area(view: Rect, safe: Rect, h_ris: f32) -> Rect {
    let mut a = view.intersect(safe).shrink2(vec2(MARGIN, GAP));
    if a.height() < h_ris + GAP + SLIVER {
        a.max.y = safe.bottom() - MARGIN;
    }
    a
}

/// Where the phone block goes: always under the visible part of the bubble, `GAP` away. `h_ris` is the reserved height (the taller of
/// entries and grid, so the arrow moves nothing), `h_min` the least the block may shrink to (the rest scrolls).
/// Returns the block (with the height it may use) and `dy`: how far the bubble rises when there is not enough room under it.
pub fn phone_block(a: Rect, bubble: Rect, w: f32, h_ris: f32, h_min: f32) -> (Rect, f32) {
    let w = w.min(a.width()).max(0.);
    let h = h_ris.min(a.height() - GAP - SLIVER).max(h_min);
    let bottom = bubble.bottom().max(a.top()).min(a.bottom());
    let dy = (bottom + GAP + h - a.bottom()).max(0.);
    // On the bubble's side of the chat (own messages sit on the far side), never past the margins.
    let far = bubble.center().x > a.center().x;
    let x = if far { bubble.right() - w } else { bubble.left() }.clamp(a.left(), (a.right() - w).max(a.left()));
    (Rect::from_min_size(pos2(x, bottom - dy + GAP), vec2(w, h)), dy)
}

/// The reserved block, the rise and its area. `None` when the area (the viewport can be a frame behind a window that just shrank)
/// is too small for the block: the menu closes.
fn phone_layout(view: Rect, safe: Rect, bubble: Rect, h_ris: f32, h_min: f32) -> Option<(Rect, f32, Rect)> {
    let area = phone_area(view, safe, h_ris);
    if area.width() < CELL + 2. * PAD || area.height() < h_min {
        return None;
    }
    let (block, dy) = phone_block(area, bubble, (COLS as f32 * CELL + 2. * PAD).min(safe.width() - 2. * MARGIN), h_ris, h_min);
    Some((block, dy, area))
}

/// Where the right-click block opens (its top left), for a block `w` wide and `h_ris` tall (reserved, as above): across at the click, kept
/// inside the timeline `v`; `GAP` under the `bubble` if that fits in the window `f`, else `GAP` over it, else on the side of the bubble with
/// more room, clamped in `f` (a bubble too tall for both: only then the block covers it).
pub fn desktop_block(f: Rect, v: Rect, click: Pos2, bubble: Rect, w: f32, h_ris: f32) -> Pos2 {
    let (below, above) = (bubble.bottom() + GAP, bubble.top() - GAP - h_ris);
    let y = if below + h_ris <= f.bottom() {
        below
    } else if above >= f.top() {
        above
    } else if f.bottom() - bubble.bottom() >= bubble.top() - f.top() {
        below
    } else {
        above
    };
    pos2(click.x.min(v.right() - w).max(v.left()), y.min(f.bottom() - h_ris).max(f.top()))
}

/// Heights of the block in its two states, `(entries, grid)`, with `margin` around it, `cell` tall emoji, `row` tall entries and a `picker`
/// tall emoji picker. A poll waiting to be closed grows one row (the «Cancel» of the first tap). Without the right to react there is no grid (0).
pub fn heights(react: bool, items: &[(Action, bool)], readers: usize, row: f32, cell: f32, margin: f32, picker: f32) -> (f32, f32) {
    let mut body = body_height(items, readers, row);
    if items.iter().any(|(a, _)| *a == Action::EndPoll) && !items.iter().any(|(a, _)| *a == Action::Cancel) {
        body += row;
    }
    let menu = margin + if react { cell + if body > 0. { DIVIDER } else { 0. } } else { 0. } + body;
    (menu, if react { margin + cell + DIVIDER + picker } else { 0. })
}

struct PhoneMenu {
    rect: Rect,
    dy: f32,
    area: Rect,
    grid: bool,
    picker: f32,
}

fn phone_menu_layout(view: Rect, safe: Rect, bubble: Rect, react: bool, items: &[(Action, bool)], readers: usize, open_grid: bool) -> Option<PhoneMenu> {
    let margin = 2. * PAD;
    let (menu, grid) = heights(react, items, readers, ROW, CELL, margin, PICKER_HEIGHT);
    let h_ris = menu.max(grid);
    let has_body = !items.is_empty() || readers > 0;
    let h_min = margin + if react { CELL } else { 0. } + if has_body { ROW + if react { DIVIDER } else { 0. } } else { 0. };
    let (mut rect, dy, area) = phone_layout(view, safe, bubble, h_ris, h_min)?;
    // Leave the entries in place if the picker cannot fit in the reserved block.
    let picker = (rect.height() - margin - CELL - DIVIDER).clamp(0., PICKER_HEIGHT);
    let show_grid = open_grid && react && picker >= MIN_PICKER;
    rect.set_height(rect.height().min(if show_grid { grid } else { menu }));
    Some(PhoneMenu { rect, dy, area, grid: show_grid, picker })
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
    /// The full emoji grid replaced the entries (the arrow).
    pub picker: bool,
    /// A right click: the block is drawn by `message_menu`, here only the scrim and the bubble.
    pub desktop: bool,
    /// What was on screen last: drawn inert while it fades out (the selection is gone by then).
    react: bool,
    mine: Vec<String>,
    items: Vec<(Action, bool)>,
    readers: Vec<Reader>,
}

impl Lift {
    pub fn new(id: matrix_domain::ScopedTimelineId, rect: Rect, view: Rect, desktop: bool) -> Self {
        Self { id, rect, view, opened: Instant::now(), shown: None, closing: None, picker: false, desktop, react: false, mine: Vec::new(), items: Vec::new(), readers: Vec::new() }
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

/// The block as one rounded card on its own layer; returns what `add` returns.
/// Its shadow goes on `under` (the scrim's layer), so it does not darken the lifted bubble next to it.
fn card<R>(ctx: &egui::Context, under: &egui::Painter, rect: Rect, alpha: f32, to_global: egui::emath::TSTransform, t: &DesignTokens, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let radius = CornerRadius::same(RADIUS);
    under.add(egui::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha((56. * alpha) as u8) }.as_shape(rect, radius));
    let area = egui::Area::new(egui::Id::new("message-block")).order(egui::Order::Tooltip).fixed_pos(rect.min).constrain(false).sense(Sense::hover()).show(ctx, |ui| {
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

/// Where `show` keeps the clip of the lifted bubble, an `Option<Rect>` (in the layer's own coordinates): the bubble may rise out of the timeline's view.
pub fn lift_clip_id() -> egui::Id {
    egui::Id::new("message-lift-clip")
}

/// The block of the right-click menu as drawn (one card), and where a press stays in the menu.
pub fn in_menu(cards: &[Rect], at: Pos2) -> bool {
    cards.iter().any(|r| r.contains(at))
}

/// A press this frame that is not in the menu (`in_menu` on the cards as drawn): what closes the right-click menu.
pub fn pressed_outside(ctx: &egui::Context, cards: &[Rect]) -> bool {
    let pressed = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos())).flatten();
    pressed.is_some_and(|p| !in_menu(cards, p))
}

/// Smallest rect around the cards: what the menu blocks from the timeline under it.
pub fn hull(cards: &[Rect]) -> Rect {
    cards.iter().fold(Rect::NOTHING, |a, r| a.union(*r))
}

/// Where `desktop_menu` keeps the hull of the previous frame.
pub fn hull_id() -> egui::Id {
    egui::Id::new("message-menu-hull")
}

/// The area of the right-click menu at `pos`, pushed back inside the window, with the card `add` pushes into the Vec.
/// Over the card it puts a blocking widget (no focus: it must not take a Tab) so a click on its margin never reaches the timeline;
/// the hull is saved for the next frame. Also returns the area's response (hit-tests the rect it had before the push, see `in_menu`) and whether a press landed outside the cards: the one close rule, for the app and the tests.
pub fn desktop_menu(ctx: &egui::Context, pos: Pos2, add: impl FnOnce(&mut egui::Ui, &mut Vec<Rect>)) -> (Vec<Rect>, Response, bool) {
    let mut cards = vec![];
    let area = egui::Area::new(egui::Id::new("message-menu")).order(egui::Order::Tooltip).fixed_pos(pos).constrain_to(ctx.content_rect().shrink(8.)).show(ctx, |ui| crate::dir::popup(ui, |ui| {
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
/// Longest wait for the engine's answer before the veil gives up with an error: the engine's own timeout does not run while its command loop or thread is busy.
const ANSWER_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Where the right-click block opened (its top left): computed once, when the engine has answered.
pub fn origin_id() -> egui::Id {
    egui::Id::new("message-menu-origin")
}

/// The full grid is open in place of the entries (right-click menu).
pub fn more_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(egui::Id::new(MORE_ID))).unwrap_or(false) || (cfg!(debug_assertions) && matrix_desktop::hooks::var_os("GNOBBI_DEBUG_REACTIONS_MORE").is_some())
}

/// Side of an emoji of the right-click menu, cut down so the seven columns fit a narrow window.
pub fn quick_side(ctx: &egui::Context) -> f32 {
    let (wanted, gaps) = (crate::metrics::button().max(38.), (COLS - 1) as f32 * QUICK_GAP);
    wanted.min((fit(ctx, COLS as f32 * wanted + gaps) - gaps) / COLS as f32)
}

/// Height of the picker in the right-click block: as on a tall window, less on a short one (never under 120).
pub fn desktop_picker(ctx: &egui::Context, side: f32) -> f32 {
    (ctx.content_rect().height() - 80. - side).clamp(MIN_PICKER, PICKER_HEIGHT)
}

/// The right-click block: its content width (the seven columns or the widest label, whichever is wider) and the outer size it reserves
/// (`frame`'s margin around the taller of entries and grid).
pub fn desktop_size(ctx: &egui::Context, frame: &egui::Frame, react: bool, items: &[(Action, bool)], readers: usize) -> (f32, Vec2) {
    let (side, margin) = (quick_side(ctx), frame.total_margin().sum());
    let inner = (COLS as f32 * side + (COLS - 1) as f32 * QUICK_GAP).max(width(ctx, items));
    let (menu, grid) = heights(react, items, readers, row_height(), side, margin.y, desktop_picker(ctx, side));
    (inner, vec2(inner + margin.x, menu.max(grid)))
}

/// What the block of the menu shows: the row of quick reactions ending in the arrow, a line, then the entries or (`grid`) the emoji grid.
pub struct Content<'a> {
    pub react: bool,
    pub grid: bool,
    /// Tells which emoji the user already reacted with.
    pub own: &'a dyn Fn(&str) -> bool,
    pub items: &'a [(Action, bool)],
    pub readers: &'a [Reader],
    pub avatars: &'a crate::avatar::Avatars,
    /// The part under the line scrolls (the phone card has the height it has; the desktop one is as tall as its content).
    pub scroll: bool,
    /// Height of an emoji, height of an entry, space between emoji.
    pub cell: f32,
    pub row: f32,
    pub gap: f32,
    /// Height of the emoji picker. Below MIN_PICKER, the arrow is not offered.
    pub picker: f32,
}

/// The inside of the block, phone and desktop alike: the quick row (seven equal columns), a line, then the entries or the emoji picker at the
/// width of the block, so opening the picker widens nothing; the entries scroll when the card is cut short (`scroll`).
pub fn block(ui: &mut egui::Ui, c: &Content, t: &DesignTokens) -> Option<Pick> {
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    let mut pick = None;
    let size = vec2((ui.available_width() - (COLS - 1) as f32 * c.gap) / COLS as f32, c.cell);
    let glyph = (size.x.min(size.y) * 0.68).clamp(22., 30.);
    let grid = c.react && c.grid;
    let quick = |ui: &mut egui::Ui, pick: &mut Option<Pick>| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = c.gap;
            ui.spacing_mut().interact_size.y = 0.;
            for (name, emoji) in QUICK {
                if crate::metrics::emoji_cell(ui, size, glyph, name, emoji, (c.own)(emoji), true, t).clicked() {
                    *pick = Some(Pick::React(emoji));
                }
            }
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            if c.picker >= MIN_PICKER && more_button(ui, rect, ui.id().with("more"), c.grid, i18n::t("More reactions"), t) {
                *pick = Some(Pick::Picker);
            }
        });
    };
    if c.react {
        quick(ui, &mut pick);
        if c.grid || !c.items.is_empty() || !c.readers.is_empty() {
            line(ui, t);
        }
    }
    if grid {
        if let Some(emoji) = crate::emoji_picker::picker(ui, egui::Id::new("message-picker"), vec2(ui.available_width(), c.picker), Default::default(), c.own, t) {
            pick = Some(Pick::React(emoji));
        }
        return pick;
    }
    let mut chosen = None;
    let mut below = |ui: &mut egui::Ui| chosen = body(ui, c.items, c.readers, c.avatars, c.row, t);
    if c.scroll {
        egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, below);
    } else {
        below(ui);
    }
    chosen.map(Pick::Do).or(pick)
}

/// What a tap in the menu chose.
pub enum Pick {
    React(&'static str),
    Picker,
    Do(Action),
}

/// Draws the touch menu of the lifted message, if any, and runs what is chosen. A right click lifts the bubble too, but its block is `message_menu`'s.
pub fn show(ctx: &egui::Context, s: &mut Session, t: &DesignTokens) {
    let Some(mut lift) = s.lift.take() else { return };
    let now = Instant::now();
    let reset = |ctx: &egui::Context| {
        ctx.set_transform_layer(lift_layer(), egui::emath::TSTransform::IDENTITY);
        ctx.data_mut(|d| d.insert_temp(lift_clip_id(), None::<Rect>));
    };
    let unanswered = lift.shown.is_none() && now.duration_since(lift.opened) >= ANSWER_WAIT && entries(s).is_none();
    if s.menu.is_some() && s.ops.selection() == Some(&lift.id) && (unanswered || s.ops.inspection_error().is_some()) {
        matrix_desktop::menu_trace!("popup closed: inspection error after {:.3}s", now.duration_since(lift.opened).as_secs_f64());
        s.close_menu(); // the engine offers nothing for this event: let the bubble down
        s.room_error = Some(i18n::t("Could not open the message actions").into()); // said, not silent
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
        lift.mine = s.selected_reactions().into_iter().filter(|r| r.mine).map(|r| r.key).collect();
        if lift.shown.is_none() { matrix_desktop::menu_trace!("popup shown {:.3}s after the long press", now.duration_since(lift.opened).as_secs_f64()); }
        lift.shown.get_or_insert(now);
    }
    #[cfg(debug_assertions)]
    if matrix_desktop::hooks::var_os("GNOBBI_DEBUG_LONGPRESS_PICKER").is_some() {
        lift.picker = true; // test hook: the emoji grid, for screenshots
    }
    let reduce = crate::mobile::reduce_motion();
    let dim = lift.alpha(now);
    let desktop = lift.desktop;
    // The block: where it goes and how far the bubble rises for it (one place for entries and grid, so the arrow moves nothing).
    let safe = ctx.content_rect();
    let mut squeezed = false;
    let geo = lift.shown.filter(|_| !desktop).and_then(|shown| {
        let (alpha, scale) = anim((now - shown).as_secs_f32(), lift.closing.map(|c| (now - c).as_secs_f32()), reduce);
        if !lift.react && lift.items.is_empty() && lift.readers.is_empty() {
            return None;
        }
        let layout = phone_menu_layout(lift.view, safe, lift.rect, lift.react, &lift.items, lift.readers.len(), lift.picker);
        squeezed = layout.is_none();
        layout.map(|layout| (layout, alpha, scale))
    });
    if squeezed {
        s.close_menu(); // the window shrank under the menu: no room left for the block
    }
    // Dimmed chat under everything of the menu: on a phone a tap or a pull down on it closes the menu; on a desktop it only paints (a press
    // outside is `message_menu`'s). shortcut: no blur (egui has none); dim only.
    let screen = ctx.viewport_rect();
    // Three orders keep the stack fixed whatever was created or touched first: scrim (Middle) < bubble (Foreground) < block (Tooltip).
    let scrim = egui::Area::new(egui::Id::new("message-scrim")).order(egui::Order::Middle).fixed_pos(screen.min).constrain(false).interactable(!desktop).sense(Sense::hover()).show(ctx, |ui| {
        let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
        // The dialogs' scrim; a dark theme needs more of it for the lifted bubble to stand out (half of it on a desktop). Own painter: the area's stops at the safe area.
        let strength = (matrix_desktop::SCRIM & 0xff) as f32 * if ui.visuals().dark_mode { 1.5 } else { 1. } * if desktop { 0.5 } else { 1. };
        egui::Painter::new(ui.ctx().clone(), ui.layer_id(), screen).rect_filled(rect, 0., Color32::from_black_alpha((strength * dim) as u8));
        resp
    });
    ctx.move_to_top(scrim.response.layer_id);
    let under = egui::Painter::new(ctx.clone(), scrim.response.layer_id, screen);
    // The bubble (painted by the timeline on its own layer): on a phone slightly bigger around its centre, and risen by `dy` when the block needs the room.
    let grow = if reduce || desktop { 1. } else { 1. + 0.02 * dim };
    let rise = geo.as_ref().map_or(0., |(layout, alpha, _)| layout.dy * if reduce && lift.closing.is_none() { 1. } else { *alpha });
    let to_global = egui::emath::TSTransform::new(lift.rect.center().to_vec2() * (1. - grow) - vec2(0., rise), grow);
    ctx.set_transform_layer(lift_layer(), to_global);
    ctx.data_mut(|d| d.insert_temp(lift_clip_id(), Some(to_global.inverse() * lift.view.intersect(safe))));
    ctx.move_to_top(lift_layer());
    let mut pick = None;
    if let Some((PhoneMenu { rect, area, grid, picker, .. }, alpha, scale)) = geo {
        lift.picker = grid;
        #[cfg(debug_assertions)]
        if matrix_desktop::hooks::var_os("GNOBBI_DEBUG_LONGPRESS_MSG").is_some() {
            // Test hook: the geometry in points, for the scripts that measure the screenshots.
            let r = |r: Rect| format!("{:.1},{:.1},{:.1},{:.1}", r.left(), r.top(), r.right(), r.bottom());
            matrix_domain::qeprintln!("touch-menu zoom {:.2} screen {} safe {} view {} bubble {} rise {rise:.1} block {}", ctx.zoom_factor(), r(screen), r(safe), r(lift.view), r(lift.rect), r(rect));
        }
        // The block grows out of its corner on the bubble's side.
        let pivot = pos2(if lift.rect.center().x > area.center().x { rect.right() } else { rect.left() }, rect.top());
        let spring = egui::emath::TSTransform::new(pivot.to_vec2() * (1. - scale), scale);
        let own = |key: &str| lift.mine.iter().any(|k| k == key);
        let content = Content { react: lift.react, grid, own: &own, items: &lift.items, readers: &lift.readers, avatars: &s.avatars, scroll: true, cell: CELL, row: ROW, gap: 0., picker };
        pick = card(ctx, &under, rect, alpha, spring, t, |ui| block(ui, &content, t));
    }
    if dim < 1. || lift.closing.is_some() || lift.shown.is_none_or(|at| (now - at).as_secs_f32() < OPEN_SECS) {
        ctx.request_repaint();
    }
    if !open || desktop {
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
    fn json_entry_follows_report_and_delete_stays_last() {
        let mut with_report = vec![Action::Reply, Action::Copy, Action::Report, Action::Delete];
        with_json(&mut with_report);
        assert_eq!(with_report, [Action::Reply, Action::Copy, Action::Report, Action::CopyJson, Action::Delete]);
        let mut own = vec![Action::Reply, Action::Delete];
        with_json(&mut own);
        assert_eq!(own, [Action::Reply, Action::CopyJson, Action::Delete]);
    }

    #[test]
    fn copy_message_writes_the_clipboard_command() {
        let ctx = crate::icons::test_context();
        let mut out = ctx.run_ui(Default::default(), |ui| copy_message(ui.ctx(), "{}".into()));
        out.textures_delta.clear();
        assert!(out.platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "{}")));
    }

    #[test]
    fn forward_uses_share_fat_icon() {
        assert_eq!(super::Action::Forward.icon().ch(), '\u{ed52}');
    }

    use super::*;

    #[test]
    fn reader_rows_have_context_in_accessibility_labels() {
        let readers = [
            (matrix_engine::history::HistorySender::new("@bruno:t", Some("Bruno")), Some(1_000)),
            (matrix_engine::history::HistorySender::new("@carla:t", Some("Carla")), None),
        ];
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let mut out = ctx.run_ui(Default::default(), |ui| read_rows(ui, ROW, &readers, &Default::default(), &matrix_desktop::DARK));
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.expect("accessibility tree").nodes;
        for names in [format!("Bruno {}", matrix_desktop::time_fmt::receipt_time(1_000)), "Carla".to_owned()] {
            let expected = i18n::t("Read by {names}").replace("{names}", &names);
            assert!(nodes.iter().any(|(_, n)| n.role() == egui::accesskit::Role::Label && n.value() == Some(expected.as_str())), "missing {expected:?}");
        }
    }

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
    const W: f32 = 316.;
    /// Phone, own message with five entries: the grid with the picker (381) is taller than the entries (310), so it sets the reserved height.
    const H_RIS: f32 = 8. + 44. + DIVIDER + PICKER_HEIGHT;
    const H_MIN: f32 = 8. + 44. + DIVIDER + ROW;

    fn bubble(l: f32, t: f32, r: f32, b: f32) -> Rect {
        Rect::from_min_max(pos2(l, t), pos2(r, b))
    }

    #[test]
    fn heights_of_the_block_follow_the_entries_and_the_grid() {
        use Action::*;
        let items = [Reply, Thread, Copy, Edit, Delete].map(|a| (a, false));
        assert_eq!(heights(true, &items, 0, ROW, CELL, 8., PICKER_HEIGHT), (290., 8. + 44. + DIVIDER + PICKER_HEIGHT));
        // No right to react: no row, no line, no grid. Reactions alone: the row, and the grid under it.
        assert_eq!(heights(false, &items, 0, ROW, CELL, 8., PICKER_HEIGHT), (8. + 229., 0.));
        assert_eq!(heights(true, &[], 0, ROW, CELL, 8., PICKER_HEIGHT), (52., 8. + 44. + DIVIDER + PICKER_HEIGHT));
        // A poll waiting to be closed grows one row (the «Cancel» of the first tap); once it shows, it is counted.
        let poll = [(Reply, false), (EndPoll, false)];
        assert_eq!(heights(true, &poll, 0, ROW, CELL, 8., PICKER_HEIGHT).0, 8. + 44. + DIVIDER + 3. * ROW);
        let asked = [(Reply, false), (EndPoll, true), (Cancel, false)];
        assert_eq!(heights(true, &asked, 0, ROW, CELL, 8., PICKER_HEIGHT).0, 8. + 44. + DIVIDER + 3. * ROW);
    }

    #[test]
    fn the_picker_shrinks_on_a_short_window_and_the_grid_reserves_it() {
        let ctx = crate::icons::test_context();
        let mut got = vec![];
        for h in [800., 200.] {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280., h))), ..Default::default() }, |ui| got.push(desktop_picker(ui.ctx(), 38.)));
            out.textures_delta.clear();
        }
        assert_eq!(got, [PICKER_HEIGHT, 120.]);
    }

    #[test]
    fn phone_block_sits_under_the_bubble() {
        // (bubble, dy, block x, block top) from the specification.
        for (b, dy, x, top) in [
            (bubble(200., 300., 378., 340.), 0., 62., 348.),
            (bubble(60., 300., 180., 340.), 0., 60., 348.),
            (bubble(200., 710., 378., 750.), 379., 62., 379.),
            (bubble(60., -400., 340., 1500.), 389., 60., 379.),
        ] {
            let (block, got) = phone_block(area(), b, W, H_RIS, H_MIN);
            assert_eq!((got, block.left(), block.top(), block.size()), (dy, x, top, vec2(W, H_RIS)), "{b:?}");
        }
        // Keyboard up, no extension: the block shrinks (its body scrolls) and the bubble rises the rest.
        let short = bubble(16., 100., 386., 300.).intersect(area());
        let (block, dy) = phone_block(short, bubble(200., 180., 378., 220.), W, H_RIS, H_MIN);
        assert_eq!((dy, block.left(), block.top(), block.height()), (64., 62., 164., 136.));
    }

    #[test]
    fn phone_block_never_touches_the_bubble_nor_leaves_the_room() {
        let rooms = [area(), bubble(16., 100., 284., 760.), bubble(16., 100., 386., 300.), bubble(16., 100., 420., 760.)];
        for room in rooms {
            for b in [bubble(200., 300., 378., 340.), bubble(20., 710., 200., 750.), bubble(250., 600., 418., 760.), bubble(60., -400., 340., 1500.), bubble(60., 2000., 340., 2100.), bubble(60., 104., 180., 144.)] {
                let (block, dy) = phone_block(room, b, W, H_RIS, H_MIN);
                assert!(room.contains_rect(block), "{room:?} {b:?}: {block:?}");
                // Always `GAP` under the part of the bubble in view (so never on it).
                assert_eq!(block.top(), b.bottom().max(room.top()).min(room.bottom()) - dy + GAP, "{b:?} in {room:?}");
            }
        }
    }

    #[test]
    fn the_phone_area_goes_down_to_the_safe_area_only_when_the_block_does_not_fit() {
        let (view, safe) = (bubble(0., 100., 402., 760.), bubble(0., 0., 402., 800.));
        assert_eq!(phone_area(view, safe, H_RIS), bubble(16., 108., 386., 752.));
        // Keyboard up: the view is 200 tall.
        let view = bubble(0., 100., 402., 300.);
        assert_eq!(phone_area(view, safe, H_RIS).bottom(), 784.);
        assert_eq!(phone_area(view, safe, 100.).bottom(), 292.);
    }

    #[test]
    fn desktop_block_goes_under_the_bubble_else_over_it_else_on_the_roomier_side() {
        let f = bubble(8., 8., 700., 600.);
        let v = bubble(100., 8., 700., 600.);
        let click = pos2(300., 0.);
        // Room below: GAP under the bubble, across at the click.
        assert_eq!(desktop_block(f, v, click, bubble(200., 100., 400., 140.), 292., 250.), pos2(300., 148.));
        // No room below, room above: GAP over the bubble.
        assert_eq!(desktop_block(f, v, click, bubble(200., 400., 400., 440.), 292., 250.), pos2(300., 142.));
        // Neither (tall bubble): the roomier side, clamped inside the window.
        assert_eq!(desktop_block(f, v, click, bubble(200., 100., 400., 500.), 292., 250.), pos2(300., 350.));
        assert_eq!(desktop_block(f, v, click, bubble(200., 120., 400., 520.), 292., 250.), pos2(300., 8.));
        // The click near the right or left edge: pushed inside the timeline.
        assert_eq!(desktop_block(f, v, pos2(698., 0.), bubble(200., 100., 400., 140.), 292., 250.).x, 408.);
        assert_eq!(desktop_block(f, v, pos2(20., 0.), bubble(200., 100., 400., 140.), 292., 250.).x, 100.);
    }

    #[test]
    fn desktop_block_stays_inside_the_window_at_the_four_edges() {
        let f = bubble(8., 8., 1272., 792.);
        let v = bubble(438., 8., 1272., 792.);
        for click in [pos2(450., 8.), pos2(450., 792.), pos2(1272., 8.), pos2(1272., 792.), pos2(600., 400.), pos2(1272., 400.)] {
            for b in [Rect::from_center_size(click, vec2(60., 30.)), bubble(440., 8., 1270., 790.)] {
                let block = Rect::from_min_size(desktop_block(f, v, click, b, 292., 259.), vec2(292., 259.));
                assert!(f.contains_rect(block) && v.contains_rect(block), "{click:?}: {block:?}");
            }
        }
    }

    /// The block as the phone draws it (one card), and with the grid open: same top, the grid reserved first so the arrow moves nothing.
    #[test]
    fn the_emoji_grid_of_the_last_message_stays_in_the_room_on_a_phone() {
        let room = bubble(16., 100., 420., 760.);
        let items = [Action::Reply, Action::Thread, Action::Copy, Action::Edit, Action::Delete].map(|a| (a, false));
        let (menu, grid) = heights(true, &items, 0, ROW, CELL, 8., PICKER_HEIGHT);
        for b in [bubble(250., 710., 418., 750.), bubble(20., 710., 200., 750.), bubble(250., 600., 418., 760.)] {
            let (block, dy) = phone_block(room, b, W, menu.max(grid), H_MIN);
            assert!(room.contains_rect(block) && block.height() >= grid.max(menu), "{b:?}: {block:?}");
            assert!(b.bottom() - dy + GAP <= block.top() + 0.001);
        }
    }

    #[test]
    fn phone_block_keeps_its_rules_at_the_four_edges_for_short_and_tall_bubbles() {
        let items = [Action::Reply, Action::Thread, Action::Copy, Action::Edit, Action::Delete].map(|a| (a, false));
        for safe_h in (220..=393).chain([874]) {
            let safe = bubble(0., 0., 436., safe_h as f32);
            let view = bubble(0., 60., 436., safe.bottom() - 60.);
            let a = phone_area(view, safe, H_RIS);
            let (top, mid, bot) = (a.top(), a.center().y, a.bottom());
            for set in [&items[..], &items[..1], &[]] {
                for b in [
                    bubble(a.left(), top, a.left() + 160., top + 40.), bubble(a.right() - 160., top, a.right(), top + 40.), // top, left and right edges
                    bubble(a.left(), bot - 40., a.left() + 160., bot), bubble(a.right() - 160., bot - 40., a.right(), bot), // bottom
                    bubble(a.left(), mid - 20., a.left() + 160., mid + 20.), bubble(a.right() - 160., mid - 20., a.right(), mid + 20.),
                    bubble(a.left(), top, a.left() + 300., top + 420.), bubble(a.right() - 300., bot - 420., a.right(), bot),
                    bubble(a.left(), top - 300., a.right(), bot + 300.), // taller than the view
                    bubble(a.left() - 20., mid - 20., a.left() + 100., mid + 20.), bubble(a.right() - 100., mid - 20., a.right() + 20., mid + 20.), // half out sideways
                ] {
                    let ctx = format!("safe height {safe_h}, {} entries, bubble {b:?}", set.len());
                    let entries = phone_menu_layout(view, safe, b, true, set, 0, false).expect(&ctx);
                    let picker = phone_menu_layout(view, safe, b, true, set, 0, true).expect(&ctx);
                    assert_eq!(entries.area, a, "{ctx}: reserve room for the picker");
                    let PhoneMenu { rect: block, dy, .. } = entries;
                    assert_eq!((block.min, dy), (picker.rect.min, picker.dy), "{ctx}");
                    assert!(a.contains_rect(picker.rect), "{ctx}: picker outside the area");
                    assert!(!entries.grid, "{ctx}");
                    let expected_picker = (a.height() - GAP - SLIVER - (2. * PAD + CELL + DIVIDER)).clamp(0., PICKER_HEIGHT);
                    assert_eq!(picker.grid, expected_picker >= MIN_PICKER, "{ctx}: picker availability");
                    if picker.grid {
                        assert_eq!(picker.rect.height(), 2. * PAD + CELL + DIVIDER + expected_picker, "{ctx}: picker height");
                    } else {
                        assert_eq!(picker.rect, block, "{ctx}: entries stay visible when the picker does not fit");
                    }
                    // Inside the screen and the room, fixed distance under what is seen of the bubble, which never goes up and out of view.
                    assert!(a.contains_rect(block) && safe.contains_rect(block), "{ctx}: {block:?} in {a:?}");
                    let seen_bottom = b.bottom().max(a.top()).min(a.bottom());
                    assert_eq!(block.top() - (seen_bottom - dy), GAP, "{ctx}");
                    assert!(seen_bottom - dy >= a.top(), "{ctx}: the bubble rose out of view by {dy}");
                    // Visible part of the bubble (as lifted) not covered by the block.
                    assert!(seen_bottom - dy <= block.top() - GAP + 0.01 && block.top() >= a.top(), "{ctx}: the block covers the visible part of the bubble");
                    // Same edge as the bubble (the far one for own messages), unless the margin pushes it in.
                    let far = b.center().x > a.center().x;
                    let edge = if far { block.right() - b.right().min(a.right()) } else { block.left() - b.left().max(a.left()) };
                    assert!(edge.abs() < 0.01, "{ctx}: edge off by {edge}");
                }
            }
        }
    }

    #[test]
    fn the_phone_arrow_is_only_offered_when_the_picker_fits() {
        let t = matrix_desktop::Theme::Dark.tokens();
        let label = i18n::t("More reactions");
        // Area heights 244 and 245: one point below and exactly at the picker minimum (including the sliver).
        for (height, expected) in [(328., false), (329., true)] {
            let safe = bubble(0., 0., 436., height);
            let view = bubble(0., 60., 436., height - 60.);
            let b = bubble(200., 70., 420., 110.);
            let layout = phone_menu_layout(view, safe, b, true, &ITEMS, 0, false).unwrap();
            let ctx = crate::icons::test_context();
            ctx.enable_accesskit();
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(safe), ..Default::default() }, |ui| {
                let content = Content { react: true, grid: layout.grid, own: &|_| false, items: &ITEMS, readers: &[], avatars: &Default::default(), scroll: true, cell: CELL, row: ROW, gap: 0., picker: layout.picker };
                block(ui, &content, &t);
            });
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.expect("accessibility tree").nodes;
            assert_eq!(nodes.iter().any(|(_, n)| n.label() == Some(label)), expected, "safe height {height}");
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
        assert_eq!(actions(theirs, false, true, false, None), [Reply, Thread, Save, Sticker]);
        assert_eq!(actions(MessagePermissions { edit: false, ..all }, true, true, false, None), [Reply, Thread, Copy, Save, Sticker, Delete]);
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

    /// «Transcribe» reads «voice to text» (an arrow into a letter), not a speech balloon; the bubble button takes the same icon.
    #[cfg(feature = "stt-whisper")]
    #[test]
    fn transcribe_is_drawn_as_an_arrow_into_a_letter() {
        use crate::icons::Icon;
        for action in [super::Action::Transcribe, super::Action::HideTranscript] {
            assert_eq!(action.icon(), Icon::VoiceToText);
        }
        let ctx = crate::icons::test_context();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            crate::icons::paint(ui.painter(), egui::pos2(50., 50.), Icon::VoiceToText, false, 20., egui::Color32::WHITE);
        });
        out.textures_delta.clear();
        let glyphs: Vec<(String, f32)> = out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center().x)),
            _ => None,
        }).collect();
        assert_eq!(glyphs.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["\u{e06c}", "\u{e48a}"]);
        assert!(glyphs[0].1 < glyphs[1].1, "{glyphs:?}");
    }

    #[test]
    #[cfg(feature = "stt-whisper")]
    fn audio_menu_offers_transcription_on_supported_platforms() {
        use matrix_engine::operations::{MessageDetails, OperationResult};
        use matrix_engine::history::MediaKind;
        let dir = std::env::temp_dir().join(format!("gnobbi-transcribe-menu-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        let e = crate::timeline::test_media("$audio", MediaKind::Audio, "Audio", None);
        let matrix_domain::TimelineId::Server(target) = e.id.id.clone() else { unreachable!() };
        assert!(s.ops.select(e.id.clone()));
        s.messages = Some(matrix_desktop::DemoHistory::seeded(e.id.scope.clone(), e));
        let tag = s.ops.selection_tag().unwrap().clone();
        assert!(s.ops.apply(OperationResult::Inspected { tag, target, details: Ok(MessageDetails { body: String::new(), permissions: Default::default() }) }));
        let (_, rows) = entries(&s).unwrap();
        let supported = matrix_engine::transcribe::availability(&matrix_engine::transcribe::Lang::Auto) != matrix_engine::transcribe::Availability::Unsupported;
        assert_eq!(rows.iter().any(|(a, confirm)| a.label(*confirm) == i18n::t("Transcribe")), supported);
    }

    #[test]
    fn an_undecryptable_message_offers_only_report_json_and_delete() {
        use matrix_engine::operations::{MessageDetails, OperationResult};
        let dir = std::env::temp_dir().join(format!("gnobbi-utd-menu-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        s.pins_may = true;
        s.developer = true;
        for (outgoing, redact, expected) in [
            (false, true, vec!["Report", "Copy JSON source", "Delete"]),
            (false, false, vec!["Report", "Copy JSON source"]),
            (true, true, vec!["Copy JSON source", "Delete"]),
        ] {
            let mut e = crate::timeline::test_media("$utd", matrix_engine::history::MediaKind::File, "", None);
            (e.media, e.utd, e.outgoing, e.text) = (None, true, outgoing, "Cifrato · chiavi non disponibili".into());
            e.sender = Some(matrix_engine::history::HistorySender::new("@bob:example.org", Some("Bob")));
            let matrix_domain::TimelineId::Server(target) = e.id.id.clone() else { unreachable!() };
            let id = e.id.clone();
            s.messages = Some(matrix_desktop::DemoHistory::seeded(id.scope.clone(), e));
            assert!(s.ops.select(id));
            let tag = s.ops.selection_tag().unwrap().clone();
            // What the engine answers for a UTD item: no text, only the right to delete.
            let permissions = MessagePermissions { redact, ..Default::default() };
            assert!(s.ops.apply(OperationResult::Inspected { tag, target, details: Ok(MessageDetails { body: String::new(), permissions }) }));
            let (_, rows) = entries(&s).unwrap();
            assert_eq!(rows.iter().map(|(a, confirm)| a.label(*confirm)).collect::<Vec<_>>(), expected, "outgoing {outgoing}, redact {redact}");
            s.close_menu();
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

    /// «Add to my GIFs» for a moving picture, «Add to my stickers» for a still one or a one-frame GIF; never both; the GIF goes to the GIF pack.
    #[test]
    fn a_moving_picture_offers_gifs_and_a_still_one_stickers() {
        use matrix_domain::TimelineId;
        use matrix_engine::operations::{MessageDetails, OperationResult};
        use matrix_engine::history::MediaKind;
        let dir = std::env::temp_dir().join(format!("gnobbi-gif-menu-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        let ctx = egui::Context::default();
        // (mimetype says it moves, the decoder found one frame, expected entry)
        for (animated, one_frame, expected) in [(true, false, "Add to my GIFs"), (false, false, "Add to my stickers"), (true, true, "Add to my stickers")] {
            let mut e = crate::timeline::test_media("$g", MediaKind::Image, "Image", Some(1024));
            e.media.as_mut().unwrap().animated = animated;
            let TimelineId::Server(target) = e.id.id.clone() else { unreachable!() };
            let id = e.id.clone();
            s.draft_scope = Some(id.scope.clone());
            s.messages = Some(matrix_desktop::DemoHistory::seeded(id.scope.clone(), e));
            Session::note_frames(&mut s.still, &target, !one_frame);
            assert!(s.ops.select(id));
            let tag = s.ops.selection_tag().unwrap().clone();
            let permissions = MessagePermissions { reply: true, ..Default::default() };
            assert!(s.ops.apply(OperationResult::Inspected { tag, target, details: Ok(MessageDetails { body: String::new(), permissions }) }));
            let (_, rows) = entries(&s).unwrap();
            let labels: Vec<_> = rows.iter().map(|(a, confirm)| a.label(*confirm)).filter(|l| l.starts_with("Add to my")).collect();
            assert_eq!(labels, [expected], "animated {animated}, one frame {one_frame}: one entry only");
            if expected == "Add to my GIFs" {
                apply(&ctx, &mut s, Action::Gif);
                assert!(matches!(s.stickers.edits.last(), Some(matrix_engine::stickers::PackEdit::AddMessage { gif: true, .. })), "saved in the GIF pack");
            } else {
                s.close_menu();
            }
        }
    }

    /// A short video offers «Add to my GIFs», a long one or a big one does not.
    #[test]
    fn a_short_video_offers_gifs() {
        use matrix_engine::history::MediaKind;
        for (duration, size, offered) in [(Some("0:04"), 1000u64, true), (None, 1000, true), (Some("0:42"), 1000, false), (Some("0:04"), 50 << 20, false)] {
            let mut e = crate::timeline::test_media("$v", MediaKind::Video, "Video", Some(size));
            e.video = Some(matrix_desktop::VideoFacts { duration: duration.map(Into::into), size: None });
            assert_eq!(gif_video(&e), offered, "{duration:?} {size}");
        }
    }

    /// The menu itself, on a received MP4: the entry is there under the limit (and saves to the GIF pack), absent over it.
    #[test]
    fn the_menu_of_a_short_mp4_saves_it_to_the_gifs() {
        use matrix_engine::operations::{MessageDetails, OperationResult};
        let dir = std::env::temp_dir().join(format!("gnobbi-mp4-menu-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        for (size, offered) in [(1000, true), (50 << 20, false)] {
            let mut e = crate::timeline::test_media("$v", matrix_engine::history::MediaKind::Video, "Video", Some(size));
            e.video = Some(matrix_desktop::VideoFacts { duration: Some("0:04".into()), size: None });
            let matrix_domain::TimelineId::Server(target) = e.id.id.clone() else { unreachable!() };
            let id = e.id.clone();
            s.draft_scope = Some(id.scope.clone());
            s.messages = Some(matrix_desktop::DemoHistory::seeded(id.scope.clone(), e));
            assert!(s.ops.select(id));
            let tag = s.ops.selection_tag().unwrap().clone();
            assert!(s.ops.apply(OperationResult::Inspected { tag, target, details: Ok(MessageDetails { body: String::new(), permissions: Default::default() }) }));
            let (_, rows) = entries(&s).unwrap();
            assert_eq!(rows.iter().any(|(a, _)| *a == Action::Gif), offered, "{size}");
            if offered {
                apply(&egui::Context::default(), &mut s, Action::Gif);
                assert!(matches!(s.stickers.edits.last(), Some(matrix_engine::stickers::PackEdit::AddMessage { gif: true, .. })));
            } else {
                s.close_menu();
            }
        }
    }

    #[test]
    #[cfg(not(target_os = "android"))]
    fn copy_image_is_offered_only_on_a_shown_picture() {
        use matrix_domain::TimelineId;
        use matrix_engine::operations::{MessageDetails, OperationResult};
        use matrix_engine::history::MediaKind;
        let dir = std::env::temp_dir().join(format!("gnobbi-copy-pic-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        let ctx = egui::Context::default();
        for (kind, caption, shown, expected) in [
            (MediaKind::Image, "", true, vec!["Copy", "Save"]),
            (MediaKind::Image, "Holiday", true, vec!["Copy", "Copy image", "Save"]),
            (MediaKind::Image, "", false, vec!["Save"]),
            (MediaKind::Video, "", true, vec![]),
            (MediaKind::Audio, "", true, vec![]),
            (MediaKind::File, "", true, vec![]),
        ] {
            let mut e = crate::timeline::test_media("$c", kind, "Media", Some(1024));
            e.text = caption.into();
            let TimelineId::Server(target) = e.id.id.clone() else { unreachable!() };
            let id = e.id.clone();
            s.draft_scope = Some(id.scope.clone());
            s.messages = Some(matrix_desktop::DemoHistory::seeded(id.scope.clone(), e));
            s.pictures.clear();
            if shown {
                s.pictures.insert(target.clone(), ctx.load_texture("c", egui::ColorImage::filled([1, 1], egui::Color32::RED), Default::default()));
            }
            assert!(s.ops.select(id));
            let tag = s.ops.selection_tag().unwrap().clone();
            assert!(s.ops.apply(OperationResult::Inspected { tag, target, details: Ok(MessageDetails { body: String::new(), permissions: Default::default() }) }));
            let (_, rows) = entries(&s).unwrap();
            let labels: Vec<_> = rows.iter().map(|(a, c)| a.label(*c)).filter(|l| l.starts_with("Copy") || *l == "Save").collect();
            assert_eq!(labels, expected, "{kind:?}, caption {caption:?}, shown {shown}");
            s.close_menu();
        }
        // No picture to copy: plain text (its «Copy» is the text), a deleted one, one that cannot be decrypted.
        for (what, redacted, utd) in [("text", false, false), ("redacted", true, false), ("undecryptable", false, true)] {
            let mut e = crate::timeline::test_media("$c", MediaKind::Image, "Media", Some(1024));
            let TimelineId::Server(target) = e.id.id.clone() else { unreachable!() };
            (e.text, e.redacted, e.utd) = ("Holiday".into(), redacted, utd);
            if what == "text" {
                e.media = None;
            }
            let id = e.id.clone();
            s.messages = Some(matrix_desktop::DemoHistory::seeded(id.scope.clone(), e));
            s.pictures.insert(target.clone(), ctx.load_texture("c", egui::ColorImage::filled([1, 1], egui::Color32::RED), Default::default()));
            assert!(s.ops.select(id));
            let tag = s.ops.selection_tag().unwrap().clone();
            assert!(s.ops.apply(OperationResult::Inspected { tag, target, details: Ok(MessageDetails { body: String::new(), permissions: Default::default() }) }));
            assert!(shown_picture(&s).is_none(), "{what}");
            let rows = entries(&s).map(|(_, rows)| rows).unwrap_or_default();
            assert!(!rows.iter().any(|(a, _)| *a == Action::CopyImage), "{what}");
            s.close_menu();
        }
    }

    #[test]
    fn copy_entries_are_named_buttons_for_screen_readers_in_the_phone_menu() {
        let t = matrix_desktop::Theme::Dark.tokens();
        let items = [(Action::Copy, false), (Action::CopyImage, false)];
        for language in ["en", "it"] {
            use matrix_desktop::i18n::{Preference, apply};
            apply(Preference::Fixed(language), None);
            let ctx = crate::icons::test_context();
            ctx.enable_accesskit();
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(436., 800.));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                let content = Content { react: false, grid: false, own: &|_| false, items: &items, readers: &[], avatars: &Default::default(), scroll: false, cell: CELL, row: ROW, gap: 0., picker: 0. };
                block(ui, &content, &t);
            });
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.expect("accessibility tree").nodes;
            let names: Vec<_> = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button).filter_map(|(_, n)| n.label()).collect();
            let expected: &[&str] = if language == "it" { &["Copia", "Copia immagine"] } else { &["Copy", "Copy image"] };
            assert!(expected.iter().all(|e| names.contains(e)), "{language}: {names:?}");
        }
        matrix_desktop::i18n::apply(matrix_desktop::i18n::Preference::Fixed("en"), None);
    }

    #[test]
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn save_on_a_picture_starts_the_save_and_on_a_file_too() {
        use matrix_engine::history::MediaKind;
        let dir = std::env::temp_dir().join(format!("gnobbi-save-pic-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        let ctx = egui::Context::default();
        for (kind, name) in [(MediaKind::Image, "p.png"), (MediaKind::File, "a.pdf")] {
            let mut e = crate::timeline::test_media("$m", kind, "Media", Some(1024));
            e.attachment_name = Some(name.into());
            let id = e.id.clone();
            s.draft_scope = Some(id.scope.clone());
            s.messages = Some(matrix_desktop::DemoHistory::seeded(id.scope.clone(), e));
            assert!(s.ops.select(id));
            apply(&ctx, &mut s, Action::Save);
            assert!(s.pending_save.is_some(), "{name}: Save must open the save dialog");
            s.pending_save = None;
        }
    }

    #[test]
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn share_on_an_openable_file_starts_the_share_and_not_the_open() {
        use matrix_engine::history::MediaKind;
        let dir = std::env::temp_dir().join(format!("gnobbi-share-menu-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let _ = std::fs::remove_dir_all(&dir);
        let ctx = egui::Context::default();
        for (name, expected) in [("a.pdf", Some(true)), ("a.exe", None)] {
            let mut e = crate::timeline::test_media("$m", MediaKind::File, "File", Some(1024));
            e.attachment_name = Some(name.into());
            let id = e.id.clone();
            s.draft_scope = Some(id.scope.clone());
            s.messages = Some(matrix_desktop::DemoHistory::seeded(id.scope.clone(), e));
            assert!(s.ops.select(id));
            apply(&ctx, &mut s, Action::Share);
            assert_eq!(s.file_request(), expected, "{name}");
            s.close_menu();
            s.cancel_transfer();
        }
    }

    #[test]
    fn entries_by_kind_of_message() {
        use Action::*;
        let own = MessagePermissions { reply: true, edit: true, redact: true, react: true, forward: false };
        let theirs = MessagePermissions { reply: true, edit: false, redact: false, react: true, forward: false };
        // (permissions, text to copy, picture or sticker) as `entries` reads them from the message.
        assert_eq!(actions(own, true, false, false, None), [Reply, Thread, Copy, Edit, Delete], "own text");
        assert_eq!(actions(theirs, true, false, false, None), [Reply, Thread, Copy], "someone else's text");
        assert_eq!(actions(MessagePermissions { edit: false, ..own }, false, true, false, None), [Reply, Thread, Save, Sticker, Delete], "own sticker");
        assert_eq!(actions(theirs, false, true, false, None), [Reply, Thread, Save, Sticker], "someone else's sticker");
    }

    #[test]
    fn the_body_is_as_tall_as_its_rows_lines_and_readers() {
        let rows = |n: usize, delete: bool| (0..n).map(|i| (if delete && i == n - 1 { Action::Delete } else { Action::Reply }, false)).collect::<Vec<_>>();
        assert_eq!(body_height(&rows(3, false), 0, 36.), 108.);
        assert_eq!(body_height(&rows(3, true), 0, 36.), 108. + DIVIDER, "a line before Delete");
        assert_eq!(body_height(&rows(1, true), 0, 36.), 36., "Delete alone: no line");
        assert_eq!(body_height(&rows(3, true), 2, 48.), 5. * 48. + 2. * DIVIDER, "readers: a line and a row each");
        assert_eq!(body_height(&[], 11, 48.), 9. * 48., "eight and the «+N»");
        assert_eq!(body_height(&[], 1, 48.), 48.);
        // What is drawn takes exactly that (the long-press card is sized from it).
        let ctx = crate::icons::test_context();
        let readers = [(matrix_engine::history::HistorySender::new("@b:t", Some("Bruno")), Some(1_000u64))];
        let many: Vec<_> = (0..11).map(|i| (matrix_engine::history::HistorySender::new(&format!("@u{i}:t"), Some("A very long reader name that cannot fit a narrow phone menu")), (i % 2 == 0).then_some(1_000u64 + i))).collect();
        for (items, readers) in [(rows(3, true), &readers[..]), (rows(2, false), &[][..]), (rows(1, true), &readers[..]), (rows(2, true), &many[..])] {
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
    struct Out { card: Rect, timeline_clicked: bool, closed: bool }

    const ITEMS: [(Action, bool); 2] = [(Action::Reply, false), (Action::Delete, false)];

    /// Draws the right-click menu the way `message_menu` does (the same `desktop_size`, `desktop_block`, `desktop_menu` and `block`), over a
    /// clickable background, with the same close rule (`pressed_outside`). It opens at `click`, on a message that is a point there.
    fn frame(ctx: &egui::Context, size: Vec2, events: Vec<egui::Event>, click: Pos2) -> Out {
        let t = matrix_desktop::Theme::Dark.tokens();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), events, ..Default::default() };
        let mut out = Out { card: Rect::NOTHING, timeline_clicked: false, closed: false };
        let mut full = ctx.run_ui(input, |ui| {
            out.timeline_clicked = ui.interact(ui.max_rect(), egui::Id::new("timeline"), Sense::click()).clicked();
            let ctx = ui.ctx().clone();
            let frame = egui::Frame::menu(&ctx.global_style()).fill(rgb(t.surface));
            let (inner, reserved) = desktop_size(&ctx, &frame, true, &ITEMS, 0);
            let window = ctx.content_rect().shrink(8.);
            let at = desktop_block(window, window, click, Rect::from_center_size(click, vec2(60., 30.)), reserved.x, reserved.y);
            let (cards, _, outside) = desktop_menu(&ctx, at, |ui, cards| {
                cards.push(frame.show(ui, |ui| {
                    ui.set_width(inner);
                    let content = Content { react: true, grid: more_open(ui.ctx()), own: &|_| false, items: &ITEMS, readers: &[], avatars: &Default::default(), scroll: false, cell: quick_side(ui.ctx()), row: row_height(), gap: QUICK_GAP, picker: desktop_picker(ui.ctx(), quick_side(ui.ctx())) };
                    if let Some(Pick::Picker) = block(ui, &content, &t) {
                        let open = more_open(ui.ctx());
                        ui.data_mut(|d| d.insert_temp(egui::Id::new(MORE_ID), !open));
                    }
                }).response.rect);
            });
            out.closed = outside;
            out.card = cards[0];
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

    /// The frame's margin (`Frame::menu`): the first cell starts that far inside the card.
    fn inset() -> f32 { egui::Frame::menu(&egui::Style::default()).total_margin().left }

    /// Where the arrow (last cell of the row) and the first emoji are.
    fn arrow(card: Rect) -> Pos2 {
        let side = quick_side_for_test();
        pos2(card.right() - inset() - (card.width() - 2. * inset() - 6. * QUICK_GAP) / 14., card.top() + inset() + side / 2.)
    }
    fn first_emoji(card: Rect) -> Pos2 { pos2(card.left() + inset() + (card.width() - 2. * inset() - 6. * QUICK_GAP) / 14., card.top() + inset() + quick_side_for_test() / 2.) }

    fn quick_side_for_test() -> f32 {
        crate::metrics::button().max(38.)
    }

    /// Clicks `target`; returns (menu closed on the press, timeline reached by press or release).
    fn click(ctx: &egui::Context, size: Vec2, at: Pos2, target: Pos2) -> (bool, bool) {
        frame(ctx, size, vec![egui::Event::PointerMoved(target)], at);
        let down = frame(ctx, size, vec![press(target, true)], at);
        let up = frame(ctx, size, vec![press(target, false)], at);
        (down.closed || up.closed, down.timeline_clicked || up.timeline_clicked)
    }

    #[test]
    fn the_block_stays_clickable_and_blocks_the_timeline_at_every_edge() {
        let size = vec2(400., 600.);
        for at in [pos2(20., 300.), pos2(380., 300.), pos2(5., 300.), pos2(200., 3.), pos2(200., 595.), pos2(380., 595.)] {
            let (ctx, Out { card, .. }) = open_at(size, at);
            assert!(Rect::from_min_size(Pos2::ZERO, size).shrink(8.).contains_rect(card), "8 pt margin at {at:?}: {card:?}");
            // The arrow, an emoji, and the strip of the card margin above the cells.
            for target in [arrow(card), first_emoji(card), pos2(card.center().x, card.top() + 1.)] {
                assert!(in_menu(&[card], target), "{target:?} outside the menu at {at:?}");
                let (closed, reached) = click(&ctx, size, at, target);
                assert!(!closed && !reached, "the click on {target:?} closed the menu ({closed}) or reached the timeline ({reached}) at {at:?}");
            }
        }
    }

    #[test]
    fn the_arrow_at_the_right_edge_opens_the_grid_in_place_and_keeps_the_menu() {
        let size = vec2(400., 600.);
        let at = pos2(390., 300.);
        let (ctx, Out { card, .. }) = open_at(size, at);
        assert!(!more_open(&ctx));
        let (closed, reached) = click(&ctx, size, at, arrow(card));
        assert!(!closed && !reached, "arrow click: closed {closed}, reached the timeline {reached}");
        assert!(more_open(&ctx), "the grid did not open");
        let mut grown = frame(&ctx, size, vec![], at);
        for _ in 0..5 { grown = frame(&ctx, size, vec![], at); }
        assert_eq!((grown.card.min, grown.card.width()), (card.min, card.width()), "the grid moved or widened the block: {card:?} -> {:?}", grown.card);
        assert!(Rect::from_min_size(Pos2::ZERO, size).shrink(8.).contains_rect(grown.card), "the open grid leaves the window: {:?}", grown.card);
        // A second click on the arrow folds the grid back, still not closing the menu.
        let (closed, reached) = click(&ctx, size, at, arrow(grown.card));
        assert!(!closed && !reached && !more_open(&ctx), "second arrow click: closed {closed}, reached {reached}, open {}", more_open(&ctx));
    }

    #[test]
    fn a_press_really_outside_closes_the_menu() {
        let size = vec2(400., 600.);
        let at = pos2(390., 300.);
        let (ctx, Out { card, .. }) = open_at(size, at);
        for far in [pos2(2., 2.), pos2(card.left() - 5., card.center().y), pos2(card.center().x, card.top() - 5.), pos2(card.center().x, card.bottom() + 5.)] {
            assert!(!in_menu(&[card], far), "{far:?} is inside");
            assert!(click(&ctx, size, at, far).0, "the press at {far:?} did not close the menu");
        }
    }

    /// The grid opened from the arrow of a menu at the bottom edge, the right edge and the bottom right corner of a 1280x800 window: the block is
    /// placed for the taller of entries and grid, so the arrow neither closes the menu nor moves it, and both states end inside the window.
    #[test]
    fn the_arrow_opens_the_grid_inside_the_window_at_the_bottom_and_the_corner() {
        let size = vec2(1280., 800.);
        let window = Rect::from_min_size(Pos2::ZERO, size).shrink(8.);
        for at in [pos2(600., 480.), pos2(600., 722.), pos2(600., 795.), pos2(1270., 400.), pos2(1270., 722.), pos2(1275., 795.)] {
            let ctx = egui::Context::default();
            let run = |events: Vec<egui::Event>| frame(&ctx, size, events, at);
            let mut o = run(vec![]);
            for _ in 0..3 { o = run(vec![]); }
            let closed_card = o.card;
            assert!(window.expand(0.5).contains_rect(closed_card), "closed menu leaves the window at {at:?}: {closed_card:?}");
            run(vec![egui::Event::PointerMoved(arrow(closed_card))]);
            let down = run(vec![press(arrow(closed_card), true)]);
            let up = run(vec![press(arrow(closed_card), false)]);
            assert!(!down.closed && !up.closed && !down.timeline_clicked && !up.timeline_clicked, "the arrow click closed the menu or reached the timeline at {at:?}");
            assert!(more_open(&ctx), "the grid did not open at {at:?}");
            for _ in 0..5 { o = run(vec![]); }
            assert!(o.card.height() > closed_card.height(), "the card did not grow into the grid at {at:?}: {:?} (was {closed_card:?}, open {})", o.card, more_open(&ctx));
            assert_eq!(o.card.min, closed_card.min, "the grid moved the block at {at:?}");
            assert!(window.expand(0.5).contains_rect(o.card), "the open grid leaves the window at {at:?}: {:?}", o.card);
        }
    }

    /// Desktop 1280x800 at the left and top edges too: one card holds the quick row (the arrow is inside it, no gap to the entries), the arrow
    /// near the bottom edge keeps the menu open and the grid opens in place.
    #[test]
    fn the_arrow_keeps_the_menu_at_all_four_edges_of_a_1280_window() {
        let size = vec2(1280., 800.);
        let window = Rect::from_min_size(Pos2::ZERO, size).shrink(8.);
        for at in [pos2(3., 400.), pos2(1277., 400.), pos2(640., 3.), pos2(640., 797.), pos2(3., 3.), pos2(1277., 797.)] {
            let (ctx, Out { card, .. }) = open_at(size, at);
            assert!(window.expand(0.5).contains_rect(card), "{at:?}: {card:?}");
            assert!(card.contains(arrow(card)) && card.contains(first_emoji(card)), "quick row not in the one card at {at:?}: {card:?}");
            let (closed, reached) = click(&ctx, size, at, arrow(card));
            assert!(!closed && !reached && more_open(&ctx), "arrow at {at:?}: closed {closed}, reached {reached}, grid {}", more_open(&ctx));
            let mut o = frame(&ctx, size, vec![], at);
            for _ in 0..5 { o = frame(&ctx, size, vec![], at); }
            assert_eq!(o.card.min, card.min, "the grid moved the block at {at:?}");
            assert!(window.expand(0.5).contains_rect(o.card), "{at:?}: {:?}", o.card);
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
                // A window shorter than the open grid cannot hold it; then the card must still start inside.
                assert!(window.contains(o.card.left_top()) && o.card.right() <= window.right() + 0.5, "card {:?} leaves {window:?} at {at:?}", o.card);
                if o.card.height() <= window.height() { assert!(window.expand(0.5).contains_rect(o.card), "{:?} leaves {window:?} at {at:?} in {size:?}", o.card); }
                let (closed, reached) = click(&ctx, size, at, arrow(o.card));
                assert!(!closed && !reached || !window.contains(arrow(o.card)), "arrow click at {at:?} in {size:?}: closed {closed}, reached {reached}");
            }
        }
    }

    #[test]
    fn no_cards_means_no_menu_and_nothing_to_block() {
        assert!(!in_menu(&[], pos2(1., 1.)));
        assert!(!hull(&[]).is_positive());
    }

    #[test]
    fn a_press_is_in_the_menu_when_it_is_in_the_card() {
        let card = Rect::from_min_max(pos2(100., 300.), pos2(392., 400.));
        assert!(in_menu(&[card], pos2(380., 380.)));
        assert!(!in_menu(&[card], pos2(395., 380.)));
        assert_eq!(hull(&[card]), card);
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

    /// The window shrank under an open menu: the timeline's viewport is still the old one (x 455..1272), the safe area the new one (0..436).
    #[test]
    fn a_shrunk_window_leaves_no_block_and_never_a_negative_one() {
        let (view, safe) = (bubble(455., 60., 1272., 740.), bubble(0., 0., 436., 800.));
        let a = phone_area(view, safe, H_RIS);
        assert!(a.width() < 0., "{a:?}");
        let (block, _) = phone_block(a, bubble(500., 300., 700., 340.), W, H_RIS, H_MIN);
        assert!(block.width() >= 0. && block.height() >= 0., "{block:?}");
        assert!(phone_layout(view, safe, bubble(500., 300., 700., 340.), H_RIS, H_MIN).is_none());
        // Too low for the block, too: the keyboard and a short window.
        assert!(phone_layout(bubble(0., 0., 436., 120.), bubble(0., 0., 436., 120.), bubble(20., 40., 200., 80.), H_RIS, H_MIN).is_none());
    }

    /// The same, through egui: the block is drawn after the shrink (when there is one) and the frame does not panic (egui asserts on a
    /// negative size in debug builds).
    #[test]
    fn a_frame_after_the_window_shrank_draws_without_panic() {
        let t = matrix_desktop::Theme::Dark.tokens();
        let ctx = egui::Context::default();
        let size = vec2(436., 800.);
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), ..Default::default() };
            let mut full = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                let safe = ctx.content_rect();
                let under = egui::Painter::new(ctx.clone(), egui::LayerId::background(), safe);
                if let Some((rect, ..)) = phone_layout(bubble(455., 60., 1272., 740.), safe, bubble(500., 300., 700., 340.), H_RIS, H_MIN) {
                    card(&ctx, &under, rect, 1., egui::emath::TSTransform::IDENTITY, &t, |ui| { ui.label("x"); });
                }
                // The viewport that is up to date still draws.
                let (rect, ..) = phone_layout(bubble(0., 60., 436., 740.), safe, bubble(20., 300., 200., 340.), H_RIS, H_MIN).unwrap();
                card(&ctx, &under, rect, 1., egui::emath::TSTransform::IDENTITY, &t, |ui| { ui.label("x"); });
            });
            full.textures_delta.clear();
        }
    }

    /// A lifted bubble that overlaps the right-click block is painted under it (the block is on `Tooltip`, the bubble on `Foreground`, and
    /// `show` moves the bubble's layer to the top of its own order every frame).
    #[test]
    fn the_right_click_block_is_above_the_lifted_bubble() {
        let ctx = egui::Context::default();
        let at = pos2(300., 300.);
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 700.))), ..Default::default() };
            let mut full = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                desktop_menu(&ctx, at, |ui, _| { ui.label("menu entry with some width"); });
                egui::Area::new(egui::Id::new("message-lift")).order(egui::Order::Foreground).fixed_pos(pos2(0., 0.)).show(&ctx, |ui| {
                    ui.allocate_exact_size(vec2(900., 700.), Sense::click());
                });
                ctx.move_to_top(lift_layer());
            });
            full.textures_delta.clear();
        }
        assert_eq!(ctx.layer_id_at(at + vec2(5., 5.)).map(|l| l.id), Some(egui::Id::new("message-menu")));
    }

    fn session_with_menu(tag: &str) -> (Session, matrix_domain::ScopedTimelineId, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("gnobbi-{tag}-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
        let e = crate::timeline::test_media("$m", matrix_engine::history::MediaKind::File, "File", None);
        let id = e.id.clone();
        s.messages = Some(matrix_desktop::DemoHistory::seeded(id.scope.clone(), e));
        s.open_menu(id.clone(), egui::pos2(100., 120.));
        (s, id, dir)
    }

    #[test]
    fn a_failed_inspect_closes_the_popup_with_a_visible_error() {
        use matrix_engine::operations::{OperationError, OperationResult};
        let (mut s, id, dir) = session_with_menu("inspect-error");
        let _ = std::fs::remove_dir_all(&dir);
        let matrix_domain::TimelineId::Server(target) = id.id.clone() else { unreachable!() };
        let tag = s.ops.selection_tag().unwrap().clone();
        assert!(s.ops.apply(OperationResult::Inspected { tag, target, details: Err(OperationError::Transport) }));
        s.lift = Some(Lift::new(id, Rect::from_min_size(egui::pos2(50., 300.), vec2(200., 40.)), Rect::from_min_size(egui::Pos2::ZERO, vec2(436., 700.)), false));
        let ctx = crate::icons::test_context();
        let t = matrix_desktop::DARK;
        let mut out = ctx.run_ui(Default::default(), |ui| show(ui.ctx(), &mut s, &t));
        out.textures_delta.clear();
        assert!(s.menu.is_none());
        assert!(s.room_error.is_some(), "the closing is said, not silent");
    }

    #[test]
    fn an_unanswered_inspect_never_leaves_a_mute_veil() {
        let (mut s, id, dir) = session_with_menu("inspect-silent");
        let _ = std::fs::remove_dir_all(&dir);
        let mut lift = Lift::new(id, Rect::from_min_size(egui::pos2(50., 300.), vec2(200., 40.)), Rect::from_min_size(egui::Pos2::ZERO, vec2(436., 700.)), false);
        lift.opened = Instant::now() - ANSWER_WAIT;
        s.lift = Some(lift);
        let ctx = crate::icons::test_context();
        let t = matrix_desktop::DARK;
        let mut out = ctx.run_ui(Default::default(), |ui| show(ui.ctx(), &mut s, &t));
        out.textures_delta.clear();
        assert!(s.menu.is_none());
        assert!(s.room_error.is_some(), "the closing is said, not silent");
    }
}
