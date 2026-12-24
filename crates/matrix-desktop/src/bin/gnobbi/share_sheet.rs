//! «Share to…»: the screen an incoming share opens on (Android SEND / SEND_MULTIPLE): search, the chats of every account, what is
//! being shared, a caption, Send and Cancel. Only the look: the caller fills `Sheet` (rows already filtered by `query`), draws it
//! with `show` and acts on the returned `Action`. Nothing here searches, reads an intent or sends.
use crate::avatar::Avatar;
use crate::icons::Icon;
use crate::list::{one_line, rgb};
use eframe::egui::{self, Rect, Sense, Vec2};
use matrix_desktop::{DesignTokens, i18n};

const PAD: f32 = 12.;
const AVATAR: f32 = 40.;
const THUMB: f32 = 44.;
const CHECK: f32 = 22.;

/// The account a chat belongs to, drawn over its avatar when more than one account is signed in.
pub struct Account {
    pub avatar: Avatar,
    pub initial: String,
    pub name: String,
}

pub struct Target {
    /// Stable across searches (account + room): what `Sheet::selected` holds.
    pub key: String,
    pub name: String,
    pub initials: String,
    pub color: u32,
    pub avatar: Avatar,
    pub account: Option<Account>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Text,
    Link,
    Image,
    Video,
    File,
}

pub struct Item {
    pub kind: Kind,
    pub thumb: Option<egui::TextureHandle>,
    /// The text itself, the address or the file name.
    pub title: String,
    /// Size, duration, site: data only, may be empty.
    pub detail: String,
}

#[derive(Clone, PartialEq)]
pub enum Phase {
    Pick,
    /// Share of the upload done, 0..1.
    Sending(f32),
    /// One line: what happened.
    Failed(String),
}

pub struct Sheet {
    pub query: String,
    pub caption: String,
    pub targets: Vec<Target>,
    pub selected: Vec<String>,
    /// More than one chat can be ticked; false: a tap moves the tick.
    pub multi: bool,
    pub items: Vec<Item>,
    pub phase: Phase,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Cancel,
    /// Also the retry after a failure.
    Send,
}

/// A tap on a row: ticks or unticks it; without `multi` the tick moves.
fn toggle(selected: &mut Vec<String>, key: &str, multi: bool) {
    let was = selected.iter().any(|k| k == key);
    if !multi {
        selected.clear();
    }
    selected.retain(|k| k != key);
    if !was {
        selected.push(key.to_owned());
    }
}

/// The whole screen, over everything, inside the safe area (so above the keyboard).
pub fn show(ctx: &egui::Context, s: &mut Sheet, t: &DesignTokens) -> Option<Action> {
    let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
    let fill = crate::list_fill(t);
    let mut action = None;
    egui::Area::new(egui::Id::unique("share-sheet")).order(egui::Order::Foreground).fixed_pos(all.min).show(ctx, |ui| {
        // The bands outside the safe area too: the area's own painter is clipped to it.
        egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., fill);
        ui.allocate_rect(all, Sense::click()); // nothing under the sheet gets the taps
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
        ui.set_clip_rect(safe);
        let busy = matches!(s.phase, Phase::Sending(_));
        let side = crate::metrics::button();
        // A short screen (large text, keyboard up) keeps the list: the preview goes first.
        let compact = safe.height() < 3. * side + 2. * crate::rows::ROW + THUMB + 60.;
        egui::Panel::top("share-head").show_separator_line(false).frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(PAD as i8, 6))).show(&mut ui, |ui| crate::dir::scope(ui, |ui| {
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), side), crate::dir::row_rev(egui::Align::Center), |ui| {
                if ui.add_enabled(!busy, egui::Button::new(i18n::t("Cancel")).min_size(Vec2::new(side, side))).clicked() {
                    action = Some(Action::Cancel);
                }
                ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(i18n::t("Share to…")).size(crate::metrics::get().title).strong().color(rgb(t.text))).truncate().selectable(false));
                });
            });
            ui.add_space(4.);
            ui.add_enabled_ui(!busy, |ui| crate::metrics::search(ui, [ui.available_width(), side], &mut s.query, i18n::t("Search")));
        }));
        egui::Panel::bottom("share-foot").show_separator_line(false).frame(egui::Frame::NONE.fill(rgb(t.surface)).inner_margin(egui::Margin::symmetric(PAD as i8, 8))).show(&mut ui, |ui| crate::dir::scope(ui, |ui| {
            let edge = ui.max_rect().expand2(Vec2::new(PAD, 8.));
            ui.painter().hline(edge.x_range(), edge.top(), egui::Stroke::new(1., rgb(t.border)));
            ui.spacing_mut().item_spacing.y = 8.;
            match &s.phase {
                Phase::Sending(done) => progress(ui, *done, t),
                Phase::Failed(line) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().interact_size.y = 0.; // a text line, not a button row
                        ui.label(crate::icons::rich(Icon::WarningCircle, false, crate::metrics::get().icon).color(rgb(t.error)));
                        ui.colored_label(rgb(t.error), line);
                    });
                }
                Phase::Pick => {}
            }
            if !compact && !busy {
                preview(ui, &s.items, t);
            }
            if footer(ui, s, side, t) {
                action = Some(Action::Send);
            }
        }));
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(&mut ui, |ui| crate::dir::scope(ui, |ui| {
            ui.add_enabled_ui(Phase::Pick == s.phase, |ui| targets(ui, s, t));
        }));
    });
    action
}

