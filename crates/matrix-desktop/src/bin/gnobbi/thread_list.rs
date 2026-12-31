//! Threads of a room: the header button with its badge (`head_button`), the list of the room's threads (`list`) and the round
//! button over the composer that goes to the next unread thread (`float`). Those three only draw; `show_list` ties the list to
//! the open room's session, the header and the timeline do the same for the two buttons.
use crate::avatar::Avatar;
use crate::icons::Icon;
use crate::list::{one_line, rgb};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Vec2, pos2};
use matrix_desktop::{DesignTokens, i18n};
use std::time::Duration;

const PAD: f32 = crate::metrics::PAGE_MARGIN as f32;
const AVATAR: f32 = 40.;
/// The list in a wide window.
const CARD: Vec2 = Vec2::new(400., 560.);
/// The dot of an unread row, and the room a row keeps for its badge.
const DOT: f32 = 10.;
const BADGE: f32 = 20.;
/// The round buttons over the composer and how far their centre is from the corner: the measures of «go to bottom».
const DISC: f32 = 40.;
const CORNER: f32 = 36.;
/// How far a badge reaches over the top of its disc.
const OVER: f32 = 16.;
const HEAD_ID: &str = "threads-head";
const FLOAT_ID: &str = "threads-next";
const LIST_ID: &str = "threads-list";

/// The threads of the open room with something to read, and how many of those name the reader.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Unread {
    pub threads: u32,
    pub mentions: u32,
}

impl Unread {
    /// What the badge says: the mentions first («@2»), else the unread threads; nothing when all is read.
    fn mark(self) -> Option<String> {
        let count = |n: u32| if n > 99 { "99+".to_owned() } else { n.to_string() };
        match (self.mentions, self.threads) {
            (0, 0) => None,
            (0, n) => Some(count(n)),
            (m, _) => Some(format!("@{}", count(m))),
        }
    }

    /// `name`, then the counts, for screen readers.
    fn spoken(self, name: &str) -> String {
        let mut said = name.to_owned();
        if self.threads > 0 {
            said = format!("{said}, {}", i18n::plural(u64::from(self.threads), "{n} unread thread", "{n} unread threads"));
        }
        if self.mentions > 0 {
            said = format!("{said}, {}", i18n::plural(u64::from(self.mentions), "{n} mention", "{n} mentions"));
        }
        said
    }
}

pub struct Row {
    /// Stable: the id of the root event.
    pub key: String,
    /// Who started the thread: the picture of the row.
    pub root_sender: String,
    pub initials: String,
    pub color: u32,
    pub avatar: Avatar,
    /// The root message on one line: the title of the row.
    pub root: String,
    /// Who wrote the latest reply (may be empty) and what.
    pub last_sender: String,
    pub preview: String,
    /// Of the latest reply, as the chat list writes it.
    pub time: String,
    pub unread: bool,
    pub mention: bool,
}

pub enum Content<'a> {
    /// Nothing known yet, and for how long.
    Loading(Duration),
    /// Latest activity first. `failed`: the last refresh did not arrive, the rows are the last known ones.
    Rows { rows: &'a [Row], failed: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ListAction {
    Close,
    /// Index in the rows: open that thread.
    Open(usize),
    Retry,
}

fn row_height() -> f32 {
    crate::rows::ROW.max(crate::metrics::button())
}

/// The «Threads» button of the room header, in the flow of the header's buttons: lit while the list is `open`, with the badge of
/// `unread` on its corner.
pub fn head_button(ui: &mut egui::Ui, unread: Unread, open: bool, t: &DesignTokens) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(crate::metrics::button()), Sense::hover());
    let resp = crate::icons::button_at(ui, rect, egui::Id::unique(HEAD_ID), Icon::Chats, open, crate::metrics::get().icon, &unread.spoken(i18n::t("Threads")), None, true, 1.);
    if let Some(text) = unread.mark() {
        // Over the end corner of the glyph, as the badge of an avatar.
        let c = rect.center() + Vec2::new(10., -8.);
        crate::list::pill(ui, crate::dir::flip_pos(rect, c), &text, rgb(t.accent), rgb(t.on_accent));
    }
    resp
}

