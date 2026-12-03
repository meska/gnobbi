//! Pinned messages of a room, only the look: the bar under the room header (`bar`) and the list of all of them (`list`).
//! The caller owns the pins (newest first) and the position of the bar, draws them and acts on the returned action.
//! Nothing here reads the room, jumps or unpins. The «Pin»/«Unpin» menu entries are in `touch_menu`.
use crate::avatar::Avatar;
use crate::icons::Icon;
use crate::list::{one_line, rgb};
use eframe::egui::{self, Rect, Sense, Vec2, pos2};
use matrix_desktop::{DesignTokens, i18n};

const PAD: f32 = 12.;
const BAR: f32 = 44.;
const THUMB: f32 = 32.;
const AVATAR: f32 = 40.;
/// The picture of a row, before its text.
const MINI: f32 = 18.;
/// The marker at the start of the bar: its height, and how many pieces it shows at most.
const MARK: f32 = 32.;
const PIECES: usize = 4;
/// The list in a wide window.
const CARD: Vec2 = Vec2::new(400., 560.);
const BAR_ID: &str = "pinned-bar";
const OPEN_ID: &str = "pinned-open";

pub enum Kind {
    Text,
    /// With its small picture when the caller has one.
    Image(Option<egui::TextureId>),
    File,
    Deleted,
}

