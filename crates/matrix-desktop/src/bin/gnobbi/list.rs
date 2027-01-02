//! Left side of the shell: the room list, drawn from the toolkit-free `Sidebar`.
use crate::icons::Icon;
use eframe::egui::{self, Align2, Color32, FontId, Sense, Vec2, text::LayoutJob};
use matrix_desktop::{DesignTokens, Sidebar, i18n};

use crate::rows::ROW;

pub(crate) fn clean_single_line(text: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in text.chars() {
        if matches!(c, '\u{00ad}' | '\u{061c}' | '\u{200b}' | '\u{200c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{fffc}' | '\u{fffd}') {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
        } else {
            if space { out.push(' '); }
            out.push(c);
            space = false;
        }
    }
    out
}

#[cfg(test)]
mod mark_tests {
    use super::*;

    #[test]
    fn mark_follows_the_tags_and_pinned_wins() {
        assert_eq!(mark(true, false), Some(Mark::Pin));
        assert_eq!(mark(false, true), Some(Mark::Low));
        assert_eq!(mark(true, true), Some(Mark::Pin));
        assert_eq!(mark(false, false), None);
    }

    #[test]
    fn menu_offers_read_only_while_unread() {
        let (read, unread) = (i18n::t("Mark as read"), i18n::t("Mark as unread"));
        assert_eq!(mark_read_entry(3, false), read);
        assert_eq!(mark_read_entry(0, true), read);
        assert_eq!(mark_read_entry(0, false), unread);
    }

    #[test]
    fn every_menu_entry_has_its_icon_first_in_one_column() {
        let t = matrix_desktop::DARK;
        let glyph = |job: &LayoutJob| job.sections[0].format.font_id.clone();
        for (icon, label) in [(read_icon(1, false), "a"), (read_icon(0, false), "b"), (Icon::PushPin, "c"), (Icon::PushPinSlash, "d"), (Icon::Archive, "e"), (Icon::ArrowUp, "f"), (Icon::FolderSimple, "g"), (Icon::FolderSimpleMinus, "h"), (Icon::Check, "i"), (Icon::SignOut, "j")] {
            let job = item_job(icon, label, None, &t);
            assert_eq!(job.text.chars().next(), Some(icon.ch()));
            assert_eq!(glyph(&job), glyph(&item_job(Icon::Bell, "x", None, &t)), "one icon size for every entry");
            assert_eq!(job.sections[0].format.color, rgb(t.secondary));
        }
        assert_eq!(item_job(Icon::SignOut, "x", Some(rgb(t.error)), &t).sections[0].format.color, rgb(t.error));
    }

    #[test]
    fn mark_and_badge_both_reserve_their_own_width() {
        assert_eq!(right_reserved(false, None), 0.);
        assert_eq!(right_reserved(true, None), 28.);
        assert_eq!(right_reserved(false, Some(Mark::Pin)), MARK_SLOT);
        assert_eq!(right_reserved(true, Some(Mark::Low)), 28. + MARK_SLOT);
    }
}

#[cfg(test)]
mod single_line_tests {
    #[test]
    fn normalizes_line_breaks_and_preserves_emoji() {
        assert_eq!(super::clean_single_line("Gentile Marco Mescalchin,\r\nper velocità…"), "Gentile Marco Mescalchin, per velocità…");
        assert_eq!(super::clean_single_line("  A\u{200b}\u{feff}\t\u{85}\u{2028}\u{2029}\u{b}\u{c} B\u{a0}  👩\u{200d}💻❤️ "), "A B 👩\u{200d}💻❤️");
    }
}

pub fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn count(n: u64) -> String {
    if n > 99 { "99+".to_owned() } else { n.to_string() }
}

/// One line, cut with an ellipsis instead of wrapping.
pub fn one_line(ui: &egui::Ui, text: &str, size: f32, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::simple_singleline(clean_single_line(text), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// Icon on the second line of a row: pinned (`m.favourite`) or low priority (`m.lowpriority`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mark { Pin, Low }

const MARK: f32 = 14.;
const MARK_SLOT: f32 = MARK + 4.;

/// Pinned wins when another client set both tags.
fn mark(pinned: bool, low: bool) -> Option<Mark> {
    if pinned { Some(Mark::Pin) } else if low { Some(Mark::Low) } else { None }
}

/// Width the preview must leave on the right: the unread badge and the mark sit side by side.
fn right_reserved(unread: bool, mark: Option<Mark>) -> f32 {
    (if unread { 28. } else { 0. }) + if mark.is_some() { MARK_SLOT } else { 0. }
}

fn mode_label(mode: matrix_domain::notifications::RoomNotifyMode) -> &'static str {
    use matrix_domain::notifications::RoomNotifyMode::*;
    match mode {
        AllMessages => i18n::t("All messages"),
        MentionsAndKeywordsOnly => i18n::t("Mentions only"),
        Mute => i18n::t("Muted"),
    }
}

/// Label of a room-menu entry: the icon in the secondary colour (`ink` for both when given, e.g. the error colour of «Leave»), then the text.
/// Every Phosphor glyph is 1 em wide at one size, so the text of all entries starts in the same column.
pub fn item_job(icon: crate::icons::Icon, label: &str, ink: Option<Color32>, t: &DesignTokens) -> LayoutJob {
    let mut job = crate::icons::with_label(icon, label);
    job.sections[0].format.color = ink.unwrap_or(rgb(t.secondary));
    if let Some(ink) = ink { job.sections[1].format.color = ink; }
    job
}

/// One entry of the room menu, always with its icon; `ink` recolours icon and text.
pub fn menu_item(ui: &mut egui::Ui, icon: crate::icons::Icon, label: &str, ink: Option<Color32>, t: &DesignTokens) -> egui::Response {
    ui.button(item_job(icon, label, ink, t))
}

/// Desktop height of a popup menu row.
pub const MENU_ROW: f32 = 28.;

/// Rows of a popup menu: no air between them, and a finger still gets its target.
pub fn menu_style(ui: &mut egui::Ui) {
    ui.spacing_mut().item_spacing.y = 0.;
    ui.spacing_mut().interact_size.y = crate::mobile::target(MENU_ROW);
}

/// Thin line between the groups of the room menu; with a title it is the group label (icon, secondary colour) and the line sits above it.
pub fn menu_divider(ui: &mut egui::Ui, title: Option<(crate::icons::Icon, &str)>, t: &DesignTokens) {
    ui.add_space(2.);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.min_rect().width().max(1.), 1.), Sense::hover()); // the widest entry so far: the line must not stretch the menu
    ui.painter().hline(rect.x_range(), rect.center().y, egui::Stroke::new(1., rgb(t.secondary).gamma_multiply(0.4)));
    let Some((icon, title)) = title else { return ui.add_space(2.) };
    menu_title(ui, icon, title, t);
}

/// The label of a group of menu entries: icon and text in the secondary colour.
pub fn menu_title(ui: &mut egui::Ui, icon: crate::icons::Icon, title: &str, t: &DesignTokens) {
    let mut job = crate::icons::with_label(icon, title);
    for section in &mut job.sections { section.format.color = rgb(t.secondary); }
    // A button pads its text: the title takes the same inset, so its icon and text sit in the column of the entries.
    let label = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(ui.spacing().button_padding.x.round() as i8, 0)).show(ui, |ui| ui.add(egui::Label::new(job).selectable(false))).inner;
    label.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, title));
}

/// The one read/unread entry: «Mark as read» while the room counts as unread (badge count or the manual flag), else «Mark as unread».
fn read_icon(unread: u64, marked_unread: bool) -> crate::icons::Icon {
    if unread > 0 || marked_unread { crate::icons::Icon::Checks } else { crate::icons::Icon::ChatCircle }
}

fn mark_read_entry(unread: u64, marked_unread: bool) -> &'static str {
    if unread > 0 || marked_unread { i18n::t("Mark as read") } else { i18n::t("Mark as unread") }
}

fn draw_mark(ui: &egui::Ui, id: egui::Id, m: Mark, center: egui::Pos2, t: &DesignTokens) {
    let rect = egui::Rect::from_center_size(center, Vec2::splat(MARK));
    let (label, color) = match m { Mark::Pin => (i18n::t("Pinned"), rgb(t.accent).gamma_multiply(0.8)), Mark::Low => (i18n::t("Low priority"), rgb(t.secondary).gamma_multiply(0.7)) };
    // Pinned is an active state (Fill); low priority is the plain down arrow.
    let (icon, fill) = match m { Mark::Pin => (crate::icons::Icon::PushPin, true), Mark::Low => (crate::icons::Icon::ArrowDown, false) };
    crate::icons::paint(ui.painter(), rect.center(), icon, fill, MARK, color);
    let resp = ui.interact(rect, id, Sense::hover()).on_hover_text(label);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label));
}

/// Draws the badge and returns its rectangle.
pub fn badge(ui: &egui::Ui, center: egui::Pos2, n: u64, t: &DesignTokens) -> egui::Rect {
    pill(ui, center, &count(n), rgb(t.accent), rgb(t.on_accent))
}

/// The badge's look with any text and colours (the thread summary's mention and unread badges).
pub fn pill(ui: &egui::Ui, center: egui::Pos2, text: &str, fill: Color32, ink: Color32) -> egui::Rect {
    let g = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(crate::metrics::get().secondary), ink);
    let w = (g.size().x + 10.).max(20.);
    let r = egui::Rect::from_center_size(center, Vec2::new(w, 20.));
    ui.painter().rect_filled(r, 10., fill);
    ui.painter().galley(r.center() - g.size() / 2., g, ink);
    r
}