/// A round button over the timeline, the look of «go to bottom».
fn disc(ui: &mut egui::Ui, c: Pos2, id: egui::Id, icon: Icon, label: &str, t: &DesignTokens) -> egui::Response {
    let resp = crate::metrics::clickable(ui.interact(Rect::from_center_size(c, Vec2::splat(crate::mobile::target(DISC))), id, Sense::click()));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let hot = resp.has_focus() || (resp.hovered() && crate::mobile::hover(ui.ctx()));
    let fill = if resp.is_pointer_button_down_on() { t.input } else { t.surface };
    ui.painter().circle(c, DISC / 2., rgb(fill), egui::Stroke::new(1., rgb(t.border)));
    if resp.has_focus() {
        ui.painter().circle_stroke(c, DISC / 2. + 2., ui.visuals().selection.stroke);
    }
    crate::icons::paint(ui.painter(), c, icon, false, crate::metrics::get().icon + 2., if hot { ui.visuals().strong_text_color() } else { rgb(t.secondary) });
    resp
}

/// Centre to centre of two stacked round buttons: the lower one's badge sits between them.
fn step() -> f32 {
    crate::mobile::target(DISC) + crate::metrics::get().gap + OVER
}

/// The round button that goes to the next unread thread, in the corner of `area` (the timeline; `obscured`: what the phone's
/// composer covers of it) that «go to bottom» uses: in its place while that one is away, over it when `above`. Nothing at all
/// without unread threads. True when pressed.
pub fn float(ui: &mut egui::Ui, area: Rect, obscured: f32, above: bool, unread: Unread, t: &DesignTokens) -> bool {
    let Some(text) = unread.mark() else { return false };
    let id = egui::Id::unique(FLOAT_ID);
    let lift = ui.ctx().animate_bool_with_time(id.with("lift"), above, if crate::mobile::reduce_motion() { 0. } else { 0.15 });
    let c = crate::dir::flip_pos(area, area.right_bottom() - Vec2::new(CORNER, CORNER + obscured + lift * step()));
    let resp = disc(ui, c, id, Icon::Chats, &unread.spoken(i18n::t("Next unread thread")), t);
    crate::list::pill(ui, c - Vec2::new(0., DISC / 2. + 6.), &text, rgb(t.accent), rgb(t.on_accent));
    resp.clicked()
}

/// The counts of the badge and the round button: the engine's own, as the room's badge adds them up.
pub fn unread(list: &matrix_engine::thread_watch::ThreadList) -> Unread {
    Unread { threads: list.unread, mentions: list.mentioned }
}

/// The open room's threads as the list draws them. The server gives no picture: it comes from the messages already on screen
/// when the one who started the thread wrote one (else initials).
fn rows(s: &crate::session::Session) -> Vec<Row> {
    let known: Vec<_> = s.messages.as_ref().map_or(&[][..], |m| m.events()).iter().filter_map(|e| e.sender.as_ref()).collect();
    let name = |id: &str, name: &Option<String>| name.clone().unwrap_or_else(|| id.trim_start_matches('@').split(':').next().unwrap_or_default().to_owned());
    // No text: deleted, not decryptable, or not a message.
    let text = |body: &Option<String>| body.as_deref().map_or_else(|| i18n::t("Message unavailable").to_owned(), crate::list::clean_single_line);
    s.threads.threads.iter().map(|th| {
        let root_sender = name(&th.root_sender, &th.root_name);
        Row {
            key: th.root.as_str().to_owned(),
            initials: matrix_desktop::initials(&root_sender),
            root_sender,
            color: matrix_desktop::AVATAR_FALLBACK,
            avatar: crate::avatar::lookup(&s.avatars, known.iter().find(|h| h.id == th.root_sender).and_then(|h| h.avatar.as_deref())),
            root: text(&th.root_body),
            last_sender: th.latest_sender.as_deref().map_or_else(String::new, |id| name(id, &th.latest_name)),
            preview: th.latest_sender.as_ref().map_or_else(String::new, |_| text(&th.latest_body)),
            time: matrix_desktop::time_fmt::list_stamp(th.latest_ts_ms),
            unread: th.unread,
            mention: th.mention,
        }
    }).collect()
}

/// The list of the open room, when open.
pub fn show_list(ctx: &egui::Context, s: &mut crate::session::Session, t: &DesignTokens) {
    if !s.threads_open { return; }
    let rows = rows(s);
    let content = match s.threads_wait {
        Some(since) => Content::Loading(since.elapsed()),
        None => Content::Rows { rows: &rows, failed: s.threads.failed },
    };
    match list(ctx, &content, t) {
        Some(ListAction::Close) => s.threads_open = false,
        Some(ListAction::Open(i)) => {
            s.threads_open = false;
            s.open_thread(matrix_domain::EventId::new(rows[i].key.clone()));
        }
        Some(ListAction::Retry) => s.watch_threads(),
        None => {}
    }
}