pub struct Pin {
    /// Stable: the event id.
    pub key: String,
    pub sender: String,
    pub initials: String,
    pub color: u32,
    pub avatar: Avatar,
    /// The message, the caption or the file name; may be empty for a picture.
    pub text: String,
    pub kind: Kind,
    /// As the timeline writes it.
    pub time: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BarAction {
    /// A tap: go to the pin on show, then show the next one.
    Next,
    /// The icon, a long press or a right click.
    OpenList,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ListAction {
    Close,
    /// Index in the pins: go to that message.
    Open(usize),
    Unpin(usize),
}

/// What a pin says on one line: its text, or the name of what it is.
fn words(pin: &Pin) -> &str {
    match (pin.text.trim().is_empty(), &pin.kind) {
        (false, _) => &pin.text,
        (true, Kind::Image(_)) => i18n::t("Photo"),
        (true, Kind::File) => i18n::t("File"),
        (true, Kind::Text) => "",
        (true, Kind::Deleted) => i18n::t("Message deleted"),
    }
}

/// Pieces of the marker and the lit one: one per pin up to `PIECES`, more pins share them in order.
fn mark(current: usize, pins: usize) -> (usize, usize) {
    let pieces = pins.clamp(1, PIECES);
    (pieces, current.min(pins.saturating_sub(1)) * pieces / pins.max(1))
}

/// The bar of a room with pins, a top panel of `ui` (call it right after the header); nothing at all without pins.
/// `current` is the pin on show.
pub fn bar(ui: &mut egui::Ui, pins: &[Pin], current: usize, t: &DesignTokens) -> Option<BarAction> {
    let current = current.min(pins.len().checked_sub(1)?);
    let pin = &pins[current];
    let mut action = None;
    let fill = crate::list_fill(t);
    egui::Panel::top(BAR_ID).exact_size(BAR.max(crate::metrics::button())).show_separator_line(false).frame(egui::Frame::NONE.fill(fill)).show(ui, |ui| {
        let (rect, m, side) = (ui.max_rect(), crate::metrics::get(), crate::metrics::button());
        let said = words(pin);
        let resp = crate::metrics::clickable(ui.interact(rect, egui::Id::unique(BAR_ID), Sense::click()));
        if resp.is_pointer_button_down_on() || (resp.hovered() && crate::mobile::hover(ui.ctx())) {
            ui.painter().rect_filled(rect, 0., rgb(t.input));
        }
        if resp.has_focus() {
            ui.painter().rect_stroke(rect, 0., ui.visuals().selection.stroke, egui::StrokeKind::Inside);
        }
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1., rgb(t.border)));
        // Worked out for LTR; `flip`/`flip_pos`/`place` put each piece on its side.
        let (pieces, lit) = mark(current, pins.len());
        let piece = (MARK - 2. * (pieces - 1) as f32) / pieces as f32;
        for i in 0..pieces {
            let r = Rect::from_min_size(pos2(rect.left() + PAD, rect.center().y - MARK / 2. + i as f32 * (piece + 2.)), Vec2::new(2., piece));
            ui.painter().rect_filled(crate::dir::flip(rect, r), 1., if i == lit { rgb(t.accent) } else { rgb(t.accent).gamma_multiply(0.35) });
        }
        let mut left = rect.left() + PAD + 2. + 10.;
        if let Kind::Image(Some(picture)) = pin.kind {
            let r = Rect::from_min_size(pos2(left, rect.center().y - THUMB / 2.), Vec2::splat(THUMB));
            egui::Image::from_texture((picture, r.size())).corner_radius(4).paint_at(ui, crate::dir::flip(rect, r));
            left += THUMB + 10.;
        }
        let button = Rect::from_center_size(pos2(rect.right() - 4. - side / 2., rect.center().y), Vec2::splat(side));
        let mut right = button.left() - 4.;
        if pins.len() > 1 {
            let count = ui.painter().layout_no_wrap(format!("{}/{}", current + 1, pins.len()), egui::FontId::proportional(m.secondary + 1.), rgb(t.secondary));
            right -= count.size().x;
            ui.painter().galley(crate::dir::place(rect, pos2(right, rect.center().y - count.size().y / 2.), count.size().x), count, rgb(t.secondary));
            right -= 10.;
        }
        let title = one_line(ui, i18n::t("Pinned message"), m.secondary + 1., rgb(t.accent), (right - left).max(20.));
        let clip = if matches!(pin.kind, Kind::File) { m.body + 4. } else { 0. };
        let text = one_line(ui, said, m.body, rgb(t.text), (right - left - clip).max(20.));
        let top = rect.center().y - (title.size().y + 2. + text.size().y) / 2.;
        let line = top + title.size().y + 2.;
        ui.painter().galley(crate::dir::place(rect, pos2(left, top), title.size().x), title, rgb(t.accent));
        if clip > 0. {
            crate::icons::paint(ui.painter(), crate::dir::flip_pos(rect, pos2(left + m.body / 2., line + text.size().y / 2.)), Icon::Paperclip, false, m.body, rgb(t.secondary));
        }
        ui.painter().galley(crate::dir::place(rect, pos2(left + clip, line), text.size().x), text, rgb(t.text));
        let spoken = if pins.len() > 1 {
            i18n::t("Pinned message {i} of {n}: {text}").replace("{i}", &(current + 1).to_string()).replace("{n}", &pins.len().to_string()).replace("{text}", said)
        } else {
            i18n::t("Pinned message: {text}").replace("{text}", said)
        };
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &spoken));
        let open = crate::icons::button_at(ui, crate::dir::flip(rect, button), egui::Id::unique(OPEN_ID), Icon::PushPin, false, m.icon, i18n::t("Pinned messages"), None, true, 1.);
        // shortcut: the long press is egui's own long touch, slower than the message menu's hold; use `touch_menu::LongPress` if it feels late on a phone.
        if open.clicked() || resp.long_touched() || resp.secondary_clicked() {
            action = Some(BarAction::OpenList);
        } else if resp.clicked() {
            action = Some(BarAction::Next);
        }
    });
    action
}