/// The chats, or the one label of an empty list.
fn targets(ui: &mut egui::Ui, s: &mut Sheet, t: &DesignTokens) {
    if s.targets.is_empty() {
        let (icon, text) = if s.query.trim().is_empty() { (Icon::ChatCircleDots, i18n::t("No chats")) } else { (Icon::MagnifyingGlass, i18n::t("No results")) };
        let area = ui.available_rect_before_wrap();
        let c = area.center();
        crate::icons::paint(ui.painter(), c - Vec2::new(0., 18.), icon, false, 28., rgb(t.secondary));
        let g = one_line(ui, text, 14., rgb(t.secondary), (area.width() - 2. * PAD).max(20.));
        ui.painter().galley(egui::pos2(c.x - g.size().x / 2., c.y + 6.), g, rgb(t.secondary));
        ui.allocate_rect(area, Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
        return;
    }
    let row_h = crate::rows::ROW.max(crate::metrics::button());
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.;
        for target in &s.targets {
            let on = s.selected.contains(&target.key);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::hover());
            let resp = crate::metrics::clickable(ui.interact(rect, egui::Id::unique(("share-row", &target.key)), Sense::click()));
            let row_fill = if on { rgb(t.selected) } else if resp.hovered() { rgb(t.input) } else { crate::list_fill(t) };
            if on || resp.hovered() {
                ui.painter().rect_filled(rect, 0., row_fill);
            }
            if resp.has_focus() {
                ui.painter().rect_stroke(rect, 0., ui.visuals().selection.stroke, egui::StrokeKind::Inside);
            }
            // Worked out for LTR; `flip`/`place` put each piece on its side.
            let flip = |p: egui::Pos2| crate::dir::flip_pos(rect, p);
            let c = flip(egui::pos2(rect.left() + PAD + AVATAR / 2., rect.center().y));
            crate::avatar::paint(ui, c, AVATAR, rgb(target.color), &target.avatar, &target.initials, 15., rgb(t.avatar_text));
            if let Some(a) = &target.account {
                // A ring in the row colour keeps the small picture apart from the chat's, as in the merged room list.
                let o = flip(egui::pos2(rect.left() + PAD + AVATAR / 2. + 14., rect.center().y + 14.));
                ui.painter().circle_filled(o, 10., row_fill);
                crate::avatar::paint(ui, o, 17., rgb(crate::AVATAR), &a.avatar, &a.initial, 9., rgb(t.on_accent));
            }
            let text_left = rect.left() + PAD + AVATAR + PAD;
            let tick = on || s.multi;
            let text_right = rect.right() - PAD - if tick { CHECK + PAD } else { 0. };
            let name = one_line(ui, &target.name, 15., rgb(t.text), (text_right - text_left).max(20.));
            ui.painter().galley(crate::dir::place(rect, egui::pos2(text_left, rect.center().y - name.size().y / 2.), name.size().x), name, rgb(t.text));
            if tick {
                let k = flip(egui::pos2(rect.right() - PAD - CHECK / 2., rect.center().y));
                if on {
                    ui.painter().circle_filled(k, CHECK / 2., rgb(t.accent));
                    crate::icons::paint(ui.painter(), k, Icon::Check, false, 14., rgb(t.on_accent));
                } else {
                    ui.painter().circle_stroke(k, CHECK / 2. - 1., egui::Stroke::new(1.5, rgb(t.secondary).gamma_multiply(0.6)));
                }
            }
            let spoken = target.account.as_ref().map_or_else(|| target.name.clone(), |a| format!("{}, {}", target.name, a.name));
            resp.widget_info(|| egui::WidgetInfo::selected(if s.multi { egui::Role::CheckBox } else { egui::Role::RadioButton }, true, on, &spoken));
            if resp.clicked() {
                toggle(&mut s.selected, &target.key, s.multi);
            }
        }
    });
}