/// The threads of the room: a card over the app in a wide window, the whole screen on a phone.
pub fn list(ctx: &egui::Context, content: &Content, t: &DesignTokens) -> Option<ListAction> {
    let mut action = None;
    if crate::layout::compact(ctx) {
        let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
        let fill = crate::list_fill(t);
        let page = egui::Area::new(egui::Id::unique(LIST_ID)).order(egui::Order::Foreground).fixed_pos(all.min).show(ctx, |ui| {
            // The bands outside the safe area too: the area's own painter is clipped to it.
            egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., fill);
            ui.allocate_rect(all, Sense::click()); // nothing under the list gets the taps
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
            ui.set_clip_rect(safe);
            action = body(&mut ui, safe, content, fill, t);
        });
        // The phone's composer is an overlay of the same order: the list stays over it.
        if !egui::Popup::is_any_open(ctx) {
            ctx.move_to_top(page.response.layer_id);
        }
    } else {
        // As tall as its rows, room for three at least (the empty and the loading list too).
        let side = crate::metrics::button();
        let (rows, line) = match content {
            Content::Rows { rows, failed } => (rows.len(), if *failed { side + 8. } else { 0. }),
            Content::Loading(_) => (0, 0.),
        };
        let tall = 8. + side + 8. + line + rows.max(3) as f32 * row_height() + 8.;
        let size = Vec2::new(CARD.x, tall.min(CARD.y)).min(ctx.content_rect().size() - Vec2::splat(48.));
        let fill = rgb(t.surface);
        let frame = egui::Frame::popup(&ctx.style_of(ctx.theme())).fill(fill).stroke(egui::Stroke::NONE).corner_radius(12).inner_margin(0);
        let modal = egui::Modal::new(egui::Id::unique(LIST_ID)).frame(frame).show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.set_clip_rect(rect);
            action = body(ui, rect, content, fill, t);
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

/// The title row, the failure line when there is one, then the threads in what is left of `rect`. `fill`: what is painted under them.
fn body(ui: &mut egui::Ui, rect: Rect, content: &Content, fill: Color32, t: &DesignTokens) -> Option<ListAction> {
    let mut action = None;
    let side = crate::metrics::button();
    let (head, mut rest) = rect.split_top_bottom_at_y(rect.top() + 8. + side + 8.);
    ui.scope_builder(egui::UiBuilder::new().max_rect(head.shrink2(Vec2::new(PAD, 8.))), |ui| crate::dir::scope(ui, |ui| {
        if crate::page::head(ui, i18n::t("Threads"), i18n::t("Close"), t, |_| {}) {
            action = Some(ListAction::Close);
        }
    }));
    ui.painter().hline(rest.x_range(), rest.top(), egui::Stroke::new(1., rgb(t.border)));
    let rows = match content {
        Content::Loading(waited) => {
            let motion = crate::loading::motion(ui);
            ui.scope_builder(egui::UiBuilder::new().max_rect(rest), |ui| crate::loading::skeleton_list(ui, fill, row_height(), crate::loading::stage(*waited).ghosts, motion, i18n::t("Loading…"), t));
            if motion.is_some() || *waited < crate::loading::LINE_DELAY + crate::loading::FADE {
                ui.ctx().request_repaint_after(Duration::from_millis(8));
            }
            return action;
        }
        Content::Rows { rows, failed } => {
            if *failed {
                // As tall as it comes out: on a narrow phone «Retry» goes under the text.
                let line = Rect::from_min_max(rest.min + Vec2::new(PAD, 4.), rest.max - Vec2::new(PAD, 0.));
                let drawn = ui.scope_builder(egui::UiBuilder::new().max_rect(line), |ui| crate::dir::scope(ui, |ui| {
                    if crate::loading::error_line(ui, i18n::t("Couldn't load threads"), true, rgb(t.error)) {
                        action = Some(ListAction::Retry);
                    }
                }));
                rest.min.y = (drawn.response.rect.bottom() + 4.).min(rest.bottom());
            }
            *rows
        }
    };
    ui.scope_builder(egui::UiBuilder::new().max_rect(rest), |ui| crate::dir::scope(ui, |ui| {
        ui.set_clip_rect(rest.intersect(ui.clip_rect()));
        if rows.is_empty() {
            let (c, text) = (rest.center(), i18n::t("No threads"));
            crate::icons::paint(ui.painter(), c - Vec2::new(0., 18.), Icon::Chats, false, 28., rgb(t.secondary));
            let g = one_line(ui, text, crate::metrics::get().body, rgb(t.secondary), (rest.width() - 2. * PAD).max(20.));
            ui.painter().galley(pos2(c.x - g.size().x / 2., c.y + 6.), g, rgb(t.secondary));
            ui.allocate_rect(rest, Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
            return;
        }
        let out = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            for (i, r) in rows.iter().enumerate() {
                if row(ui, r, t) {
                    action = Some(ListAction::Open(i));
                }
            }
        });
        crate::touch_list::after(ui.ctx(), &out);
    }));
    action
}