/// `pill` in the flow of a horizontal layout.
pub fn pill_inline(ui: &mut egui::Ui, text: &str, fill: Color32, ink: Color32) {
    let w = (ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(crate::metrics::get().secondary), ink).size().x + 10.).max(20.);
    let (r, _) = ui.allocate_exact_size(Vec2::new(w, 20.), Sense::hover());
    pill(ui, r.center(), text, fill, ink);
}

/// Presence dot of a direct chat.
const ONLINE: u32 = 0x3fb950;

/// Where the presence dot and the account mark sit on the room avatar: the dot always bottom-right, the account mark top-right.
fn badge_spots(rect: egui::Rect, rtl: bool) -> (egui::Pos2, egui::Pos2) {
    let at = |dy: f32| crate::dir::mirror(rect, egui::Rect::from_min_size(egui::pos2(rect.left() + 36. + 14., rect.center().y + dy), Vec2::ZERO), rtl).min;
    (at(14.), at(-14.))
}

/// The look of one room row (avatar, name, stamp, preview, badge, mark), the same in a single account's list and in the merged one;
/// `account` adds the small picture of the account over the room avatar (merged list with more than one account).
pub(crate) fn paint_row(ui: &mut egui::Ui, rect: egui::Rect, resp: &egui::Response, room: &matrix_desktop::SidebarRoom, mark_id: egui::Id, avatars: &crate::avatar::Avatars, selected: bool, account: Option<&AccountMark>, live: (Option<String>, bool), t: &DesignTokens) {
    let row_color = if selected { rgb(t.selected) } else if crate::touch_list::pressed(ui, resp) { rgb(t.input) } else { crate::list_fill(t) };
    if selected || crate::touch_list::pressed(ui, resp) {
        ui.painter().rect_filled(rect, 0., row_color);
    }
    // Worked out for LTR; `flip`/`place` put each piece on its side.
    let (flip, place) = (|p: egui::Pos2| crate::dir::flip_pos(rect, p), |p: egui::Pos2, g: &egui::Galley| crate::dir::place(rect, p, g.size().x));
    let c = flip(egui::pos2(rect.left() + 36., rect.center().y));
    crate::avatar::paint(ui, c, 40., rgb(room.color), &crate::avatar::lookup(avatars, room.info.avatar.as_deref()), &room.initials, 15., rgb(t.avatar_text));
    let (dot, mark_at) = badge_spots(rect, crate::dir::rtl());
    if live.1 {
        // The same ring as the account mark keeps the dot apart from the picture.
        ui.painter().circle_filled(dot, 7., row_color);
        ui.painter().circle_filled(dot, 5., rgb(ONLINE));
    }
    if let Some(m) = account {
        m.paint(ui, mark_at, row_color, t);
    }
    let p = ui.painter();
    let text_left = rect.left() + 68.;
    let stamp = room.stamp();
    let stamp_w = stamp.as_ref().map_or(0., |s| p.layout_no_wrap(s.clone(), FontId::proportional(12.), rgb(t.secondary)).size().x);
    let name = one_line(ui, &room.name, 15., rgb(t.text), (rect.right() - 12. - text_left - stamp_w - 8.).max(20.));
    ui.painter().galley(place(egui::pos2(text_left, rect.top() + 8.), &name), name, rgb(t.text));
    if let Some(s) = stamp {
        ui.painter().text(flip(egui::pos2(rect.right() - 12., rect.top() + 10.)), crate::dir::align(Align2::RIGHT_TOP), s, FontId::proportional(12.), rgb(t.secondary));
    }
    let row_mark = mark(room.pinned(), room.low_priority());
    let said = if room.info.preview_is_label { matrix_desktop::row_text::preview_label(&room.preview) } else { room.preview.clone() };
    let said = if room.info.knocked { i18n::t("Request sent").to_owned() } else { said };
    let said = if room.info.forwarded { format!("{} · {said}", i18n::t("Forwarded")) } else { said };
    let (said, said_color) = match &live.0 { Some(typing) => (typing.as_str(), rgb(t.accent)), None => (said.as_str(), rgb(t.secondary)) };
    let preview = one_line(ui, said, 13., said_color, (rect.right() - 12. - text_left - right_reserved(room.unread > 0, row_mark)).max(20.));
    ui.painter().galley(place(egui::pos2(text_left, rect.top() + 29.), &preview), preview, said_color);
    let mut mark_right = rect.right() - 12.;
    if room.unread > 0 {
        let b = badge(ui, flip(egui::pos2(rect.right() - 24., rect.top() + 38.)), room.unread, t);
        mark_right = rect.right() - 24. - b.width() / 2. - 4.;
    }
    if let Some(m) = row_mark {
        draw_mark(ui, mark_id, m, flip(egui::pos2(mark_right - MARK / 2., rect.top() + 38.)), t);
    }
}

/// A row whose «Esci» waits for the server: faded, with a spinner, until the answer removes it or brings the error.
fn dim_leaving(ui: &mut egui::Ui, rect: egui::Rect, leaving: bool, t: &DesignTokens) {
    if !leaving { return; }
    ui.painter().rect_filled(rect, 0., crate::list_fill(t).gamma_multiply(0.6));
    // Lower half, the unread badge's spot: the stamp above stays readable.
    let at = crate::dir::flip_pos(rect, egui::pos2(rect.right() - 24., rect.top() + 38.));
    // Painted, not put: a put would move the layout cursor and lift the next row.
    egui::Spinner::new().size(18.).paint_at(ui, egui::Rect::from_center_size(at, Vec2::splat(18.)));
}

/// The one confirmation modal: a question, what `body` adds, «Annulla» and a red button, both at button height (44 pt on touch).
/// `Some(true)` = confirmed, `Some(false)` = cancelled (button, Esc or a click outside). Shape of the log-out confirmation.
pub fn confirm_modal(ctx: &egui::Context, id: egui::Id, question: &str, go: &str, body: impl FnOnce(&mut egui::Ui)) -> Option<bool> {
    let mut step = None;
    let modal = egui::Modal::new(id).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.set_max_width(crate::dir::fit(ui, 320.));
        ui.add(egui::Label::new(egui::RichText::new(question).heading()));
        body(ui);
        let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), go, (true, true), false, crate::dialog::Tone::Danger);
        if no { step = Some(false); }
        if yes.clicked() { step = Some(true); }
    }));
    step.or_else(|| modal.should_close().then_some(false))
}

/// An encrypted picture «Add to my stickers» asks here before anything is downloaded or uploaded.
pub fn sticker_ask_modal(ctx: &egui::Context, session: &mut crate::session::Session) {
    let Some((id, animated)) = session.sticker_ask.clone() else { return };
    if let Some(go) = confirm_modal(ctx, egui::Id::new("sticker-unencrypted"), i18n::t("The sticker will be saved as an unencrypted file on your server, like all stickers. Continue?"), i18n::t("Save"), |_| {}) {
        session.sticker_ask = None;
        if go { session.sticker_save(id, animated); }
    }
}

/// The sheet a tap on a sticker opens: the sticker large and, unless it is already in one of the own packs, «add» laid over its corner.
/// It is «Add to my GIFs» for a moving one. Shown over the chat like the other modals; Esc or a click outside closes it.
pub fn sticker_sheet(ctx: &egui::Context, session: &mut crate::session::Session) {
    let Some((id, sticker, gif)) = session.sticker_sheet.clone() else { return };
    let mine = crate::stickers::in_packs(&session.stickers.packs, &sticker.url);
    let mut save = false;
    let pictures = &session.pictures;
    let modal = egui::Modal::new(egui::Id::new("sticker-sheet")).show(ctx, |ui| save = sheet_body(ui, &id, pictures.get(&id), gif, mine));
    if save { session.sticker_from_message(id, gif, false); }
    if save || modal.should_close() { session.sticker_sheet = None; }
}

/// What the sheet holds; true when «add» was pressed.
fn sheet_body(ui: &mut egui::Ui, id: &matrix_domain::EventId, tex: Option<&egui::TextureHandle>, gif: bool, mine: bool) -> bool {
    let mut save = false;
    crate::dir::scope(ui, |ui| {
        ui.set_max_width(crate::dir::fit(ui, 280.));
        ui.vertical_centered(|ui| {
            let m = crate::metrics::get();
            let (side, inset) = (crate::metrics::button(), m.gap / 2.);
            let shown = tex.map_or(egui::Vec2::splat(side * 3.), |tex| {
                let size = tex.size_vec2();
                size * (256. / size.x.max(size.y).max(1.))
            });
            // Never smaller than the button, so it stays inside a very thin picture.
            let (area, _) = ui.allocate_exact_size(shown.max(egui::Vec2::splat(side + 2. * inset)), egui::Sense::hover());
            match tex {
                Some(tex) => {
                    ui.put(area, egui::Image::new(tex).fit_to_exact_size(shown));
                    crate::animation::step(ui.ctx(), id.as_str(), tex, ui.is_rect_visible(area));
                }
                None => { ui.put(area, egui::Spinner::new()); }
            }
            if !mine {
                let corner = crate::dir::flip(area, egui::Rect::from_min_size(area.max - egui::Vec2::splat(side + inset), egui::Vec2::splat(side)));
                // A disc under the icon: readable over any picture, light or dark; the hover fill stays round.
                let v = ui.visuals();
                let fill = if ui.rect_contains_pointer(corner) { v.widgets.hovered.weak_bg_fill } else { v.window_fill };
                ui.painter().circle(corner.center(), side / 2., fill, v.widgets.noninteractive.bg_stroke);
                ui.visuals_mut().widgets.hovered.weak_bg_fill = Color32::TRANSPARENT;
                let label = i18n::t(if gif { "Add to my GIFs" } else { "Add to my stickers" });
                save = crate::icons::button_at(ui, corner, ui.scope_id().with("sticker-add"), crate::icons::Icon::Sticker, false, m.icon, label, None, true, 1.).clicked();
            }
        });
    });
    save
}