/// Every pin of the room: a card over the app in a wide window, the whole screen on a phone. `can_unpin` puts the unpin button on each row.
pub fn list(ctx: &egui::Context, pins: &[Pin], can_unpin: bool, t: &DesignTokens) -> Option<ListAction> {
    let mut action = None;
    if crate::layout::compact(ctx) {
        let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
        let fill = crate::list_fill(t);
        egui::Area::new(egui::Id::unique("pinned-list")).order(egui::Order::Foreground).fixed_pos(all.min).show(ctx, |ui| {
            // The bands outside the safe area too: the area's own painter is clipped to it.
            egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., fill);
            ui.allocate_rect(all, Sense::click()); // nothing under the list gets the taps
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
            ui.set_clip_rect(safe);
            action = body(&mut ui, safe, pins, can_unpin, t);
        });
    } else {
        // As tall as its pins, room for three at least (the empty list too).
        let side = crate::metrics::button();
        let tall = 8. + side + 8. + pins.len().max(3) as f32 * crate::rows::ROW.max(side) + 8.;
        let size = Vec2::new(CARD.x, tall.min(CARD.y)).min(ctx.content_rect().size() - Vec2::splat(48.));
        let frame = egui::Frame::popup(&ctx.style_of(ctx.theme())).fill(rgb(t.surface)).stroke(egui::Stroke::NONE).corner_radius(12).inner_margin(0);
        let modal = egui::Modal::new(egui::Id::unique("pinned-list")).frame(frame).show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.set_clip_rect(rect);
            action = body(ui, rect, pins, can_unpin, t);
        });
        if modal.should_close() {
            action = Some(ListAction::Close);
        }
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        action = Some(ListAction::Close);
    }
    action
}

/// The title row, then the pins in what is left of `rect`.
fn body(ui: &mut egui::Ui, rect: Rect, pins: &[Pin], can_unpin: bool, t: &DesignTokens) -> Option<ListAction> {
    let mut action = None;
    let side = crate::metrics::button();
    let (head, rows) = rect.split_top_bottom_at_y(rect.top() + 8. + side + 8.);
    ui.scope_builder(egui::UiBuilder::new().max_rect(head.shrink2(Vec2::new(PAD, 8.))), |ui| crate::dir::scope(ui, |ui| {
        ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), side), crate::dir::row_rev(egui::Align::Center), |ui| {
            if ui.add(egui::Button::new(i18n::t("Close")).min_size(Vec2::new(side, side))).clicked() {
                action = Some(ListAction::Close);
            }
            ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(i18n::t("Pinned messages")).size(crate::metrics::get().title).strong().color(rgb(t.text))).truncate().selectable(false));
            });
        });
    }));
    ui.painter().hline(rows.x_range(), rows.top(), egui::Stroke::new(1., rgb(t.border)));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rows), |ui| crate::dir::scope(ui, |ui| {
        ui.set_clip_rect(rows.intersect(ui.clip_rect()));
        if pins.is_empty() {
            let (c, text) = (rows.center(), i18n::t("No pinned messages"));
            crate::icons::paint(ui.painter(), c - Vec2::new(0., 18.), Icon::PushPin, false, 28., rgb(t.secondary));
            let g = one_line(ui, text, 14., rgb(t.secondary), (rows.width() - 2. * PAD).max(20.));
            ui.painter().galley(pos2(c.x - g.size().x / 2., c.y + 6.), g, rgb(t.secondary));
            ui.allocate_rect(rows, Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
            return;
        }
        let out = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            for (i, pin) in pins.iter().enumerate() {
                if let Some(a) = row(ui, i, pin, can_unpin, t) {
                    action = Some(a);
                }
            }
        });
        crate::touch_list::after(ui.ctx(), &out);
    }));
    action
}