/// One thread: its root and the time of the latest reply on the first line, who replied last and what on the second, the dot or
/// the «@» of an unread one at the end. True on a tap.
fn row(ui: &mut egui::Ui, r: &Row, t: &DesignTokens) -> bool {
    let m = crate::metrics::get();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_height()), Sense::hover());
    let resp = crate::metrics::clickable(ui.interact(rect, egui::Id::unique(("threads-row", &r.key)), Sense::click()));
    if crate::touch_list::pressed(ui, &resp) {
        ui.painter().rect_filled(rect, 0., rgb(t.input));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 0., ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
    let new = r.unread || r.mention;
    // Worked out for LTR; `flip_pos`/`place` put each piece on its side.
    let c = crate::dir::flip_pos(rect, pos2(rect.left() + PAD + AVATAR / 2., rect.center().y));
    crate::avatar::paint(ui, c, AVATAR, rgb(r.color), &r.avatar, &r.initials, 15., rgb(t.avatar_text));
    let (left, right) = (rect.left() + PAD + AVATAR + 12., rect.right() - PAD);
    // An unread thread: the time in the accent, the reply in the text colour, the dot or the «@» at the end.
    let stamp = rgb(if new { t.accent } else { t.secondary });
    let time = ui.painter().layout_no_wrap(r.time.clone(), egui::FontId::proportional(m.secondary), stamp);
    let title = one_line(ui, &r.root, m.body + 1., rgb(t.text), (right - left - time.size().x - 8.).max(20.));
    let last = if r.last_sender.is_empty() { r.preview.clone() } else { format!("{}: {}", r.last_sender, r.preview) };
    let ink = rgb(if new { t.text } else { t.secondary });
    let text = one_line(ui, &last, m.body, ink, (right - left - if new { BADGE + 8. } else { 0. }).max(20.));
    let top = rect.center().y - (title.size().y + 2. + text.size().y) / 2.;
    let line = top + title.size().y + 2.;
    let mid = line + text.size().y / 2.;
    ui.painter().galley(crate::dir::place(rect, pos2(right - time.size().x, top + title.size().y - time.size().y - 1.), time.size().x), time, stamp);
    ui.painter().galley(crate::dir::place(rect, pos2(left, top), title.size().x), title, rgb(t.text));
    ui.painter().galley(crate::dir::place(rect, pos2(left, line), text.size().x), text, ink);
    if r.mention {
        crate::list::pill(ui, crate::dir::flip_pos(rect, pos2(right - BADGE / 2., mid)), "@", rgb(t.accent), rgb(t.on_accent));
    } else if r.unread {
        ui.painter().circle_filled(crate::dir::flip_pos(rect, pos2(right - BADGE / 2., mid)), DOT / 2., rgb(t.accent));
    }
    let state = Unread { threads: u32::from(new), mentions: u32::from(r.mention) };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, state.spoken(&format!("{}: {}. {last}, {}", r.root_sender, r.root, r.time))));
    crate::touch_list::tapped(&resp)
}