/// Debug builds, GNOBBI_EGUI_VIEW=sticker-sheet: the sheet alone on a painted 400x300 picture, for screenshots without an account.
#[cfg(debug_assertions)]
pub fn sticker_sheet_demo(ctx: &egui::Context) {
    if matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").as_deref() != Ok("sticker-sheet") { return; }
    let tex = ctx.load_texture("sticker-sheet-demo", egui::ColorImage::new([400, 300], (0..400 * 300).map(|i| Color32::from_rgb((i % 400 * 255 / 400) as u8, (i / 400 * 255 / 300) as u8, 160)).collect()), Default::default());
    egui::Modal::new(egui::Id::new("sticker-sheet-demo")).show(ctx, |ui| { sheet_body(ui, &matrix_domain::EventId::new("$demo"), Some(&tex), true, false); });
}

/// The question of the confirmation for a room or space: «Uscire da <nome>?».
pub fn leave_question(name: &str) -> String {
    i18n::t("Leave {name}?").replace("{name}", &clean_single_line(name))
}

/// «Esci» of the room menus asks here; drawn every frame for every session (a parked account asks too).
pub fn leave_modal(ctx: &egui::Context, session: &mut crate::session::Session) {
    let Some(scope) = session.leave_ask.clone() else { return };
    // Left or removed meanwhile: nothing to confirm.
    let Some(room) = session.sidebar.rooms().iter().find(|r| r.scope == scope) else {
        session.leave_ask = None;
        return;
    };
    let question = leave_question(&room.name);
    if let Some(go) = confirm_modal(ctx, egui::Id::new(("leave-room", &scope)), &question, i18n::t("Leave"), |_| {}) {
        session.leave_ask = None;
        if go { session.leave_room(scope); }
    }
}

const TITLE_MARK: f32 = 24.;

/// The account a row of the merged list belongs to: its picture and initial, and its name for screen readers.
pub(crate) struct AccountMark {
    pub avatar: crate::avatar::Avatar,
    pub initial: String,
    pub name: String,
}

impl AccountMark {
    pub(crate) fn of(owner: &crate::session::Session) -> Self {
        let who = if owner.account_name.is_empty() { &owner.user } else { &owner.account_name };
        Self { avatar: owner.own_avatar(), initial: who.trim_start_matches('@').chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".to_owned()), name: who.clone() }
    }

    #[cfg(test)]
    pub(crate) fn test(name: &str) -> Self {
        Self { avatar: crate::avatar::Avatar::Missing, initial: name.chars().take(1).collect(), name: name.to_owned() }
    }

    /// Before the title of a window that joins or starts a chat: the account that will do it, named for screen readers.
    pub(crate) fn title(&self, ui: &mut egui::Ui, t: &DesignTokens) {
        let (r, resp) = ui.allocate_exact_size(egui::Vec2::splat(TITLE_MARK), egui::Sense::hover());
        crate::avatar::paint(ui, r.center(), TITLE_MARK, rgb(crate::AVATAR), &self.avatar, &self.initial, 11., rgb(t.on_accent));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, &self.name));
    }

    /// The small picture at `o`, the top-right corner of a 40 pt avatar; a ring in the row's colour keeps it apart from that one.
    pub(crate) fn paint(&self, ui: &egui::Ui, o: egui::Pos2, row_color: Color32, t: &DesignTokens) {
        ui.painter().circle_filled(o, 10., row_color);
        crate::avatar::paint(ui, o, 17., rgb(crate::AVATAR), &self.avatar, &self.initial, 9., rgb(t.on_accent));
    }
}

fn slot_key(slot: usize) -> matrix_domain::AccountId {
    matrix_domain::AccountId::new(slot as u64)
}

/// The other running accounts and the merged-list state, when «Non lette» or «Tutte le chat» lists every account: slot 0 is the shown
/// account, slot `n` is `parked[n - 1]`. A click on a row of another account leaves `(index in parked, room)` in `open`.
pub(crate) struct Unified<'a> {
    pub parked: &'a mut [crate::Parked],
    pub cache: &'a mut matrix_desktop::UnifiedList,
    pub open: &'a mut Option<(usize, matrix_domain::RoomScope)>,
    /// A message of `parked[n]` chosen in «Messaggi».
    pub hit: &'a mut Option<(usize, matrix_engine::operations::MessageHit)>,
}

impl Unified<'_> {
    /// The sidebars in slot order.
    fn sidebars<'s>(shown: (&'s Sidebar, &'s str), parked: &'s [crate::Parked]) -> impl Iterator<Item = (&'s Sidebar, &'s str)> + Clone {
        std::iter::once(shown).chain(parked.iter().map(|p| (&p.session.sidebar, p.session.user.as_str())))
    }
}

/// The shown account's row opens at once; another account's is handed to the app, which brings that account forward.
fn choose(open: &mut Option<(usize, matrix_domain::RoomScope)>, shown: &mut crate::session::Session, slot: usize, scope: matrix_domain::RoomScope) {
    if slot > 0 {
        *open = Some((slot - 1, scope));
    } else {
        shown.open_room(&scope);
    }
}