/// One pin: who and when on the first line, what on the second; a tap goes to the message.
fn row(ui: &mut egui::Ui, i: usize, pin: &Pin, can_unpin: bool, t: &DesignTokens) -> Option<ListAction> {
    let (m, side) = (crate::metrics::get(), crate::metrics::button());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), crate::rows::ROW.max(side)), Sense::hover());
    let resp = crate::metrics::clickable(ui.interact(rect, egui::Id::unique(("pinned-row", &pin.key)), Sense::click()));
    if crate::touch_list::pressed(ui, &resp) {
        ui.painter().rect_filled(rect, 0., rgb(t.input));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 0., ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
    let said = words(pin);
    // Worked out for LTR; `flip`/`flip_pos`/`place` put each piece on its side.
    let c = crate::dir::flip_pos(rect, pos2(rect.left() + PAD + AVATAR / 2., rect.center().y));
    crate::avatar::paint(ui, c, AVATAR, rgb(pin.color), &pin.avatar, &pin.initials, 15., rgb(t.avatar_text));
    let left = rect.left() + PAD + AVATAR + PAD;
    let button = Rect::from_center_size(pos2(rect.right() - 4. - side / 2., rect.center().y), Vec2::splat(side));
    let right = if can_unpin { button.left() - 4. } else { rect.right() - PAD };
    let time = ui.painter().layout_no_wrap(pin.time.clone(), egui::FontId::proportional(m.secondary), rgb(t.secondary));
    let name = one_line(ui, &pin.sender, m.body + 1., rgb(t.text), (right - left - time.size().x - 8.).max(20.));
    let lead = match pin.kind {
        Kind::Image(Some(_)) => MINI + 6.,
        Kind::File => m.body + 4.,
        _ => 0.,
    };
    let text = one_line(ui, said, m.body, rgb(t.secondary), (right - left - lead).max(20.));
    let top = rect.center().y - (name.size().y + 2. + text.size().y) / 2.;
    let line = top + name.size().y + 2.;
    ui.painter().galley(crate::dir::place(rect, pos2(right - time.size().x, top + name.size().y - time.size().y - 1.), time.size().x), time, rgb(t.secondary));
    ui.painter().galley(crate::dir::place(rect, pos2(left, top), name.size().x), name, rgb(t.text));
    match pin.kind {
        Kind::Image(Some(picture)) => {
            let r = Rect::from_min_size(pos2(left, line + (text.size().y - MINI) / 2.), Vec2::splat(MINI));
            egui::Image::from_texture((picture, r.size())).corner_radius(3).paint_at(ui, crate::dir::flip(rect, r));
        }
        Kind::File => crate::icons::paint(ui.painter(), crate::dir::flip_pos(rect, pos2(left + m.body / 2., line + text.size().y / 2.)), Icon::Paperclip, false, m.body, rgb(t.secondary)),
        _ => {}
    }
    ui.painter().galley(crate::dir::place(rect, pos2(left + lead, line), text.size().x), text, rgb(t.secondary));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}, {}: {said}", pin.sender, pin.time)));
    // Each button says which message it unpins.
    let unpin = can_unpin && crate::icons::button_at(ui, crate::dir::flip(rect, button), egui::Id::unique(("pinned-unpin", &pin.key)), Icon::PushPinSlash, false, m.icon, &format!("{}: {said}", i18n::t_ctx("message", "Unpin")), Some(rgb(t.secondary)), true, 1.).clicked();
    if unpin { Some(ListAction::Unpin(i)) } else if crate::touch_list::tapped(&resp) { Some(ListAction::Open(i)) } else { None }
}

/// The pins of the open room as the bar and the list draw them. The SDK cache gives sender id and text; name and photo come from
/// the messages already on screen when that sender wrote one (else the user id's name part, with initials).
fn pins(s: &crate::session::Session) -> Vec<Pin> {
    let known: Vec<&matrix_engine::history::HistorySender> = s.messages.as_ref().map_or(&[][..], |m| m.events()).iter().filter_map(|e| e.sender.as_ref()).collect();
    pins_of(&s.pins, &known, &s.avatars)
}

fn pins_of(list: &matrix_domain::pinned::PinnedList, known: &[&matrix_engine::history::HistorySender], avatars: &crate::avatar::Avatars) -> Vec<Pin> {
    list.entries().iter().map(|e| {
        let who = known.iter().find(|h| h.id == e.sender);
        let sender = who.and_then(|h| h.name.clone()).unwrap_or_else(|| e.sender.trim_start_matches('@').split(':').next().unwrap_or_default().to_owned());
        Pin {
            key: e.event_id.clone(),
            initials: sender.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default(),
            sender,
            color: matrix_desktop::AVATAR_FALLBACK,
            avatar: crate::avatar::lookup(avatars, who.and_then(|h| h.avatar.as_deref())),
            text: e.text.clone(),
            kind: match e.kind {
                matrix_domain::pinned::PinKind::Text => Kind::Text,
                matrix_domain::pinned::PinKind::Image => Kind::Image(None),
                matrix_domain::pinned::PinKind::File => Kind::File,
                matrix_domain::pinned::PinKind::Deleted => Kind::Deleted,
            },
            time: matrix_desktop::time_fmt::day_or_time(e.ts),
        }
    }).collect()
}