/// What is being shared, on one row: picture or type tile, title, detail. Several items: the first one's picture and their number.
fn preview(ui: &mut egui::Ui, items: &[Item], t: &DesignTokens) {
    let Some(first) = items.first() else { return };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), THUMB), Sense::hover());
    let many = items.len() > 1;
    let count = i18n::plural(items.len() as u64, "{n} item", "{n} items");
    let (title, detail) = if many { (count.as_str(), "") } else { (first.title.as_str(), first.detail.as_str()) };
    let tile = crate::dir::flip(rect, Rect::from_min_size(rect.min, Vec2::splat(THUMB)));
    if many {
        // A second sheet behind the first.
        ui.painter().rect_filled(tile.translate(Vec2::new(if crate::dir::rtl() { -5. } else { 5. }, 0.)).shrink2(Vec2::new(0., 4.)), 8., rgb(t.border));
    }
    match &first.thumb {
        Some(tex) => {
            egui::Image::new(tex).fit_to_exact_size(tile.size()).corner_radius(8).paint_at(ui, tile);
            if first.kind == Kind::Video {
                ui.painter().circle_filled(tile.center(), 12., egui::Color32::from_black_alpha(140));
                crate::icons::paint(ui.painter(), tile.center(), Icon::Play, true, 12., egui::Color32::WHITE);
            }
        }
        None => {
            let icon = match first.kind { Kind::Text => Icon::ChatCircleDots, Kind::Link => Icon::Globe, Kind::Video => Icon::Play, Kind::Image | Kind::File => Icon::Paperclip };
            ui.painter().rect_filled(tile, 8., rgb(t.input));
            crate::icons::paint(ui.painter(), tile.center(), icon, false, 22., rgb(t.secondary));
        }
    }
    let left = rect.left() + THUMB + PAD + if many { 5. } else { 0. };
    let width = (rect.right() - left).max(20.);
    let name = one_line(ui, title, 14., rgb(t.text), width);
    if detail.is_empty() {
        ui.painter().galley(crate::dir::place(rect, egui::pos2(left, rect.center().y - name.size().y / 2.), name.size().x), name, rgb(t.text));
    } else {
        let more = one_line(ui, detail, 12., rgb(t.secondary), width);
        let top = rect.center().y - (name.size().y + 2. + more.size().y) / 2.;
        let below = top + name.size().y + 2.;
        ui.painter().galley(crate::dir::place(rect, egui::pos2(left, top), name.size().x), name, rgb(t.text));
        ui.painter().galley(crate::dir::place(rect, egui::pos2(left, below), more.size().x), more, rgb(t.secondary));
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, if detail.is_empty() { title.to_owned() } else { format!("{title}, {detail}") }));
}

/// «Sending…», the percentage and a bar.
fn progress(ui: &mut egui::Ui, done: f32, t: &DesignTokens) {
    let done = done.clamp(0., 1.);
    let percent = format!("{}%", (done * 100.).round() as u32);
    let text = i18n::t("Sending…");
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), THUMB), Sense::hover());
    let number = ui.painter().layout_no_wrap(percent.clone(), egui::FontId::proportional(14.), rgb(t.secondary));
    let label = one_line(ui, text, 14., rgb(t.text), (rect.width() - number.size().x - PAD).max(20.));
    ui.painter().galley(crate::dir::place(rect, egui::pos2(rect.left(), rect.top() + 4.), label.size().x), label, rgb(t.text));
    ui.painter().galley(crate::dir::place(rect, egui::pos2(rect.right() - number.size().x, rect.top() + 4.), number.size().x), number, rgb(t.secondary));
    let track = Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - 10.), egui::pos2(rect.right(), rect.bottom() - 4.));
    ui.painter().rect_filled(track, 3., rgb(t.input));
    let mut bar = track;
    bar.set_width(track.width() * done);
    ui.painter().rect_filled(crate::dir::flip(track, bar), 3., rgb(t.accent));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, format!("{text} {percent}")));
}