/// Header with the search field, then the rows. True when a room was chosen, the open one too.
pub fn rooms(ui: &mut egui::Ui, session: &mut crate::session::Session, new_chat: &mut bool, t: &DesignTokens, mut unified: Option<Unified>) -> bool {
    let (title, _, _) = session.sidebar.list_header();
    let in_space = session.sidebar.active_space().is_some();
    ui.add_space(12.);
    ui.horizontal(|ui| {
        ui.add_space(if in_space { 8. } else { 16. });
        crate::space::menu(ui, session, t);
        ui.heading(clean_single_line(&title));
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            ui.add_space(12.);
            let plus = crate::icons::button(ui, crate::icons::Icon::Plus, false, i18n::t("New"));
            egui::Popup::menu(&plus).show(|ui| crate::dir::popup(ui, |ui| {
                menu_style(ui);
                if ui.button(i18n::t("New chat")).clicked() {
                    *new_chat = true;
                    ui.close();
                }
                if ui.button(i18n::t("Explore public rooms")).clicked() {
                    session.open_explore();
                    ui.close();
                }
            }));
        });
    });
    let mut chosen = false;
    ui.add_space(8.);
    ui.horizontal(|ui| {
        ui.add_space(f32::from(crate::metrics::BAR_MARGIN));
        let w = ui.available_width() - f32::from(crate::metrics::BAR_MARGIN);
        let r = crate::metrics::search(ui, [w, crate::metrics::button()], &mut session.query, i18n::t("Search conversations"));
        if std::mem::take(&mut session.focus_search) {
            r.request_focus();
        }
        if r.changed() {
            session.sidebar.set_query(&session.query);
        }
        // Enter opens the first match, Escape clears the search: the keyboard way to change room.
        if r.has_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                if let Some(Unified { parked, cache, open, .. }) = unified.as_mut() {
                    let sidebar = &session.sidebar;
                    let first = cache.rows(Unified::sidebars((sidebar, &session.user), parked), sidebar.unread_view(), &session.query).first().copied();
                    if let Some((slot, i)) = first {
                        let scope = if slot == 0 { sidebar.rooms()[i].scope.clone() } else { parked[slot - 1].session.sidebar.rooms()[i].scope.clone() };
                        choose(open, session, slot, scope);
                        chosen = true;
                    }
                } else if let Some(&first) = session.sidebar.visible_indices().first() {
                    let scope = session.sidebar.rooms()[first].scope.clone();
                    session.open_room(&scope);
                    chosen = true;
                }
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                session.query.clear();
                session.sidebar.set_query(&session.query);
            }
        }
    });
    ui.add_space(8.);
    if let Some(line) = session.offline_line() {
        ui.horizontal(|ui| {
            ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
            ui.add(egui::Label::new(egui::RichText::new(line).size(12.).color(rgb(t.secondary))).truncate());
        });
        ui.add_space(4.);
    }
    crate::error_bar::show(ui, session, t);
    let sidebar = &mut session.sidebar;
    let selected = sidebar.selected().map(|r| r.scope.clone());
    let visible: Vec<usize> = sidebar.visible_indices().to_vec();
    let mut pick = None;
    let mut action = None;
    if session.location_pending { ui.colored_label(rgb(t.secondary), i18n::t("Sending location…")); }
    // Merged list: a failed leave of another account's chat reports here too (its error sits in that session).
    if let Some(u) = &mut unified { for (i, p) in u.parked.iter_mut().enumerate() { ui.push_id(i, |ui| crate::error_bar::show(ui, &mut p.session, t)); } }
    // Before the first sync answered an empty list is a list on its way: ghost rows instead of nothing.
    let waiting = crate::loading::list_waiting(sidebar.rooms().len(), !matches!(session.sync, None | Some(matrix_engine::RoomSyncStatus::Connecting)));
    if let Some(waited) = session.list_wait.elapsed(waiting, 0, std::time::Instant::now()) {
        let motion = crate::loading::motion(ui);
        crate::loading::skeleton_list(ui, crate::list_fill(t), ROW, crate::loading::stage(waited).ghosts, motion, i18n::t("Loading conversations…"), t);
        // Still (Reduce Motion): nothing changes after the fade-in.
        if motion.is_some() || waited < crate::loading::LINE_DELAY + crate::loading::FADE {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(8));
        }
        return chosen;
    }
    let (press, swallow) = (crate::touch_menu::long_press(ui.ctx()), released_after_press(ui.ctx()));
    let (mut scroll_ui, bottom) = crate::mobile::extend_list(ui, crate::layout::compact(ui.ctx()));
    let mut margin = ui.spacing().scroll.content_margin;
    margin.bottom = margin.bottom.saturating_add(bottom.round() as i8);
    if let Some(Unified { parked, cache, open, hit: unified_hit }) = unified {
        let rows = cache.rows(Unified::sidebars((&session.sidebar, &session.user), parked), session.sidebar.unread_view(), &session.query);
        let (mut pick, mut opened) = (None, None);
        // Taken out of the session while the rows draw: a row's menu needs its session mutably.
        let search = std::mem::replace(&mut session.all_search, matrix_engine::operations::MessageSearchState::Idle);
        let term = session.query.trim().to_owned();
        // Keyed by slot (0 = shown, n = parked[n - 1]): catalog and worker ids may be missing or repeat, the slot never does.
        let answers: Vec<_> = std::iter::once((Some(slot_key(0)), &search)).chain(parked.iter().enumerate().map(|(i, p)| (Some(slot_key(i + 1)), &p.session.all_search))).collect();
        let all = crate::message_hits::Merged::of(&answers, &term);
        drop(answers);
        let found = all.section();
        let waited = session.search_wait.elapsed(matches!(found, crate::message_hits::Section::Searching), 0, std::time::Instant::now());
        let shown = session.sidebar.selected().map(|r| r.scope.clone());
        let mut menu_pick = None;
        let draw = |ui: &mut egui::Ui, (slot, i): (usize, usize), pick: &mut Option<(usize, matrix_domain::RoomScope)>, menu_pick: &mut Option<(usize, matrix_domain::RoomScope, crate::session::RoomAction)>, session: &mut crate::session::Session, parked: &mut [crate::Parked]| {
            let owner = if slot == 0 { session } else { &mut parked[slot - 1].session };
            let room = &owner.sidebar.rooms()[i];
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), Sense::click());
            let resp = crate::metrics::clickable(resp);
            let mark = AccountMark::of(owner);
            let spoken = format!("{}, {}", room.name, mark.name);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &spoken));
            paint_row(ui, rect, &resp, room, egui::Id::new(("row-mark", slot, i)), &owner.avatars, slot == 0 && shown.as_ref() == Some(&room.scope), matrix_desktop::shows_account_mark(slot).then_some(&mark), (owner.typers.line(&room.scope), crate::session::is_online(&owner.presence, room.info.dm_user_id.as_deref())), t);
            dim_leaving(ui, rect, owner.sidebar.is_leaving(&room.scope), t);
            let long = pressed_here(ui, rect, press);
            if crate::touch_list::tapped(&resp) && !swallow {
                if new_window_click(ui) && !room.info.pending() { *menu_pick = Some((slot, room.scope.clone(), crate::session::RoomAction::OpenWindow)); } else { *pick = Some((slot, room.scope.clone())); }
            }
            // Another account's room: no space entries (the space window belongs to the shown account), the rest works on its own session.
            if !room.info.pending() && let Some(choice) = room_menu(row_popup(&resp, long, &room.scope), room, false, owner.translation_hidden(room.scope.room_id.as_str()), None, &owner.space_choices, &mut owner.space_pick, t) {
                *menu_pick = Some((slot, room.scope.clone(), choice));
            }
        };
        if matches!(found, crate::message_hits::Section::Hidden) {
            let area = egui::ScrollArea::vertical().content_margin(margin).auto_shrink(false).show_rows(&mut scroll_ui, ROW, rows.len(), |ui, range| {
                for &row in &rows[range] {
                    draw(ui, row, &mut pick, &mut menu_pick, &mut *session, &mut *parked);
                }
            });
            crate::touch_list::after(scroll_ui.ctx(), &area);
        } else {
            let area = egui::ScrollArea::vertical().content_margin(margin).auto_shrink(false).show(&mut scroll_ui, |ui| {
                for &row in rows {
                    draw(ui, row, &mut pick, &mut menu_pick, &mut *session, &mut *parked);
                }
                // Every row carries its account's mark: two accounts may show the same room.
                opened = crate::message_hits::show(ui, &found, |i, hit| {
                    let owner = match all.slot_of(i) { Some(slot) if slot > 0 => parked.get(slot - 1).map_or(&*session, |p| &p.session), _ => &*session };
                    crate::message_hits::Origin { room: owner.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == hit.room_id), avatars: &owner.avatars, account: Some(AccountMark::of(owner)) }
                }, waited, t);
            });
            crate::touch_list::after(scroll_ui.ctx(), &area);
        }
        session.all_search = search;
        match menu_pick {
            Some((0, scope, act)) => session.room_action(scope, act),
            Some((slot, scope, act)) => {
                // The gallery is on screen: that account comes forward, as for a tapped row.
                if matches!(act, crate::session::RoomAction::Media) { (*open, chosen) = (Some((slot - 1, scope.clone())), true); }
                parked[slot - 1].session.room_action(scope, act);
            }
            None => {}
        }
        if let Some((slot, scope)) = pick {
            choose(open, session, slot, scope);
            chosen = true;
        }
        match opened {
            Some(crate::message_hits::Out::Open(i, hit)) => match all.slot_of(i) {
                // Another account: the app switches to it at the end of this frame (`App::open_account_hit`).
                Some(slot) if slot > 0 => { *unified_hit = Some((slot - 1, *hit)); chosen = true; }
                _ => if session.open_message_hit(&hit) { chosen = true; },
            },
            Some(crate::message_hits::Out::Retry) => {
                session.retry_all_messages();
                parked.iter_mut().for_each(|p| p.session.retry_all_messages());
            }
            Some(crate::message_hits::Out::More) => {
                session.more_all_messages();
                parked.iter_mut().for_each(|p| p.session.more_all_messages());
            }
            None => {}
        }
        return chosen;
    }
    // One room row; the same drawing serves the long virtual list and the short list that has messages under it.
    let mut draw = |ui: &mut egui::Ui, index: usize| {
            let room = &sidebar.rooms()[index];
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), Sense::click());
            let resp = crate::metrics::clickable(resp);
            paint_row(ui, rect, &resp, room, egui::Id::new(("row-mark", index)), &session.avatars, selected.as_ref() == Some(&room.scope), None, (session.typers.line(&room.scope), crate::session::is_online(&session.presence, room.info.dm_user_id.as_deref())), t);
            dim_leaving(ui, rect, sidebar.is_leaving(&room.scope), t);
            let long = pressed_here(ui, rect, press);
            if crate::touch_list::tapped(&resp) && !swallow {
                if new_window_click(ui) && !room.info.pending() { action = Some((room.scope.clone(), crate::session::RoomAction::OpenWindow)); } else { pick = Some(room.scope.clone()); }
            }
            if opens_menu(&resp, long) {
                action = Some((room.scope.clone(), crate::session::RoomAction::Spaces));
            }
            if !room.info.pending() {
                // Test hook: GNOBBI_EGUI_VIEW=room-menu shows the menu of the open room without a click, room-space-pick the window behind «Aggiungi a uno spazio…».
                let mut menu = row_popup(&resp, long, &room.scope);
                if selected.as_ref() == Some(&room.scope) && let Ok(view) = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW") && view.starts_with("room-") {
                    match &session.space_choices {
                        Some((asked, Some(_))) if asked == &room.scope => if view == "room-space-pick" && session.space_pick.is_none() { session.space_pick = Some((room.scope.clone(), None)); },
                        Some((asked, None)) if asked == &room.scope => {}
                        _ => action = Some((room.scope.clone(), crate::session::RoomAction::Spaces)),
                    }
                    // No pointer in a headless run: the menu is pinned to the row instead.
                    if view == "room-menu" { menu = menu.open(true).at_position(rect.center()); }
                }
                #[cfg(feature = "mt-local")]
                let hidden = session.translate.is_hidden(room.scope.room_id.as_str());
                #[cfg(not(feature = "mt-local"))]
                let hidden = false;
                if let Some(choice) = room_menu(menu, room, false, hidden, None, &session.space_choices, &mut session.space_pick, t) { action = Some((room.scope.clone(), choice)); }
            }
    };
    // Messages of every room under the matching chats: the list is short then (a term filters it), so no virtual rows.
    let found = crate::message_hits::section(&session.all_search, session.query.trim());
    let waited = session.search_wait.elapsed(matches!(found, crate::message_hits::Section::Searching), 0, std::time::Instant::now());
    let mut opened = None;
    if matches!(found, crate::message_hits::Section::Hidden) {
        let area = egui::ScrollArea::vertical().content_margin(margin).auto_shrink(false).show_rows(&mut scroll_ui, ROW, visible.len(), |ui, range| {
            for &index in &visible[range] {
                draw(ui, index);
            }
        });
        crate::touch_list::after(scroll_ui.ctx(), &area);
    } else {
        let area = egui::ScrollArea::vertical().content_margin(margin).auto_shrink(false).show(&mut scroll_ui, |ui| {
            for &index in &visible {
                draw(ui, index);
            }
            opened = crate::message_hits::show(ui, &found, |_, hit| crate::message_hits::Origin { room: sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == hit.room_id), avatars: &session.avatars, account: None }, waited, t);
        });
        crate::touch_list::after(scroll_ui.ctx(), &area);
    }
    if let Some(scope) = pick {
        session.open_room(&scope);
        chosen = true;
    }
    match opened {
        Some(crate::message_hits::Out::Open(_, hit)) => {
            if session.open_message_hit(&hit) { chosen = true; }
        }
        Some(crate::message_hits::Out::More) => session.more_all_messages(),
        Some(crate::message_hits::Out::Retry) => session.retry_all_messages(),
        None => {}
    }
    if let Some((scope, action)) = action { session.room_action(scope, action); }
    chosen
}