/// Debug builds, GNOBBI_EGUI_VIEW=threads[-count|-none][-alone] or threads-list[-count|-long|-empty|-loading|-failed]: a made-up room
/// with the header button, the round button over the composer (`alone`: without «go to bottom») and the list over it, for
/// screenshots without an account. The buttons and the rows answer taps.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    struct Demo {
        rows: Vec<Row>,
        open: bool,
    }
    thread_local!(static DEMO: std::cell::RefCell<Option<Demo>> = const { std::cell::RefCell::new(None) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("threads") else { return };
    let has = |part: &str| state.split('-').any(|p| p == part);
    DEMO.with_borrow_mut(|d| {
        let d = d.get_or_insert_with(|| Demo { rows: fixture(state), open: has("list") });
        let unread = Unread { threads: d.rows.iter().filter(|r| r.unread).count() as u32, mentions: d.rows.iter().filter(|r| r.mention).count() as u32 };
        let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
        let (side, fill) = (crate::metrics::button(), crate::list_fill(t));
        egui::Area::new(egui::Id::unique("threads-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
            egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
            ui.allocate_rect(all, Sense::hover());
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
            egui::Panel::top("threads-demo-header").exact_size(t.header).show_separator_line(false).frame(egui::Frame::NONE.fill(fill)).show(&mut ui, |ui| crate::dir::scope(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.add_space(16.);
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(32.), Sense::hover());
                    crate::avatar::paint(ui, r.center(), 32., rgb(0x4a7fb5), &Avatar::Missing, "F", 13., rgb(t.avatar_text));
                    ui.label(egui::RichText::new("Famiglia").color(rgb(t.text)));
                    ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                        ui.add_space(4.);
                        for icon in [Icon::DotsThreeVertical, Icon::Info, Icon::MagnifyingGlass] {
                            crate::icons::button(ui, icon, false, "x");
                        }
                        if head_button(ui, unread, d.open, t).clicked() {
                            d.open = !d.open;
                        }
                    });
                });
            }));
            // Stand-ins for the composer and the messages: only their places matter here.
            let (bar, area) = (side + 16., Rect::from_min_max(pos2(safe.left(), safe.top() + t.header), pos2(safe.right(), safe.bottom() - side - 16.)));
            let composer = Rect::from_min_max(pos2(safe.left(), safe.bottom() - bar), safe.max);
            ui.painter().rect_filled(composer, 0., fill);
            let field = composer.shrink2(Vec2::new(12., 8.));
            ui.painter().rect_filled(field, field.height() / 2., rgb(t.input));
            let p = ui.painter().with_clip_rect(area);
            for (i, (mine, wide)) in [(false, 0.52), (false, 0.34), (true, 0.44), (false, 0.6), (true, 0.3), (false, 0.4), (true, 0.5)].into_iter().enumerate() {
                let w = (area.width() * wide).min(420.);
                let r = Rect::from_min_size(pos2(if mine { area.right() - 12. - w } else { area.left() + 12. }, area.bottom() - 50. - i as f32 * 46.), Vec2::new(w, 38.));
                p.rect_filled(crate::dir::flip(area, r), 12., rgb(if mine { t.outgoing } else { t.surface }));
            }
            let bottom = !has("alone");
            if bottom {
                let c = crate::dir::flip_pos(area, area.right_bottom() - Vec2::splat(CORNER));
                disc(&mut ui, c, egui::Id::unique("threads-demo-bottom"), Icon::ArrowDown, i18n::t("Go to bottom"), t);
                crate::list::badge(&ui, c - Vec2::new(0., DISC / 2. + 6.), 3, t);
            }
            if float(&mut ui, area, 0., bottom, unread, t) && let Some(r) = d.rows.iter_mut().find(|r| r.unread) {
                (r.unread, r.mention) = (false, false);
            }
        });
        if d.open {
            let content = if has("loading") { Content::Loading(Duration::from_secs(1)) } else { Content::Rows { rows: &d.rows, failed: has("failed") } };
            match list(ctx, &content, t) {
                Some(ListAction::Close) => d.open = false,
                Some(ListAction::Open(i)) => {
                    (d.rows[i].unread, d.rows[i].mention) = (false, false);
                    d.open = false;
                }
                Some(ListAction::Retry) | None => {}
            }
        }
    });
}