/// The caption field and the round Send button (a ring while sending, «Retry» after a failure). True when Send was pressed.
fn footer(ui: &mut egui::Ui, s: &mut Sheet, side: f32, t: &DesignTokens) -> bool {
    let busy = matches!(s.phase, Phase::Sending(_));
    let editable = Phase::Pick == s.phase; // a retry sends the original jobs: neither the ticks nor the caption can change after a failure
    let line = ui.text_style_height(&egui::TextStyle::Body);
    let mut pressed = false;
    // The row is measured first: one text line is as tall as the button, the field grows up to four, the button stays at the bottom.
    let field_w = (ui.available_width() - side - 8.).max(20.);
    let rows = ui.painter().layout(s.caption.clone(), egui::TextStyle::Body.resolve(ui.style()), rgb(t.text), field_w - 20.).rows.len().clamp(1, 4);
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), side + (rows - 1) as f32 * line), Sense::hover());
    let rect = crate::dir::flip(row, Rect::from_min_size(egui::pos2(row.right() - side, row.bottom() - side), Vec2::splat(side)));
    let field = crate::dir::flip(row, Rect::from_min_size(row.min, Vec2::new(field_w, row.height())));
    let c = rect.center();
    if busy {
        crate::loading::ring(ui, c, side / 2. - 12., 1., crate::loading::motion(ui), t);
        if !crate::mobile::reduce_motion() {
            ui.ctx().request_repaint();
        }
    } else {
        let ready = !s.selected.is_empty();
        let (icon, label) = if matches!(s.phase, Phase::Failed(_)) { (Icon::ArrowClockwise, i18n::t("Retry")) } else { (Icon::PaperPlaneRight, i18n::t("Send")) };
        let resp = crate::metrics::clickable(ui.interact(rect, egui::Id::unique("share-send"), if ready { Sense::click() } else { Sense::hover() }));
        let r = side / 2. - 2.;
        ui.painter().circle_filled(c, r, rgb(if ready { t.accent } else { t.disabled }));
        if resp.has_focus() {
            ui.painter().circle_stroke(c, r + 1., ui.visuals().selection.stroke);
        }
        crate::icons::paint(ui.painter(), c, icon, true, crate::metrics::get().icon + 2., rgb(if ready { t.on_accent } else { t.secondary }));
        if s.selected.len() > 1 {
            // How many chats get it: the ticked rows may be scrolled or searched away.
            let at = crate::dir::flip_pos(rect, egui::pos2(rect.right() - 8., rect.top() + 8.));
            let n = ui.painter().layout_no_wrap(s.selected.len().to_string(), egui::FontId::proportional(11.), rgb(t.accent));
            let w = (n.size().x + 8.).max(18.);
            ui.painter().rect(Rect::from_center_size(at, Vec2::new(w, 18.)), 9., rgb(t.surface), egui::Stroke::new(1.5, rgb(t.accent)), egui::StrokeKind::Inside);
            ui.painter().galley(at - n.size() / 2., n, rgb(t.accent));
        }
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ready, label));
        pressed = resp.clicked();
    }
    ui.scope_builder(egui::UiBuilder::new().max_rect(field), |ui| ui.add_enabled_ui(editable, |ui| {
        egui::ScrollArea::vertical().id_salt("share-caption-scroll").max_height(field.height()).show(ui, |ui| {
            ui.add(egui::TextEdit::multiline(&mut s.caption).id(egui::Id::unique("share-caption")).ime_purpose(egui::IMEPurpose::Message).desired_rows(1).desired_width(field.width())
                .hint_text(i18n::t("Caption")).align(crate::dir::align(egui::Align2::LEFT_TOP)).margin(egui::Margin::symmetric(10, ((side - line) / 2.) as i8)));
        });
    }));
    pressed
}