const SWALLOW: &str = "room-long-press";

/// A long press (touch) that landed on this row: the menu opens like a right click. The finger's release must not open the room (see `released_after_press`).
pub(crate) fn pressed_here(ui: &egui::Ui, rect: egui::Rect, press: Option<egui::Pos2>) -> bool {
    let hit = press.is_some_and(|p| !crate::touch_list::stopped(ui.ctx()) && rect.contains(p) && ui.is_rect_visible(rect) && ui.clip_rect().contains(p) && ui.ctx().layer_id_at(p) == Some(ui.layer_id()));
    if hit {
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(SWALLOW), true));
        ui.ctx().stop_dragging(); // the list must not start scrolling under the held finger
        crate::mobile::haptic_tick();
    }
    hit
}

/// The frame in which the finger of a long press lifts: its click belongs to the menu, not to the row.
/// Same for a press (finger or mouse) that starts while a menu is open: it only closes the menu.
/// The same answer for every caller of that frame: the room list asks before the settings drawn over it.
pub(crate) fn released_after_press(ctx: &egui::Context) -> bool {
    let id = egui::Id::new(SWALLOW);
    let now = ctx.input(|i| i.time);
    if ctx.data(|d| d.get_temp::<f64>(id)) == Some(now) {
        return true;
    }
    if egui::Popup::is_any_open(ctx) && ctx.input(|i| i.pointer.any_pressed()) {
        ctx.data_mut(|d| d.insert_temp(id, true));
    }
    let up = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) && !ctx.input(|i| i.pointer.any_down());
    if up { ctx.data_mut(|d| { d.remove_temp::<bool>(id); d.insert_temp(id, now) }); }
    up
}

/// The room menu opens by our long press (`long`, which already honours the finger that stops a fling) or by a right click, also on touch (iPad mouse/trackpad):
/// `clicked_by`, not `secondary_clicked()`, which on touch also fires for a finger held 0.8 s, late and without the haptic tick.
pub(crate) fn opens_menu(resp: &egui::Response, long: bool) -> bool {
    long || resp.clicked_by(egui::PointerButton::Secondary)
}

/// The room-menu popup of a row: opened by a right click, or by `long`. Its id belongs to the room, not to the row's place in the list:
/// a sync that moves the row (new message, pin) must not strand the open menu on a row that is no longer drawn there.
fn row_popup(resp: &egui::Response, long: bool, room: &matrix_domain::RoomScope) -> egui::Popup<'static> {
    // Not `Popup::context_menu`: that one closes the menu when its own row is clicked, and the release of a long press shorter than egui's click time is such a click.
    egui::Popup::menu(resp).id(egui::Id::new(("room-menu", room))).open_memory(opens_menu(resp, long).then_some(egui::SetOpenCommand::Bool(true))).at_pointer_fixed()
}

/// Ctrl (Cmd on macOS) held on a click of a room row: the room opens in its own window instead of being selected.
fn new_window_click(ui: &egui::Ui) -> bool {
    cfg!(not(any(target_os = "ios", target_os = "android"))) && !crate::mobile::touch() && ui.input(|i| i.modifiers.command)
}

/// The room menu on `menu` (a context menu or a pinned one); what the user picked. Shared by the single list and the multi-account list.
/// `window`: the menu of a room's own window, which has no «Open in new window».
/// `hidden`: its translation bar was put away, the menu brings it back.
fn room_menu(menu: egui::Popup, room: &matrix_desktop::SidebarRoom, window: bool, hidden: bool, moved: Option<(&mut bool, &mut bool)>, choices: &Option<(matrix_domain::RoomScope, Option<matrix_engine::operations::SpaceChoices>)>, pick: &mut Option<(matrix_domain::RoomScope, Option<matrix_domain::RoomScope>)>, t: &DesignTokens) -> Option<crate::session::RoomAction> {
    let mut action = None;
    // The area is kept inside the screen: the transparent margin leaves 8 pt to the edge, like the message menu.
    let frame = egui::Frame::popup(&menu.ctx().global_style()).outer_margin(8);
    menu.frame(frame).show(|ui| crate::dir::popup(ui, |ui| {
        use crate::session::RoomAction;
        menu_style(ui);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend); // an entry never wraps: the menu grows (and the area shifts into the screen) instead
        if let Some((info, search)) = moved {
            if menu_item(ui, Icon::MagnifyingGlass, i18n::t("Search in room"), None, t).clicked() { (*search, *info) = (!*search, false); ui.close(); }
            if menu_item(ui, Icon::Info, i18n::t("Info"), None, t).clicked() { (*info, *search) = (!*info, false); ui.close(); }
        }
        if menu_item(ui, Icon::Paperclip, i18n::t("Media, files and links"), None, t).clicked() { action = Some(RoomAction::Media); ui.close(); }
        #[cfg(feature = "mt-local")]
        if hidden && crate::msg_translate::bar::chat_entry(ui, t) { action = Some(RoomAction::ShowTranslationBar); ui.close(); }
        #[cfg(not(feature = "mt-local"))]
        let _ = hidden;
        menu_divider(ui, None, t);
        let (pinned, low) = (room.pinned(), room.info.tags.iter().any(|t| t == "m.lowpriority"));
        for (icon, label, choice) in [
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            (Icon::ArrowSquareOut, i18n::t("Open in new window"), RoomAction::OpenWindow),
            (read_icon(room.unread, room.info.marked_unread), mark_read_entry(room.unread, room.info.marked_unread), RoomAction::Mark(room.unread > 0 || room.info.marked_unread)),
            if pinned { (Icon::PushPinSlash, i18n::t("Unpin"), RoomAction::Tag("m.favourite")) } else { (Icon::PushPin, i18n::t("Pin to top"), RoomAction::Tag("m.favourite")) },
            if low { (Icon::ArrowUp, i18n::t("Remove from low priority"), RoomAction::Tag("m.lowpriority")) } else { (Icon::Archive, i18n::t("Mark as low priority"), RoomAction::Tag("m.lowpriority")) },
        ] {
            if matches!(choice, RoomAction::OpenWindow) && (window || crate::mobile::touch()) { continue; }
            if menu_item(ui, icon, label, None, t).clicked() { action = Some(choice); ui.close(); }
        }
        if let Some((asked, Some(choices))) = &choices && asked == &room.scope {
            let (add, remove) = space_entries(choices);
            if add && menu_item(ui, Icon::FolderSimple, i18n::t("Add to a space…"), None, t).clicked() { *pick = Some((room.scope.clone(), None)); ui.close(); }
            for space in remove {
                if menu_item(ui, Icon::FolderSimpleMinus, &i18n::t("Remove from {name}").replace("{name}", &space.name), None, t).clicked() { action = Some(RoomAction::RemoveFrom(space.scope.clone())); ui.close(); }
            }
        }
        let current = room.info.notification_mode;
        menu_divider(ui, Some((if current == matrix_domain::notifications::RoomNotifyMode::Mute { Icon::BellSlash } else { Icon::Bell }, i18n::t("Notifications"))), t);
        if let Some(mode) = notify_modes(ui, current, t) { action = Some(RoomAction::Mode(mode)); ui.close(); }
        menu_divider(ui, None, t);
        if menu_item(ui, Icon::SignOut, i18n::t("Leave"), Some(rgb(t.error)), t).clicked() {
            action = Some(RoomAction::Leave);
            ui.close();
        }
    }));
    action
}

/// «⋮» of the room header: the room menu of the list (right click, long press) for the open room, one body. Needs room for a 44 pt button.
/// `info`, `search`: the panels of the window the header belongs to. `narrow`: no room for their buttons, they become entries.
pub fn header_menu(ui: &mut egui::Ui, session: &mut crate::session::Session, scope: &matrix_domain::RoomScope, window: bool, narrow: bool, (info, search): (&mut bool, &mut bool), t: &DesignTokens) {
    let Some(room) = session.sidebar.rooms().iter().find(|r| r.scope == *scope).filter(|r| !r.info.pending()) else { return };
    let scope = scope.clone();
    let moved = narrow.then_some((&mut *info, &mut *search));
    let hidden = session.translation_hidden(scope.room_id.as_str());
    let (opened, choice) = header_button(ui, room, window, hidden, moved, &session.space_choices, &mut session.space_pick, t);
    // Opening asks which spaces take the room, as the list does.
    let action = choice.or(opened.then_some(crate::session::RoomAction::Spaces));
    match action {
        // A window's panels are its own, not the session's.
        Some(crate::session::RoomAction::Media) if window => {
            let info_was_open = *info && !session.direct_gallery(true);
            session.open_shared_direct(scope, true, info_was_open);
            (*info, *search) = (true, false);
        }
        Some(action) => session.room_action(scope, action),
        None => {}
    }
}

/// The «⋮» button and its menu: whether it was clicked, and what was picked.
fn header_button(ui: &mut egui::Ui, room: &matrix_desktop::SidebarRoom, window: bool, hidden: bool, moved: Option<(&mut bool, &mut bool)>, choices: &Option<(matrix_domain::RoomScope, Option<matrix_engine::operations::SpaceChoices>)>, pick: &mut Option<(matrix_domain::RoomScope, Option<matrix_domain::RoomScope>)>, t: &DesignTokens) -> (bool, Option<crate::session::RoomAction>) {
    let resp = crate::icons::button(ui, Icon::DotsThreeVertical, false, i18n::t("More"));
    (resp.clicked(), room_menu(egui::Popup::menu(&resp), room, window, hidden, moved, choices, pick, t))
}