/// Made-up threads of a family chat, latest activity first; `state` as the demo's (`long`, `count`, `none`, `empty`).
#[cfg(any(debug_assertions, test))]
pub fn fixture(state: &str) -> Vec<Row> {
    let has = |part: &str| state.split('-').any(|p| p == part);
    let row = |key: &str, root_sender: &str, color: u32, root: &str, last_sender: &str, preview: &str, time: &str, unread: bool, mention: bool| Row {
        key: key.to_owned(), root_sender: root_sender.to_owned(), initials: root_sender.chars().take(1).collect(), color, avatar: Avatar::Missing,
        root: root.to_owned(), last_sender: last_sender.to_owned(), preview: preview.to_owned(), time: time.to_owned(), unread, mention,
    };
    let (long, read) = (has("long"), has("none"));
    let mut rows = vec![
        row("$a", "Anna Rossi", 0x53936b, if long { "Chi porta il dolce domenica dalla nonna? Siamo in quattordici e servono anche le sedie pieghevoli" } else { "Chi porta il dolce domenica?" },
            if long { "Maria Antonietta Degli Esposti Castiglioni" } else { "Luca" }, "Io prendo la crostata, voi pensate al vino", "10:42", !read, false),
        row("$b", "Mamma", 0xb5654a, "Foto della recita di Sofia", "Giulia", "Marco le hai viste? Sono bellissime", "9:15", !read, !read && !has("count")),
        row("$c", "Luca Bianchi", 0x4a7fb5, "Orari del treno per sabato", "Anna Rossi", "Allora prendiamo quello delle 8:10", "ieri", false, false),
        row("$d", "Giulia", 0x8a5fb0, "Regalo per la nonna", "Mamma", "Va bene, ci penso io", "lun", false, false),
        row("$e", "Paolo", 0x7a8a3f, "Chiavi della cantina", "Paolo", "Trovate, erano in macchina", "12/11", false, false),
    ];
    if long {
        for i in 0..9 {
            rows.push(row(&format!("$l{i}"), "Giulia", 0x8a5fb0, "Spesa della settimana", "Luca", "Preso tutto, manca solo il pane", "3/11", false, false));
        }
    }
    if has("empty") {
        rows.clear();
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::{AccountId, EventId, RoomId, RoomScope};
    use matrix_engine::thread_watch::ThreadList;

    /// A few frames of `draw`, the last ones with `events`.
    fn run(ctx: &egui::Context, screen: Vec2, events: Vec<Vec<egui::Event>>, mut draw: impl FnMut(&mut egui::Ui)) {
        for frame in std::iter::repeat_n(Vec::new(), 3).chain(events) {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)), events: frame, ..Default::default() };
            let mut out = ctx.run_ui(input, &mut draw);
            out.textures_delta.clear();
        }
    }

    fn tap(at: Pos2) -> Vec<Vec<egui::Event>> {
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        vec![vec![egui::Event::PointerMoved(at)], vec![press(true)], vec![press(false)], vec![]]
    }

    fn context() -> egui::Context {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx
    }

    #[test]
    fn the_badge_counts_the_unread_threads_and_mentions_come_first() {
        let mark = |threads, mentions| Unread { threads, mentions }.mark();
        assert_eq!([mark(0, 0), mark(3, 0), mark(120, 0), mark(3, 2)], [None, Some("3".to_owned()), Some("99+".to_owned()), Some("@2".to_owned())]);
    }

    #[test]
    fn the_round_button_takes_the_corner_alone_and_stands_clear_over_go_to_bottom() {
        let rect = |ctx: &egui::Context| ctx.read_response(egui::Id::unique(FLOAT_ID)).map(|r| r.rect);
        let some = Unread { threads: 2, mentions: 0 };
        for touch in [false, true] {
            crate::mobile::FORCE_TOUCH.set(touch);
            // A phone at a large system text size is ~262 pt wide; 436 and 1280 are the two reference widths.
            for screen in [Vec2::new(262., 520.), Vec2::new(436., 860.), Vec2::new(1280., 800.)] {
                let area = Rect::from_min_size(Pos2::ZERO, screen);
                // A fresh context each: the lift is animated.
                let act = |ctx: &egui::Context, above, unread, events| {
                    let mut pressed = false;
                    run(ctx, screen, events, |ui| pressed |= float(ui, area, 0., above, unread, &matrix_desktop::DARK));
                    pressed
                };
                let ctx = context();
                assert!(!act(&ctx, true, Unread::default(), vec![]) && rect(&ctx).is_none(), "nothing without unread threads");

                let ctx = context();
                assert!(!act(&ctx, false, some, vec![]));
                let (alone, bottom) = (rect(&ctx).unwrap(), area.right_bottom() - Vec2::splat(CORNER));
                assert!(alone.center().distance(bottom) < 0.5 && area.contains_rect(alone), "{screen:?} {touch}: {alone:?}");
                assert!(alone.width() >= if touch { 44. } else { DISC }, "{screen:?} {touch}: {alone:?}");
                assert!(act(&ctx, false, some, tap(alone.center())), "{screen:?} {touch}");

                let ctx = context();
                assert!(!act(&ctx, true, some, vec![]));
                let over = rect(&ctx).unwrap();
                // «Go to bottom» keeps the corner: its disc, and its badge up to 36 pt over its centre.
                assert!(over.center().x == alone.center().x && over.bottom() <= bottom.y - 36. && over.bottom() + 8. <= bottom.y - DISC / 2., "{screen:?} {touch}: {over:?}");
                assert!(act(&ctx, true, some, tap(over.center())), "{screen:?} {touch}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_row_opens_its_thread_and_an_empty_or_loading_list_has_no_rows() {
        let first = |ctx: &egui::Context| ctx.read_response(egui::Id::unique(("threads-row", &"$a".to_owned()))).map(|r| r.rect);
        crate::mobile::FORCE_TOUCH.set(true);
        for screen in [Vec2::new(262., 520.), Vec2::new(436., 860.), Vec2::new(1280., 800.), Vec2::new(1280., 360.)] {
            for state in ["list", "list-long", "list-failed"] {
                let ctx = context();
                let rows = fixture(state);
                let act = |events| {
                    let mut action = None;
                    run(&ctx, screen, events, |ui| action = action.or(list(ui.ctx(), &Content::Rows { rows: &rows, failed: state == "list-failed" }, &matrix_desktop::DARK)));
                    action
                };
                assert_eq!(act(vec![]), None);
                let row = first(&ctx).unwrap();
                assert!(Rect::from_min_size(Pos2::ZERO, screen).contains_rect(row) && row.height() >= crate::metrics::button(), "{screen:?} {state}: {row:?}");
                assert_eq!(act(tap(row.center())), Some(ListAction::Open(0)), "{screen:?} {state}");
            }
            for content in [Content::Rows { rows: &[], failed: false }, Content::Loading(Duration::from_secs(1))] {
                let ctx = context();
                let mut action = None;
                run(&ctx, screen, vec![], |ui| action = list(ui.ctx(), &content, &matrix_desktop::DARK));
                assert!(action.is_none() && first(&ctx).is_none(), "{screen:?}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    fn summary(root: &str, ts: u64, unread: bool, mention: bool) -> matrix_engine::threads::ThreadSummary {
        matrix_engine::threads::ThreadSummary {
            root: EventId::new(root), root_sender: "@anna:x.invalid".into(), root_name: Some("Anna".into()), root_body: Some(format!("root {root}\nsecond line")),
            latest_sender: Some("@luca:x.invalid".into()), latest_name: None, latest_body: Some("reply".into()), latest_ts_ms: ts, num_replies: 1, unread, mention,
        }
    }

    /// A session with one open room, at rest.
    fn session(name: &str) -> (crate::session::Session, std::path::PathBuf, RoomScope) {
        use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};
        let dir = std::env::temp_dir().join(format!("gnobbi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = crate::session::Session::start(&dirs, dir.join("root"), None).expect("session");
        s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
        let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!g:t.invalid") };
        s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope.clone(), name: "Family".into(), unread: 0, info: RoomInfo { joined_members: 3, preview: Some("x".into()), ..Default::default() } })));
        s.rest_in(&scope, 30);
        (s, dir, scope)
    }

    #[test]
    fn the_rows_are_the_rooms_threads_in_order_with_their_marks() {
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (mut s, dir, _) = session("thread-rows");
        let mut gone = summary("$gone", 10, false, false);
        (gone.root_name, gone.root_body, gone.latest_body) = (None, None, None);
        s.threads.threads = vec![summary("$new", 20, true, true), gone];
        let rows = rows(&s);
        assert_eq!(rows.iter().map(|r| (r.key.as_str(), r.unread, r.mention)).collect::<Vec<_>>(), [("$new", true, true), ("$gone", false, false)]);
        let first = &rows[0];
        assert_eq!((first.root_sender.as_str(), first.root.as_str(), first.last_sender.as_str(), first.preview.as_str()), ("Anna", "root $new second line", "luca", "reply"));
        assert_eq!(first.time, matrix_desktop::time_fmt::list_stamp(20));
        let gone = i18n::t("Message unavailable");
        assert_eq!((rows[1].root_sender.as_str(), rows[1].root.as_str(), rows[1].preview.as_str()), ("anna", gone, gone));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Header button, list, a tap on a row, the round button twice, Back and a change of room, through the whole app.
    #[test]
    fn the_app_wires_the_header_the_list_and_the_round_button_to_the_room() {
        use eframe::App as _;
        let _only = crate::suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Wide, a phone, and that phone at a large system text size (the header has one button more).
        for screen in [Vec2::new(1280., 800.), Vec2::new(436., 860.), Vec2::new(291., 573.)] {
            crate::mobile::FORCE_TOUCH.set(screen.x < 500.);
            let (s, dir, scope) = session("thread-wiring");
            let mut app = crate::App::new(None, dir.join("root"), None, None, false);
            app.session = Some(s);
            let ctx = crate::icons::test_context();
            let mut frame = eframe::Frame::_new_kittest();
            let mut pass = |app: &mut crate::App, events| {
                let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| { app.logic(ui.ctx(), &mut frame); app.ui(ui, &mut frame); });
                out.textures_delta.clear();
            };
            macro_rules! settle { () => { for _ in 0..4 { pass(&mut app, vec![]); } } }
            macro_rules! press { ($id:expr) => {{
                let at = ctx.read_response($id).unwrap_or_else(|| panic!("not on screen at {screen:?}: {}", stringify!($id))).rect.center();
                for events in tap(at) { pass(&mut app, events); }
                settle!();
            }} }
            let open = |app: &crate::App| app.session.as_ref().unwrap().thread.as_ref().map(|t| t.root.as_str().to_owned());
            settle!();
            // A narrow window starts on the chat list.
            app.list_open = false;
            let s = app.session.as_mut().unwrap();
            s.threads = ThreadList { threads: vec![summary("$new", 30, true, false), summary("$read", 20, false, false), summary("$old", 10, true, false)], unread: 2, ..Default::default() };
            s.threads_wait = None;
            // The chat slides over the list on a wall clock, from the first frame that sees it.
            pass(&mut app, vec![]);
            std::thread::sleep(Duration::from_millis(500));
            settle!();

            let head = ctx.read_response(egui::Id::unique(HEAD_ID)).map(|r| r.rect);
            assert!(head.is_some_and(|r| Rect::from_min_size(Pos2::ZERO, screen).contains_rect(r)), "{screen:?}: {head:?}");
            press!(egui::Id::unique(HEAD_ID));
            assert!(app.session.as_ref().unwrap().threads_open, "{screen:?}");
            press!(egui::Id::unique(("threads-row", &"$read".to_owned())));
            assert_eq!(open(&app).as_deref(), Some("$read"), "{screen:?}");
            assert!(!app.session.as_ref().unwrap().threads_open, "{screen:?}");

            for want in ["$new", "$old"] {
                // One column: the thread covers the chat, the reader goes back first. Wide: the button stays beside the open thread.
                if screen.x < 500. { app.session.as_mut().unwrap().thread = None; }
                settle!();
                press!(egui::Id::unique(FLOAT_ID));
                assert_eq!(open(&app).as_deref(), Some(want), "{screen:?}");
            }

            app.session.as_mut().unwrap().thread = None;
            settle!();
            press!(egui::Id::unique(HEAD_ID));
            let key = if screen.x < 500. { egui::Key::BrowserBack } else { egui::Key::Escape };
            pass(&mut app, vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
            settle!();
            let s = app.session.as_mut().unwrap();
            assert!(!s.threads_open && !app.list_open && s.thread.is_none(), "{screen:?}: Back closes the list only");

            s.threads_open = true;
            s.sidebar.apply_diff(matrix_engine::RoomListDiff::Upsert(Box::new(matrix_engine::RoomSummary { scope: RoomScope { room_id: RoomId::new("!other:t.invalid"), ..scope.clone() }, name: "Other".into(), unread: 0, info: Default::default() })));
            s.rest_in(&RoomScope { room_id: RoomId::new("!other:t.invalid"), ..scope }, 1);
            settle!();
            let s = app.session.as_ref().unwrap();
            assert!(!s.threads_open && s.threads.threads.is_empty() && s.threads_wait.is_some(), "{screen:?}: another room starts over");
            drop(app);
            let _ = std::fs::remove_dir_all(dir);
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }
}