/// Debug builds, GNOBBI_EGUI_VIEW=share-sheet[-selected|-single|-text|-link|-video|-file|-many|-one-account|-long|-no-results|-empty|-sending|-error]:
/// the screen alone with made-up chats, for screenshots without an account.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    thread_local!(static DEMO: std::cell::RefCell<Option<Sheet>> = const { std::cell::RefCell::new(None) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("share-sheet") else { return };
    DEMO.with_borrow_mut(|d| {
        show(ctx, d.get_or_insert_with(|| fixture(ctx, state.trim_start_matches('-'))), t);
    });
}

#[cfg(any(debug_assertions, test))]
fn fixture(ctx: &egui::Context, state: &str) -> Sheet {
    let pixels: Vec<u8> = (0..96 * 96).flat_map(|i| [60 + (i % 96) as u8, 150 - (i / 96) as u8, 190, 255]).collect();
    let picture = ctx.load_texture("share-demo", egui::ColorImage::from_rgba_unmultiplied([96, 96], &pixels), Default::default());
    let item = |kind, thumb, title: &str, detail: &str| Item { kind, thumb, title: title.to_owned(), detail: detail.to_owned() };
    let items = match state {
        "text" => vec![item(Kind::Text, None, "Ci vediamo domani alle 18 davanti alla stazione, porto io le chiavi", "")],
        "link" => vec![item(Kind::Link, None, "Orari dei treni regionali", "trenitalia.com")],
        "video" => vec![item(Kind::Video, Some(picture), "VID_20261124_101502.mp4", "0:42 · 18,3 MB")],
        "file" => vec![item(Kind::File, None, "Verbale assemblea condominio novembre 2026.pdf", "412 kB")],
        "many" => vec![item(Kind::Image, Some(picture), "IMG_2041.jpg", "2,4 MB"), item(Kind::Image, None, "IMG_2042.jpg", "2,1 MB"), item(Kind::File, None, "note.txt", "1 kB")],
        _ => vec![item(Kind::Image, Some(picture), "IMG_20261124_093011.jpg", "2,4 MB")],
    };
    let names: &[&str] = if state == "long" {
        &["Associazione Amici della Montagna di Bassano del Grappa – Direttivo", "Maria Antonietta Degli Esposti Castiglioni", "Condominio via Garibaldi 12 scala B"]
    } else {
        &["Anna Rossi", "Famiglia", "Luca Bianchi", "Condominio via Garibaldi", "Giulia", "Lavoro", "Paolo Verdi", "Calcetto del giovedì", "Mamma", "Vicini di casa"]
    };
    let colors = [0x53936b, 0x4a7fb5, 0xb5654a, 0x8a5fb0, 0xb09a3f];
    let account = |i: usize| (state != "one-account").then(|| if i % 3 == 1 { Account { avatar: Avatar::Missing, initial: "L".into(), name: "Lavoro".into() } } else { Account { avatar: Avatar::Missing, initial: "M".into(), name: "Marco".into() } });
    let mut targets: Vec<Target> = names.iter().enumerate().map(|(i, n)| Target { key: i.to_string(), name: (*n).to_owned(), initials: matrix_desktop::initials(n), color: colors[i % colors.len()], avatar: Avatar::Missing, account: account(i) }).collect();
    let mut sheet = Sheet { query: String::new(), caption: String::new(), targets: Vec::new(), selected: Vec::new(), multi: state != "single", items, phase: Phase::Pick };
    match state {
        "empty" => targets.clear(),
        "no-results" => { targets.clear(); sheet.query = "zio".into(); }
        "selected" | "sending" | "error" => { sheet.selected = vec!["0".into(), "3".into()]; sheet.caption = "Guarda che bella giornata".into(); }
        "single" | "long" => sheet.selected = vec!["1".into()],
        _ => {}
    }
    match state {
        "sending" => sheet.phase = Phase::Sending(0.42),
        "error" => sheet.phase = Phase::Failed(i18n::t("Failed").to_owned()),
        _ => {}
    }
    sheet.targets = targets;
    sheet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_ticks_and_unticks_and_moves_the_tick_without_multi() {
        let mut picked = Vec::new();
        toggle(&mut picked, "a", true);
        toggle(&mut picked, "b", true);
        assert_eq!(picked, ["a", "b"]);
        toggle(&mut picked, "a", true);
        assert_eq!(picked, ["b"]);
        toggle(&mut picked, "c", false);
        assert_eq!(picked, ["c"], "single: the tick moves");
        toggle(&mut picked, "c", false);
        assert!(picked.is_empty());
    }

    /// Runs the sheet for a few frames, the last ones with `events`; returns the action and the rects of send, caption and the first row.
    fn run(ctx: &egui::Context, s: &mut Sheet, screen: Vec2, events: Vec<Vec<egui::Event>>) -> (Option<Action>, [Option<Rect>; 3]) {
        let mut action = None;
        for frame in std::iter::repeat_n(Vec::new(), 3).chain(events) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, screen)), events: frame, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| action = action.or(show(ui.ctx(), s, &matrix_desktop::LIGHT)));
            out.textures_delta.clear();
        }
        let rect = |id: egui::Id| ctx.read_response(id).map(|r| r.rect);
        (action, [rect(egui::Id::unique("share-send")), rect(egui::Id::unique("share-caption")), rect(egui::Id::unique(("share-row", &"0".to_owned())))])
    }

    fn tap(at: egui::Pos2) -> Vec<Vec<egui::Event>> {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        vec![vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]]
    }

    #[test]
    fn cancel_does_nothing_while_the_messages_go_out() {
        crate::mobile::FORCE_TOUCH.set(true);
        let screen = Vec2::new(402., 800.);
        let at = egui::pos2(screen.x - PAD - crate::metrics::button() / 2., 6. + crate::metrics::button() / 2.);
        let ctx = crate::icons::test_context();
        let mut s = fixture(&ctx, "");
        assert_eq!(run(&ctx, &mut s, screen, tap(at)).0, Some(Action::Cancel), "while picking");
        s.phase = Phase::Sending(0.3);
        assert_eq!(run(&ctx, &mut s, screen, tap(at)).0, None, "while sending");
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn controls_stay_on_a_narrow_phone_at_large_text_and_send_needs_a_chat() {
        crate::mobile::FORCE_TOUCH.set(true);
        // A phone at a large system text size is ~262-300 pt wide; the last one is short as with the keyboard up.
        for screen in [Vec2::new(262., 520.), Vec2::new(300., 640.), Vec2::new(402., 800.), Vec2::new(262., 300.)] {
            for state in ["", "long", "many", "error"] {
                let ctx = crate::icons::test_context();
                let mut s = fixture(&ctx, state);
                s.selected.clear();
                let safe = Rect::from_min_size(egui::Pos2::ZERO, screen);
                let (_, [send, caption, row]) = run(&ctx, &mut s, screen, vec![]);
                let (send, caption, row) = (send.unwrap(), caption.unwrap(), row.unwrap());
                for r in [send, caption, row] {
                    assert!(safe.contains_rect(r), "{screen:?} {state}: {r:?}");
                }
                assert!(send.width() >= crate::metrics::button() && send.height() >= crate::metrics::button() && row.height() >= crate::metrics::button(), "touch targets");
                assert!(!send.intersects(caption) && caption.width() >= 150., "{screen:?} {state}: caption {caption:?}");
                assert!(row.bottom() <= caption.top(), "the list ends above the caption");
                // Nothing ticked: Send does nothing. A tap on a row ticks it, then Send answers.
                assert_eq!(run(&ctx, &mut s, screen, tap(send.center())).0, None);
                run(&ctx, &mut s, screen, tap(row.center()));
                if state == "error" {
                    assert!(s.selected.is_empty(), "after a failure a tap ticks nothing");
                    s.selected = vec!["0".into()];
                }
                assert_eq!(s.selected, ["0"], "{screen:?} {state}");
                assert_eq!(run(&ctx, &mut s, screen, tap(send.center())).0, Some(Action::Send));
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn after_a_failure_the_ticks_cannot_change_because_retry_sends_the_original_jobs() {
        crate::mobile::FORCE_TOUCH.set(true);
        let screen = Vec2::new(402., 800.);
        let ctx = crate::icons::test_context();
        let mut s = fixture(&ctx, "error");
        let before = s.selected.clone();
        let (_, [_, _, row]) = run(&ctx, &mut s, screen, vec![]);
        run(&ctx, &mut s, screen, tap(row.unwrap().center()));
        assert_eq!(s.selected, before);
        s.phase = Phase::Pick;
        run(&ctx, &mut s, screen, tap(row.unwrap().center()));
        assert_ne!(s.selected, before, "while picking the same tap still ticks");
        crate::mobile::FORCE_TOUCH.set(false);
    }
}