/// The three notification modes as indented entries, the `current` one checked; the mode tapped. Used by the room menu.
pub fn notify_modes(ui: &mut egui::Ui, current: matrix_domain::notifications::RoomNotifyMode, t: &DesignTokens) -> Option<matrix_domain::notifications::RoomNotifyMode> {
    let mut picked = None;
    ui.scope(|ui| {
        ui.style_mut().visuals.indent_has_left_vline = false;
        ui.indent("notify-modes", |ui| {
            for mode in matrix_domain::notifications::RoomNotifyMode::ALL {
                // The check slot is always there (invisible when not chosen), so the three texts line up.
                let mut job = item_job(Icon::Check, mode_label(mode), None, t);
                if current != mode { job.sections[0].format.color = Color32::TRANSPARENT; }
                if ui.button(job).clicked() { picked = Some(mode); }
            }
        });
    });
    picked
}

/// Space entries of the room menu: whether «Aggiungi a uno spazio…» shows, and the spaces behind «Togli da <spazio>».
/// A space the user may not edit gives no entry at all.
fn space_entries(choices: &matrix_engine::operations::SpaceChoices) -> (bool, Vec<&matrix_engine::operations::SpaceRef>) {
    (choices.addable.iter().any(|s| s.editable), choices.containing.iter().filter(|s| s.editable).collect())
}

/// «Aggiungi a uno spazio»: the spaces that can take the room, one choice, then «Aggiungi».
pub fn space_picker(ctx: &egui::Context, session: &mut crate::session::Session, t: &DesignTokens) {
    let Some((room, chosen)) = &mut session.space_pick else { return };
    let spaces: Vec<_> = match &session.space_choices {
        Some((asked, Some(choices))) if asked == room => choices.addable.iter().filter(|s| s.editable).collect(),
        _ => Vec::new(),
    };
    let (mut add, mut cancel) = (false, false);
    let closed = crate::dialog::show(ctx, "space-picker", i18n::t("Add to a space"), egui::Order::Foreground, true, |ui| {
        crate::dialog::list(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            for space in spaces {
                let room = session.sidebar.rooms().iter().find(|r| r.scope == space.scope);
                let picture = crate::avatar::lookup(&session.avatars, room.and_then(|r| r.info.avatar.as_deref()));
                let initials = room.map_or_else(|| matrix_desktop::initials(&clean_single_line(&space.name)), |r| r.initials.clone());
                let on = chosen.as_ref() == Some(&space.scope);
                let id = egui::Id::new(("space-pick-row", space.scope.room_id.as_str()));
                let row = crate::rows::choice_row(ui, id, &clean_single_line(&space.name), "", (&picture, &initials, room.map_or(crate::AVATAR, |r| r.color)), on, false, t);
                if crate::touch_list::tapped(&row) {
                    *chosen = Some(space.scope.clone());
                }
            }
        });
        crate::dialog::foot(ui, |ui| {
            ui.add_space(8.);
            let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), i18n::t("Add"), (true, chosen.is_some()), false, crate::dialog::Tone::Primary(t));
            (add, cancel) = (yes.clicked(), no);
        });
    });
    if add && let Some((room, Some(space))) = session.space_pick.take() {
        session.room_action(room, crate::session::RoomAction::AddTo(space));
    } else if cancel || closed {
        session.space_pick = None;
    }
}

#[cfg(test)]
mod tests {
    use crate::touch_list::pad;
    use super::{header_button, pressed_here, released_after_press, room_menu, row_popup};
    use eframe::egui;