/// The bar under the room header of the open room (call right after the header). A tap goes to the pin on show and moves on to the next.
pub fn show_bar(ui: &mut egui::Ui, s: &mut crate::session::Session, t: &DesignTokens) {
    let shown = s.pins.position().map_or(0, |(n, _)| n - 1);
    match bar(ui, &pins(s), shown, t) {
        Some(BarAction::Next) => {
            if let Some(id) = s.pins.current_event().map(str::to_owned) { s.jump_to(&id); }
            s.pins.advance();
        }
        Some(BarAction::OpenList) => s.pins_open = true,
        None => {}
    }
}

/// The list of pins, when open.
pub fn show_list(ctx: &egui::Context, s: &mut crate::session::Session, t: &DesignTokens) {
    if !s.pins_open { return; }
    let list = pins(s);
    match self::list(ctx, &list, s.pins_may, t) {
        Some(ListAction::Close) => s.pins_open = false,
        Some(ListAction::Open(i)) => {
            s.pins_open = false;
            s.pins.select(&list[i].key);
            s.jump_to(&list[i].key);
        }
        Some(ListAction::Unpin(i)) => s.set_pin(matrix_domain::EventId::new(list[i].key.clone()), false),
        None => {}
    }
}

/// Debug builds, GNOBBI_EGUI_VIEW=pinned[-one|-long|-image|-file|-none|-list|-list-long|-list-reader|-list-empty|-menu|-menu-unpin]:
/// a made-up room with its bar (and the list or the message menu over it), for screenshots without an account. The bar and the list answer taps.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    struct Demo {
        pins: Vec<Pin>,
        current: usize,
        open: bool,
        _picture: egui::TextureHandle,
    }
    thread_local!(static DEMO: std::cell::RefCell<Option<Demo>> = const { std::cell::RefCell::new(None) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("pinned") else { return };
    let state = state.trim_start_matches('-');
    DEMO.with_borrow_mut(|d| {
        let d = d.get_or_insert_with(|| {
            let picture = ctx.load_texture("pinned-demo", egui::ColorImage::from_rgb([2, 2], &[0x6a, 0x9f, 0xc8, 0xd9, 0xc0, 0x7a, 0x3f, 0x7a, 0x55, 0x2c, 0x4d, 0x3a]), egui::TextureOptions::LINEAR);
            let (pins, current) = fixture(state, Some(picture.id()));
            Demo { pins, current, open: state.starts_with("list"), _picture: picture }
        });
        let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
        egui::Area::new(egui::Id::unique("pinned-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
            egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
            ui.allocate_rect(all, Sense::hover());
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
            egui::Panel::top("pinned-demo-header").exact_size(t.header).show_separator_line(false).frame(egui::Frame::NONE.fill(crate::list_fill(t))).show(&mut ui, |ui| {
                let r = ui.max_rect();
                crate::avatar::paint(ui, pos2(r.left() + 32., r.center().y), 32., rgb(0x4a7fb5), &Avatar::Missing, "F", 13., rgb(t.avatar_text));
                ui.painter().text(pos2(r.left() + 60., r.center().y), egui::Align2::LEFT_CENTER, "Famiglia", egui::FontId::proportional(14.), rgb(t.text));
            });
            match bar(&mut ui, &d.pins, d.current, t) {
                Some(BarAction::Next) => d.current = (d.current + 1) % d.pins.len(),
                Some(BarAction::OpenList) => d.open = true,
                None => {}
            }
        });
        if let Some(pinned) = state.strip_prefix("menu") {
            let all = matrix_engine::operations::MessagePermissions { reply: true, edit: true, redact: true, react: true, forward: true };
            let items: Vec<_> = crate::touch_menu::actions(all, true, false, false, Some(pinned == "-unpin")).into_iter().map(|a| (a, false)).collect();
            let h = if crate::mobile::touch() { crate::touch_menu::ROW } else { crate::touch_menu::row_height() };
            egui::Area::new(egui::Id::unique("pinned-demo-menu")).order(egui::Order::Foreground).fixed_pos(safe.min + Vec2::new(40., t.header + BAR + 60.)).show(ctx, |ui| {
                egui::Frame::menu(ui.style()).fill(rgb(t.surface)).show(ui, |ui| {
                    ui.set_width(crate::touch_menu::width(ui, &items));
                    crate::touch_menu::body(ui, &items, &[], &Default::default(), h, t);
                });
            });
        }
        if d.open {
            match list(ctx, &d.pins, state != "list-reader", t) {
                Some(ListAction::Close) => d.open = false,
                Some(ListAction::Open(i)) => (d.current, d.open) = (i, false),
                Some(ListAction::Unpin(i)) => {
                    d.pins.remove(i);
                    d.current = 0;
                }
                None => {}
            }
        }
    });
}

/// Made-up pins and the one on show.
#[cfg(any(debug_assertions, test))]
fn fixture(state: &str, picture: Option<egui::TextureId>) -> (Vec<Pin>, usize) {
    let long = state.ends_with("long");
    let pin = |key: &str, sender: &str, color: u32, text: &str, kind: Kind, time: &str| Pin { key: key.to_owned(), sender: sender.to_owned(), initials: sender.chars().take(1).collect(), color, avatar: Avatar::Missing, text: text.to_owned(), kind, time: time.to_owned() };
    let mut pins = vec![
        pin("$a", if long { "Maria Antonietta Degli Esposti Castiglioni" } else { "Anna Rossi" }, 0x53936b, if long { "Domenica pranzo dalla nonna alle 12:30: portate il dolce, il vino lo prende lo zio Paolo, e ricordatevi le sedie pieghevoli che siamo in quattordici" } else { "Domenica pranzo dalla nonna alle 12:30" }, Kind::Text, "10:42"),
        pin("$b", "Luca Bianchi", 0x4a7fb5, "", Kind::Image(picture), "ieri"),
        pin("$c", "Mamma", 0xb5654a, "Bolletta_luce_novembre.pdf", Kind::File, "lun"),
        pin("$d", "Giulia", 0x8a5fb0, "Il codice del cancello è cambiato", Kind::Text, "12/11"),
    ];
    match state {
        "one" => pins.truncate(1),
        "none" | "list-empty" => pins.clear(),
        _ => {}
    }
    (pins, match state { "image" => 1, "file" => 2, _ => 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A few frames of `draw`, the last ones with `events`.
    fn run(ctx: &egui::Context, screen: Vec2, events: Vec<Vec<egui::Event>>, mut draw: impl FnMut(&mut egui::Ui)) {
        for frame in std::iter::repeat_n(Vec::new(), 3).chain(events) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, screen)), events: frame, ..Default::default() };
            let mut out = ctx.run_ui(input, &mut draw);
            out.textures_delta.clear();
        }
    }

    fn tap(at: egui::Pos2, button: egui::PointerButton) -> Vec<Vec<egui::Event>> {
        let press = |pressed| egui::Event::PointerButton { pos: at, button, pressed, modifiers: Default::default() };
        vec![vec![egui::Event::PointerMoved(at)], vec![press(true)], vec![press(false)], vec![]]
    }

    fn context() -> egui::Context {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx
    }

    #[test]
    fn the_marker_has_a_piece_per_pin_up_to_four_and_a_picture_or_file_without_text_is_named() {
        assert_eq!([mark(0, 1), mark(1, 3), mark(3, 4), mark(0, 9), mark(4, 9), mark(8, 9), mark(7, 3)], [(1, 0), (3, 1), (4, 3), (4, 0), (4, 1), (4, 3), (3, 2)]);
        let (pins, _) = fixture("", None);
        assert_eq!([words(&pins[0]), words(&pins[1]), words(&pins[2])], ["Domenica pranzo dalla nonna alle 12:30", "Photo", "Bolletta_luce_novembre.pdf"]);
    }

    #[test]
    fn the_bar_is_not_there_without_pins_and_tap_icon_and_right_click_do_their_own_thing() {
        let rect = |ctx: &egui::Context, id: &str| ctx.read_response(egui::Id::unique(id)).map(|r| r.rect);
        let ctx = context();
        let mut drawn = Some(BarAction::Next);
        run(&ctx, Vec2::new(436., 860.), vec![], |ui| drawn = bar(ui, &[], 0, &matrix_desktop::DARK));
        assert!(drawn.is_none() && rect(&ctx, BAR_ID).is_none());

        crate::mobile::FORCE_TOUCH.set(true);
        // A phone at a large system text size is ~262 pt wide; 436 and 1280 are the two reference widths.
        for screen in [Vec2::new(262., 520.), Vec2::new(436., 860.), Vec2::new(1280., 800.)] {
            for state in ["", "one", "long", "image", "file"] {
                let ctx = context();
                let (pins, current) = fixture(state, Some(egui::TextureId::default()));
                let act = |events| {
                    let mut action = None;
                    run(&ctx, screen, events, |ui| action = action.or(bar(ui, &pins, current, &matrix_desktop::DARK)));
                    action
                };
                assert_eq!(act(vec![]), None);
                let (whole, open) = (rect(&ctx, BAR_ID).unwrap(), rect(&ctx, OPEN_ID).unwrap());
                assert!(whole.width() == screen.x && whole.contains_rect(open) && open.width() >= crate::metrics::button() && whole.height() >= crate::metrics::button(), "{screen:?} {state}: {whole:?} {open:?}");
                let text = whole.left_center() + Vec2::new(80., 0.);
                assert_eq!(act(tap(text, egui::PointerButton::Primary)), Some(BarAction::Next), "{screen:?} {state}");
                assert_eq!(act(tap(open.center(), egui::PointerButton::Primary)), Some(BarAction::OpenList), "{screen:?} {state}");
                assert_eq!(act(tap(text, egui::PointerButton::Secondary)), Some(BarAction::OpenList), "{screen:?} {state}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    // The whole way of the bar, as the app runs it: `follow` (the engine task of the open room) answers, the answer goes into the
    // session's `PinnedList`, `pins_of` turns it into rows and `bar` draws them. The sync service is not up (its slot stays empty) and the
    // room has no state from the SDK yet: the server's own list must still reach the bar.
    #[test]
    fn the_bar_shows_the_pins_the_server_has_before_the_sync_service_is_up() {
        use matrix_engine::{operations::OperationResult, sdk::{Client, RoomState, SessionMeta, SessionTokens, authentication::matrix::MatrixSession, ruma::{owned_device_id, owned_room_id, owned_user_id}}};
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || for mut socket in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let n = socket.read(&mut buf).unwrap_or(0);
            let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or_default().to_owned();
            let body = if line.contains("/versions") {
                r#"{"versions":["v1.11"]}"#.to_owned()
            } else if line.contains("/sync") {
                r#"{"next_batch":"s1","rooms":{"join":{"!r:fake.test":{"state":{"events":[]},"timeline":{"events":[]}}}}}"#.to_owned()
            } else if line.contains("/state/m.room.pinned_events") {
                r#"{"pinned":["$p:fake.test"]}"#.to_owned()
            } else if line.contains("/event/") {
                r#"{"type":"m.room.message","event_id":"$p:fake.test","room_id":"!r:fake.test","sender":"@anna:fake.test","origin_server_ts":1700000000000,"content":{"msgtype":"m.text","body":"Domenica pranzo dalla nonna"}}"#.to_owned()
            } else {
                r#"{"errcode":"M_NOT_FOUND","error":"not here"}"#.to_owned()
            };
            let status = if body.contains("errcode") { "404 Not Found" } else { "200 OK" };
            let _ = write!(socket, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        });
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let entries = rt.block_on(async {
            let client = Client::builder().homeserver_url(&url).build().await.unwrap();
            let session = MatrixSession { meta: SessionMeta { user_id: owned_user_id!("@bob:fake.test"), device_id: owned_device_id!("BOBDEVICE") }, tokens: SessionTokens { access_token: "t".into(), refresh_token: None } };
            client.matrix_auth().restore_session(session, Default::default()).await.unwrap();
            client.sync_once(matrix_engine::sdk::config::SyncSettings::default()).await.unwrap();
            assert!(client.get_room(&owned_room_id!("!r:fake.test")).is_some_and(|r| r.state() == RoomState::Joined));
            let scope = matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:fake.test") };
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let (_service, slot) = tokio::sync::watch::channel(None);
            let _following = matrix_engine::pinned::follow(client, matrix_domain::AccountId::new(1), scope, tx, slot);
            match tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv()).await {
                Ok(Some(OperationResult::Pinned { entries, .. })) => entries,
                other => panic!("no pins reached the session: {:?}", other.map(|r| r.is_some())),
            }
        });
        let mut list = matrix_domain::pinned::PinnedList::default();
        list.set(entries);
        let pins = pins_of(&list, &[], &Default::default());
        assert_eq!(pins.len(), 1);
        let ctx = context();
        let mut drawn = None;
        run(&ctx, Vec2::new(1280., 800.), vec![], |ui| drawn = bar(ui, &pins, 0, &matrix_desktop::DARK));
        assert!(ctx.read_response(egui::Id::unique(BAR_ID)).is_some(), "the bar is on screen");
        assert_eq!(words(&pins[0]), "Domenica pranzo dalla nonna");
    }

    #[test]
    fn a_row_opens_its_message_its_button_unpins_it_and_a_reader_gets_no_button() {
        let rect = |ctx: &egui::Context, id: &str| ctx.read_response(egui::Id::unique((id, &"$a".to_owned()))).map(|r| r.rect);
        crate::mobile::FORCE_TOUCH.set(true);
        for screen in [Vec2::new(262., 520.), Vec2::new(436., 860.), Vec2::new(1280., 800.), Vec2::new(1280., 360.)] {
            for state in ["", "long"] {
                let ctx = context();
                let (pins, _) = fixture(state, Some(egui::TextureId::default()));
                let act = |can_unpin, events| {
                    let mut action = None;
                    run(&ctx, screen, events, |ui| action = action.or(list(ui.ctx(), &pins, can_unpin, &matrix_desktop::DARK)));
                    action
                };
                assert_eq!(act(true, vec![]), None);
                let (row, unpin) = (rect(&ctx, "pinned-row").unwrap(), rect(&ctx, "pinned-unpin").unwrap());
                assert!(Rect::from_min_size(egui::Pos2::ZERO, screen).contains_rect(row) && row.contains_rect(unpin), "{screen:?} {state}: {row:?} {unpin:?}");
                assert!(row.height() >= crate::metrics::button() && unpin.width() >= crate::metrics::button(), "touch targets");
                assert_eq!(act(true, tap(row.left_center() + Vec2::new(90., 0.), egui::PointerButton::Primary)), Some(ListAction::Open(0)), "{screen:?} {state}");
                assert_eq!(act(true, tap(unpin.center(), egui::PointerButton::Primary)), Some(ListAction::Unpin(0)), "{screen:?} {state}");
                // Without the right to pin the same spot is part of the row.
                assert_eq!(act(false, tap(unpin.center(), egui::PointerButton::Primary)), Some(ListAction::Open(0)), "{screen:?} {state}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }
}