    /// The row under one that waits for «Esci» stays where it was (a put of the spinner moved the cursor 17 pt up).
    #[test]
    fn the_row_after_a_leaving_row_keeps_its_place() {
        let ctx = crate::icons::test_context();
        let mut second = [0.; 2];
        for (i, leaving) in [false, true].into_iter().enumerate() {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(300., 52.), egui::Sense::click());
                super::dim_leaving(ui, rect, leaving, &matrix_desktop::DARK);
                second[i] = ui.allocate_exact_size(egui::vec2(300., 52.), egui::Sense::click()).0.top();
            });
            out.textures_delta.clear();
        }
        assert_eq!(second[0], second[1]);
    }

    /// Someone else's sticker or GIF: one button, «add», laid over the picture's corner, no star; an own one has none. Favourites stay.
    #[test]
    fn the_sticker_sheet_only_offers_add_over_the_picture() {
        use matrix_engine::stickers::{Sticker, StickerPack};
        let dir = std::env::temp_dir().join(format!("gnobbi-sticker-sheet-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
        let mut s = crate::session::Session::start(&dirs, dir.join("root"), None).expect("session");
        let event = matrix_domain::EventId::new("$s");
        let sticker = Sticker { shortcode: "s".into(), body: "s".into(), url: "mxc://t/s".into(), mimetype: None, width: Some(400), height: Some(300), size: Some(1) };
        for (gif, mine, add) in [(false, false, Some("Add to my stickers")), (true, false, Some("Add to my GIFs")), (false, true, None), (true, true, None)] {
            if !s.stickers.local.is_favourite(&sticker, gif) { s.stickers.local.toggle_favourite(&sticker, gif); }
            s.stickers.packs = Some(Ok(vec![StickerPack { id: "!r:x/p".into(), name: "p".into(), avatar: None, own: true, enabled: true, shared: None, link: None, stickers: if mine { vec![sticker.clone()] } else { Vec::new() } }]));
            s.open_sticker_sheet(event.clone(), sticker.clone(), gif);
            let mut sheet = egui::Rect::NOTHING;
            let nodes = crate::media_cards::probe::bounds(egui::vec2(436., 800.), |ui| {
                s.pictures.entry(event.clone()).or_insert_with(|| ui.ctx().load_texture("s", egui::ColorImage::filled([400, 300], egui::Color32::GRAY), Default::default()));
                super::sticker_sheet(ui.ctx(), &mut s);
                sheet = ui.ctx().memory(|m| m.area_rect(egui::Id::new("sticker-sheet"))).unwrap_or(sheet);
            });
            let buttons: Vec<_> = nodes.iter().filter(|n| n.0).collect();
            assert_eq!(buttons.iter().map(|n| n.1.as_str()).collect::<Vec<_>>(), add.into_iter().collect::<Vec<_>>(), "gif {gif}, mine {mine}");
            // The picture is 256×192: a row below it would make the sheet taller than picture and button.
            assert!(sheet.height() < 192. + crate::metrics::button(), "gif {gif}, mine {mine}: nothing under the picture, {sheet:?}");
            if let Some(button) = buttons.first() {
                let r = button.2;
                assert!(r.width() >= crate::metrics::button() && sheet.contains_rect(r), "{r:?} in {sheet:?}");
                assert!(r.center().x > sheet.center().x && r.center().y > sheet.center().y, "bottom-right corner: {r:?} in {sheet:?}");
            }
            assert!(s.stickers.local.is_favourite(&sticker, gif), "the saved favourite stays");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A right click on a room row opens the room menu: the one body behind the single list and every row of the multi-account list.
    #[test]
    fn right_click_on_a_row_opens_the_room_menu() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        let room = matrix_desktop::SidebarRoom { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") }, name: "a".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
        let ctx = crate::icons::test_context();
        let mut pick = None;
        let at = egui::pos2(50., 30.);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]] {
            let input = eframe::egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let (_, resp) = ui.allocate_exact_size(egui::vec2(300., 52.), egui::Sense::click());
                room_menu(egui::Popup::context_menu(&resp), &room, false, false, None, &None, &mut pick, &matrix_desktop::DARK);
            });
            out.textures_delta.clear();
        }
        assert!(egui::Popup::is_any_open(&ctx));
    }

    /// The menu of a room's own window has no «Open in new window»; the list's and the main header's keep it.
    #[test]
    fn the_window_menu_has_no_open_in_new_window() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        fn texts(shape: &egui::epaint::Shape, into: &mut String) {
            match shape {
                egui::epaint::Shape::Text(t) => into.push_str(t.galley.text()),
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| texts(s, into)),
                _ => {}
            }
        }
        fn has_open(window: bool) -> bool {
            let room = matrix_desktop::SidebarRoom { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") }, name: "a".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
            let ctx = crate::icons::test_context();
            let (mut pick, mut text) = (None, String::new());
            let at = egui::pos2(50., 30.);
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: Default::default() };
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![], vec![]] {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.))), events, ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    let (_, resp) = ui.allocate_exact_size(egui::vec2(300., 52.), egui::Sense::click());
                    room_menu(egui::Popup::context_menu(&resp), &room, window, false, None, &None, &mut pick, &matrix_desktop::DARK);
                });
                out.textures_delta.clear();
                text.clear();
                out.shapes.iter().for_each(|c| texts(&c.shape, &mut text));
            }
            assert!(text.contains(&*matrix_desktop::i18n::t("Leave")), "the menu is open");
            text.contains(&*matrix_desktop::i18n::t("Open in new window"))
        }
        assert!(has_open(false) && !has_open(true));
    }

    /// The «Leave» entry of the room menu, clicked, asks to leave (the modal's own start; `session.rs` tests what follows).
    #[test]
    fn the_leave_entry_of_the_room_menu_asks_to_leave() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        fn texts(shape: &egui::epaint::Shape, into: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::epaint::Shape::Text(t) => into.push((t.galley.text().to_owned(), t.pos + t.galley.rect.center().to_vec2())),
                egui::epaint::Shape::Vec(v) => v.iter().for_each(|s| texts(s, into)),
                _ => {}
            }
        }
        let room = matrix_desktop::SidebarRoom { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") }, name: "a".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
        let ctx = crate::icons::test_context();
        let (mut pick, mut action, mut found) = (None, None, Vec::new());
        let at = egui::pos2(50., 30.);
        let button = |pos, b, pressed| egui::Event::PointerButton { pos, button: b, pressed, modifiers: Default::default() };
        let (secondary, primary) = (egui::PointerButton::Secondary, egui::PointerButton::Primary);
        let mut step = |events: Vec<egui::Event>, found: &mut Vec<(String, egui::Pos2)>, action: &mut Option<crate::session::RoomAction>| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let (_, resp) = ui.allocate_exact_size(egui::vec2(300., 52.), egui::Sense::click());
                *action = action.take().or(room_menu(egui::Popup::context_menu(&resp), &room, false, false, None, &None, &mut pick, &matrix_desktop::DARK));
            });
            found.clear();
            out.shapes.iter().for_each(|c| texts(&c.shape, found));
            out.textures_delta.clear();
        };
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(at, secondary, true)], vec![button(at, secondary, false)], vec![], vec![]] { step(events, &mut found, &mut action); }
        let top = found.iter().filter(|(t, _)| t.chars().count() > 1).min_by(|a, b| a.1.y.total_cmp(&b.1.y)).unwrap();
        assert!(top.0.ends_with(&*matrix_desktop::i18n::t("Media, files and links")), "the first entry is the gallery: {found:?}");
        let go = found.iter().find(|(t, _)| t.ends_with(&*matrix_desktop::i18n::t("Leave"))).unwrap_or_else(|| panic!("the menu has «Leave»: {found:?}")).1;
        for events in [vec![egui::Event::PointerMoved(go)], vec![button(go, primary, true)], vec![button(go, primary, false)], vec![]] { step(events, &mut found, &mut action); }
        assert!(matches!(action, Some(crate::session::RoomAction::Leave)));
    }

    /// On touch a long press on a row opens the same room menu as the right click, in tall rows; its release does not open the room.
    #[test]
    fn long_press_on_a_row_opens_the_menu_and_not_the_room() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        crate::mobile::FORCE_TOUCH.set(true);
        let room = matrix_desktop::SidebarRoom { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") }, name: "a".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
        let ctx = crate::icons::test_context();
        let (mut pick, mut opened, mut swallowed, mut open_after_each_frame) = (None, false, false, Vec::new());
        let at = egui::pos2(50., 30.);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // (time, events): down, still, held past the threshold, lifted.
        for (time, events) in [(0., vec![egui::Event::PointerMoved(at), button(true)]), (0.1, vec![]), (0.5, vec![]), (0.6, vec![button(false)]), (0.7, vec![])] {
            let input = egui::RawInput { time: Some(time), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                // From the long press on the list moves (a sync reorders the rows): the row has another place, so another automatic id.
                if time > 0.5 { ui.allocate_exact_size(egui::vec2(1., 1.), egui::Sense::click()); }
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(300., 52.), egui::Sense::click());
                let (press, swallow) = (crate::touch_menu::long_press(ui.ctx()), released_after_press(ui.ctx()));
                swallowed |= swallow;
                let long = pressed_here(ui, rect, press);
                opened |= resp.clicked() && !swallow;
                room_menu(row_popup(&resp, long, &room.scope), &room, false, false, None, &None, &mut pick, &matrix_desktop::DARK);
            });
            out.textures_delta.clear();
            open_after_each_frame.push(egui::Popup::is_any_open(&ctx));
        }
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(open_after_each_frame.iter().skip(2).all(|o| *o), "the menu stays open from the long press on, also in the frame of the release and when the row moves: {open_after_each_frame:?}");
        assert!(egui::Popup::is_any_open(&ctx), "the long press opens the room menu");
        assert!(!opened && swallowed, "and the release of the finger is kept from opening the room");
    }

    /// On touch (iPad with a mouse or trackpad) a real right click opens the menu; a finger held 0.8 s opens it once, by our long press.
    #[test]
    fn on_touch_a_right_click_opens_the_menu_and_a_held_finger_is_not_a_second_open() {
        crate::mobile::FORCE_TOUCH.set(true);
        let p = egui::pos2(100., 100.);
        let mut pad = chat_pad();
        pad.frame(0.016, vec![egui::Event::PointerMoved(p)]);
        pad.frame(0.016, vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Secondary, pressed: true, modifiers: Default::default() }]);
        pad.frame(0.016, vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Secondary, pressed: false, modifiers: Default::default() }]);
        assert!(pad.seen.menu.get(), "the right click opens the menu on touch");
        // The finger case: our long press opens it at HOLD (0.5 s); egui's own `long_touched` comes at 0.8 s and must change nothing.
        let mut pad = chat_pad();
        let opened_at = std::cell::Cell::new(None::<usize>);
        pad.down(p);
        for n in 0..60 {
            pad.wait(0.016);
            if pad.seen.menu.get() && opened_at.get().is_none() { opened_at.set(Some(n)); }
        }
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(pad.seen.menu.get() && opened_at.get().is_some_and(|n| (n as f64) * 0.016 < 0.7), "open once by our long press, before egui's 0.8 s: {:?}", opened_at.get());
    }

    /// A pad of chat rows drawn the way the list draws them: tap to open, long press for the menu, the release of a long press swallowed.
    fn chat_pad() -> crate::touch_list::pad::Pad {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        let mut room = matrix_desktop::SidebarRoom { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") }, name: "a".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
        let mut pick = None;
        crate::touch_list::pad::Pad::new(move |ui, range, seen| {
            let (press, swallow) = (crate::touch_menu::long_press(ui.ctx()), released_after_press(ui.ctx()));
            for i in range {
                room.scope.room_id = RoomId::new(format!("!{i}:x")); // every row its own room: the menu id is the room's
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), crate::touch_list::pad::ROW_H), egui::Sense::click());
                let long = pressed_here(ui, rect, press);
                seen.tapped.set(seen.tapped.get() | (crate::touch_list::tapped(&resp) && !swallow));
                room_menu(row_popup(&resp, long, &room.scope), &room, false, false, None, &None, &mut pick, &matrix_desktop::DARK);
            }
            seen.menu.set(egui::Popup::is_any_open(ui.ctx()));
        })
    }

    #[test]
    fn chat_row_still_tap_opens_without_the_menu() {
        let mut pad = chat_pad();
        let p = egui::pos2(100., 100.);
        pad.down(p);
        pad.wait(0.1);
        pad.up(p);
        assert!(pad.seen.tapped.get() && !pad.seen.menu.get());
    }

    #[test]
    fn chat_row_long_press_opens_the_menu_and_the_release_opens_no_chat() {
        let mut pad = chat_pad();
        let p = egui::pos2(100., 100.);
        pad.down(p);
        pad.wait(crate::touch_menu::HOLD + 0.1);
        assert!(pad.seen.menu.get(), "the menu opens while the finger is still down");
        pad.up(p);
        assert!(!pad.seen.tapped.get(), "the release does not open the chat");
    }

    #[test]
    fn chat_row_tap_that_closes_the_menu_opens_no_other_chat() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        let mut room = matrix_desktop::SidebarRoom { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") }, name: "a".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
        let mut pick = None;
        let first = std::cell::Cell::new(true);
        // The menu of the first row is open, the finger of its long press already lifted.
        let mut pad = crate::touch_list::pad::Pad::new(move |ui, range, seen| {
            let swallow = released_after_press(ui.ctx());
            for i in range {
                room.scope.room_id = RoomId::new(format!("!{i}:x"));
                let (_, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), crate::touch_list::pad::ROW_H), egui::Sense::click());
                seen.tapped.set(seen.tapped.get() | (crate::touch_list::tapped(&resp) && !swallow));
                room_menu(row_popup(&resp, i == 0 && first.replace(false), &room.scope), &room, false, false, None, &None, &mut pick, &matrix_desktop::DARK);
            }
            seen.menu.set(egui::Popup::is_any_open(ui.ctx()));
        });
        pad.wait(0.1);
        let q = egui::pos2(100., 300.); // another row, outside the menu
        pad.down(q);
        pad.wait(0.1);
        pad.up(q);
        pad.wait(0.1);
        assert!(!pad.seen.tapped.get(), "the tap that closes the menu opens no chat");
    }

    #[test]
    fn chat_row_movement_cancels_the_long_press_and_scrolls_without_opening() {
        let mut pad = chat_pad();
        let p = egui::pos2(100., 300.);
        pad.down(p);
        pad.wait(0.1);
        pad.drag(p, p - egui::vec2(0., 20.), 4); // leaves the slop before the hold completes
        pad.wait(crate::touch_menu::HOLD + 0.2);
        pad.up(p - egui::vec2(0., 20.));
        assert!(!pad.seen.menu.get() && !pad.seen.tapped.get());
        assert!(pad.offset > 0.);
    }

    #[test]
    fn chat_row_touch_that_catches_a_fling_opens_neither_chat_nor_menu() {
        let mut pad = chat_pad();
        pad.fling();
        let q = egui::pos2(100., 100.);
        pad.down(q);
        pad.wait(1.); // past egui's own long press (0.8 s), which must not open the menu either
        assert!(!pad.seen.menu.get(), "no menu while the finger is held");
        pad.up(q);
        assert!(!pad.seen.menu.get() && !pad.seen.tapped.get());
    }

    /// With the room menu open, a tap on another row only closes the menu: it must not also open that chat.
    #[test]
    fn tap_outside_the_open_menu_does_not_open_the_row_below() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        crate::mobile::FORCE_TOUCH.set(true);
        let room = matrix_desktop::SidebarRoom { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") }, name: "a".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
        let ctx = crate::icons::test_context();
        let (mut pick, mut opened_second) = (None, false);
        let (first, second) = (egui::pos2(50., 30.), egui::pos2(50., 90.));
        let button = |at, pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // down on the first row, held past the threshold, lifted; then a full tap on the second row.
        let script = [(0., vec![egui::Event::PointerMoved(first), button(first, true)]), (0.5, vec![]), (0.6, vec![button(first, false)]), (0.8, vec![egui::Event::PointerMoved(second)]), (0.9, vec![button(second, true)]), (1.0, vec![button(second, false)]), (1.1, vec![])];
        for (time, events) in script {
            let input = egui::RawInput { time: Some(time), screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let (r1, resp1) = ui.allocate_exact_size(egui::vec2(300., 52.), egui::Sense::click());
                let (_, resp2) = ui.allocate_exact_size(egui::vec2(300., 52.), egui::Sense::click());
                let (press, swallow) = (crate::touch_menu::long_press(ui.ctx()), released_after_press(ui.ctx()));
                let long = pressed_here(ui, r1, press);
                if time > 0.7 { opened_second |= resp2.clicked() && !swallow; }
                room_menu(row_popup(&resp1, long, &room.scope), &room, false, false, None, &None, &mut pick, &matrix_desktop::DARK);
            });
            out.textures_delta.clear();
        }
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(!opened_second, "the tap that closes the menu must not open the chat under it");
    }

    /// The room header ends in «⋮» (a menu button of at least 44 pt) and has no bell; the menu behind it is the room menu.
    #[test]
    fn header_has_the_three_dots_and_no_bell() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        crate::mobile::FORCE_TOUCH.set(true);
        let room = matrix_desktop::SidebarRoom { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") }, name: "a".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
        let ctx = crate::icons::test_context();
        let (mut pick, mut size) = (None, egui::Vec2::ZERO);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            header_button(ui, &room, false, false, None, &None, &mut pick, &matrix_desktop::DARK);
            size = ui.min_rect().size();
        });
        out.textures_delta.clear();
        crate::mobile::FORCE_TOUCH.set(false);
        let glyphs: String = out.shapes.iter().filter_map(|s| match &s.shape { egui::epaint::Shape::Text(t) => Some(t.galley.text().to_owned()), _ => None }).collect();
        assert!(glyphs.contains(crate::icons::Icon::DotsThreeVertical.ch()), "«⋮» is drawn");
        assert!(!glyphs.contains(crate::icons::Icon::Bell.ch()) && !glyphs.contains(crate::icons::Icon::BellSlash.ch()), "no bell in the header");
        assert!(size.x >= 44. && size.y >= 44., "touch target {size:?}");
    }

    /// The sequence as the device sends it: the menu of the first row is opened (long press; right click on desktop), the finger lifts,
    /// then a press and a release land on another row, outside the menu. Returns (a chat opened, the menu is still open).
    fn tap_outside_the_menu(touch: bool, one_frame: bool) -> (bool, bool) {
        use egui::{Event, PointerButton};
        let mut pad = chat_pad();
        crate::mobile::FORCE_TOUCH.set(touch);
        let button = |pos, button, pressed| Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        let p = egui::pos2(100., 20.);
        if touch {
            pad.down(p);
            pad.wait(crate::touch_menu::HOLD + 0.1);
            pad.up(p);
        } else {
            pad.frame(0.016, vec![Event::PointerMoved(p)]);
            pad.frame(0.016, vec![button(p, PointerButton::Secondary, true)]);
            pad.frame(0.016, vec![button(p, PointerButton::Secondary, false)]);
        }
        pad.wait(0.3);
        assert!(pad.seen.menu.get() && !pad.seen.tapped.get(), "the menu is open and no chat opened yet (touch {touch})");
        let q = (1..9).map(|k| egui::pos2(20., 20. + pad::ROW_H * k as f32)).find(|q| pad.ctx.layer_id_at(*q).is_some_and(|l| l.order == egui::Order::Background)).expect("a row the menu does not cover");
        pad.frame(0.016, vec![Event::PointerMoved(q)]);
        if one_frame {
            pad.frame(0.016, vec![button(q, PointerButton::Primary, true), button(q, PointerButton::Primary, false)]);
        } else {
            pad.frame(0.016, vec![button(q, PointerButton::Primary, true)]);
            pad.wait(0.12);
            pad.frame(0.016, vec![button(q, PointerButton::Primary, false)]);
        }
        pad.wait(0.1);
        let seen = (pad.seen.tapped.get(), pad.seen.menu.get());
        crate::mobile::FORCE_TOUCH.set(false);
        seen
    }

    /// A tap outside the open room menu only closes it, on the phone and on desktop, with a 120 ms tap and with press and release in one frame.
    #[test]
    fn tap_outside_the_menu_closes_it_and_opens_no_chat() {
        let cases = [(true, false), (true, true), (false, false), (false, true)];
        let seen: Vec<_> = cases.iter().map(|(touch, one_frame)| tap_outside_the_menu(*touch, *one_frame)).collect();
        assert_eq!(seen, [(false, false); 4], "(chat opened, menu open) for (touch, one frame) = {cases:?}");
    }

    #[test]
    fn a_space_without_the_right_gives_no_menu_entry() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        use matrix_engine::operations::{SpaceChoices, SpaceRef};
        let space = |id: &str, editable| SpaceRef { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) }, name: id.to_owned(), editable };
        let choices = SpaceChoices { addable: vec![space("!a:x", true)], containing: vec![space("!b:x", true), space("!c:x", false)] };
        let (add, remove) = super::space_entries(&choices);
        assert!(add);
        assert_eq!(remove.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["!b:x"]);
        let choices = SpaceChoices { addable: Vec::new(), containing: vec![space("!c:x", false)] };
        let (add, remove) = super::space_entries(&choices);
        assert!(!add && remove.is_empty());
    }
}

#[cfg(test)]
mod badge_tests {
    use super::*;
    use eframe::egui::epaint::{CircleShape, Shape};

    fn circles(shape: &Shape, into: &mut Vec<CircleShape>) {
        match shape {
            Shape::Circle(c) => into.push(*c),
            Shape::Vec(v) => v.iter().for_each(|s| circles(s, into)),
            _ => {}
        }
    }

    /// Paints one row and returns (dot ring, dot, account ring) as drawn; the account ring is the 10 pt circle.
    fn painted(account: bool, selected: bool) -> (Vec<CircleShape>, Color32) {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        let room = matrix_desktop::SidebarRoom { scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") }, name: "a".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
        let mark = AccountMark { avatar: crate::avatar::Avatar::Missing, initial: "A".into(), name: "A".into() };
        let t = &matrix_desktop::DARK;
        let ctx = crate::icons::test_context();
        let (mut found, mut ring) = (Vec::new(), Color32::PLACEHOLDER);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(300., 52.), egui::Sense::click());
            ring = if selected { rgb(t.selected) } else { crate::list_fill(t) };
            paint_row(ui, rect, &resp, &room, egui::Id::new("m"), &Default::default(), selected, account.then_some(&mark), (None, true), t);
        });
        out.shapes.iter().for_each(|c| circles(&c.shape, &mut found));
        out.textures_delta.clear();
        (found, ring)
    }

    fn dist(a: egui::Pos2, b: egui::Pos2) -> f32 { (a - b).length() }

    #[test]
    fn dot_and_account_mark_do_not_overlap() {
        for selected in [false, true] {
            let (c, ring) = painted(true, selected);
            let dot = c.iter().find(|s| s.radius == 5. && s.fill == rgb(ONLINE)).expect("the dot is drawn");
            let mark = c.iter().find(|s| s.radius == 10.).expect("the account mark is drawn");
            let dot_ring = c.iter().find(|s| s.radius == 7.).expect("the dot has its ring");
            assert!(dist(dot.center, mark.center) > dot_ring.radius + mark.radius, "dot {:?} touches mark {:?}", dot.center, mark.center);
            assert!(mark.center.y < dot.center.y && mark.center.x > 36., "the mark sits in the top-right quadrant of the avatar, the dot below it");
            assert!(mark.center.y - mark.radius > 0., "the mark clears the row's top edge");
            assert!(mark.center.x + mark.radius < 68., "the mark clears the name");
            assert_eq!(dot_ring.fill, ring, "the ring has the row colour");
        }
    }

    #[test]
    fn the_dot_stays_bottom_right_with_or_without_account() {
        let (c, _) = painted(false, false);
        assert!(c.iter().all(|s| s.radius != 10.));
        let dot = c.iter().find(|s| s.radius == 5.).unwrap();
        assert_eq!((dot.center.x, dot.center.y), (50., 26. + 14.));
        let (c, _) = painted(true, false);
        let with = c.iter().find(|s| s.radius == 5.).unwrap();
        assert_eq!(with.center, dot.center);
    }

    #[test]
    fn rtl_mirrors_both_spots() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 52.));
        let (dot, mark) = badge_spots(rect, false);
        let (rdot, rmark) = badge_spots(rect, true);
        assert_eq!((rdot.x, rmark.x), (300. - dot.x, 300. - mark.x));
        assert_eq!((rdot.y, rmark.y), (dot.y, mark.y));
        assert!(mark.y < dot.y);
    }
}
