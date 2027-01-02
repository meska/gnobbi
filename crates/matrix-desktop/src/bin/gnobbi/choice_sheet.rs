//! One choice among a few: a drop-down on a desktop, on a phone a sheet from the bottom that reaches every entry.
use eframe::egui::{self, Align, Sense, Vec2};

/// The sheet that is up: its list, the frame it opened and the last one it was drawn.
#[derive(Clone, Copy)]
struct Open { list: egui::Id, since: u64, seen: u64 }

/// Set while the entries of a sheet are drawn: whether to bring the chosen one into view, and whether one was tapped.
#[derive(Clone, Copy, Default)]
struct Entries { reveal: bool, picked: bool }

fn open_id() -> egui::Id { egui::Id::new("choice-sheet") }
fn entries_id() -> egui::Id { egui::Id::new("choice-sheet-entries") }

/// A sheet is up: Esc (or back) is its own, what is under it stays.
pub fn is_open(ctx: &egui::Context) -> bool {
    let now = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<Open>(open_id())).is_some_and(|o| o.seen + 1 >= now)
}

#[cfg(test)]
pub fn pretend_open(ctx: &egui::Context) {
    let now = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(open_id(), Open { list: egui::Id::new("test"), since: now, seen: now }));
}

/// A phone, upright or on its side.
pub fn phone(ctx: &egui::Context) -> bool {
    crate::mobile::touch() && ctx.content_rect().size().min_elem() <= 600.
}

/// The closed list showing `selected`, `width` wide; `add` draws the entries with [`entry`] or [`value`].
/// `list` is the desktop drop-down, without value and width; `title` heads the sheet (none when empty).
pub fn show(ui: &mut egui::Ui, salt: &str, title: &str, selected: &str, width: f32, list: egui::ComboBox<'_>, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    if !phone(ui.ctx()) {
        return crate::metrics::clickable(list.selected_text(selected).width(width).show_ui(ui, add).response);
    }
    let list = ui.make_persistent_id(salt);
    let now = ui.ctx().cumulative_frame_nr();
    let response = closed(ui, selected, width);
    let mut open = ui.data(|d| d.get_temp::<Open>(open_id()));
    if response.clicked() {
        open = Some(Open { list, since: now, seen: now });
    }
    // A page that went away with its sheet up does not bring it back when it returns.
    let Some(mut sheet) = open.filter(|o| o.list == list) else { return response };
    let stale = sheet.seen + 1 < now;
    sheet.seen = now;
    if stale || up(ui, list, title, now < sheet.since + 3, add) {
        ui.data_mut(|d| d.remove::<Open>(open_id()));
        ui.ctx().request_repaint();
    } else {
        ui.data_mut(|d| d.insert_temp(open_id(), sheet));
    }
    response
}

const PAD: f32 = 12.;
const CARET: f32 = 16.;

/// The width of the phone's closed list that shows the whole of `selected`.
pub fn closed_width(ui: &egui::Ui, selected: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    ui.ctx().fonts_mut(|f| f.layout_no_wrap(selected.to_owned(), font, egui::Color32::WHITE).size().x) + 2. * PAD + 8. + CARET
}

/// The phone's closed list, as tall as a finger needs: the value and a caret on the far side.
/// `width` is not cut to the room offered: a measuring pass offers none.
fn closed(ui: &mut egui::Ui, selected: &str, width: f32) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let wide = width.min(ui.ctx().content_rect().width());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(wide, crate::metrics::button()), Sense::click());
    let visuals = *ui.style().interact(&resp);
    ui.painter().rect(rect, visuals.corner_radius, visuals.weak_bg_fill, visuals.bg_stroke, egui::StrokeKind::Inside);
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, visuals.corner_radius, ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
    let text = crate::list::one_line(ui, selected, font.size, visuals.text_color(), (wide - 2. * PAD - 8. - CARET).max(8.));
    let at = egui::pos2(rect.left() + PAD, rect.center().y - text.size().y / 2.);
    ui.painter().galley(crate::dir::place(rect, at, text.size().x), text, visuals.text_color());
    let caret = crate::dir::flip_pos(rect, egui::pos2(rect.right() - PAD - CARET / 2., rect.center().y));
    crate::icons::paint(ui.painter(), caret, crate::icons::Icon::CaretDown, false, CARET, visuals.text_color());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, ui.is_enabled(), selected));
    resp
}

/// Draws the sheet; true when it is to be closed (an entry, Esc or back, a tap outside).
fn up(ui: &mut egui::Ui, list: egui::Id, title: &str, reveal: bool, add: impl FnOnce(&mut egui::Ui)) -> bool {
    let ctx = ui.ctx().clone();
    let safe = ctx.content_rect();
    let id = list.with("sheet");
    // Above the dialog it was opened from.
    let order = ui.layer_id().order.max(egui::Order::Foreground);
    let area = egui::Area::new(id).kind(egui::UiKind::Modal).sense(Sense::hover()).order(order).pivot(egui::Align2::LEFT_BOTTOM).fixed_pos(safe.left_bottom());
    let frame = egui::Frame::NONE.fill(ui.visuals().window_fill).corner_radius(egui::CornerRadius { nw: 16, ne: 16, sw: 0, se: 0 });
    let modal = egui::Modal::new(id).area(area).frame(frame).show(&ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.set_width(safe.width());
        ui.spacing_mut().item_spacing.y = 0.;
        let (grip, _) = ui.allocate_exact_size(Vec2::new(safe.width(), 20.), Sense::hover());
        ui.painter().rect_filled(egui::Rect::from_center_size(grip.center(), Vec2::new(36., 4.)), 2., ui.visuals().widgets.noninteractive.bg_stroke.color);
        if !title.is_empty() {
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric(20, 8)).show(ui, |ui| ui.add(egui::Label::new(egui::RichText::new(title).heading()).truncate()));
        }
        // One row of the dimmed page stays above, to close by tapping it.
        let most = (safe.height() - 3. * crate::metrics::button()).max(crate::metrics::button());
        egui::ScrollArea::vertical().max_height(most).auto_shrink([false, true]).show(ui, |ui| {
            ui.style_mut().scroll_animation = egui::style::ScrollAnimation::none();
            ui.data_mut(|d| d.insert_temp(entries_id(), Entries { reveal, picked: false }));
            crate::dir::scope(ui, add);
        });
        ui.add_space(8.);
    }));
    let picked = ctx.data_mut(|d| d.remove_temp::<Entries>(entries_id())).is_some_and(|e| e.picked);
    if reveal {
        ctx.request_repaint();
    }
    picked || modal.should_close()
}

/// One entry of the list; `on` marks the chosen one.
pub fn entry(ui: &mut egui::Ui, on: bool, text: impl Into<String>) -> egui::Response {
    let text = text.into();
    let Some(state) = ui.data(|d| d.get_temp::<Entries>(entries_id())) else { return ui.selectable_label(on, text) };
    let resp = item(ui, on, &text);
    if on && state.reveal {
        resp.scroll_to_me(Some(Align::Center));
    }
    if resp.clicked() {
        ui.data_mut(|d| d.insert_temp(entries_id(), Entries { picked: true, ..state }));
    }
    resp
}

/// A finger-sized line with the check on the chosen one: the sheet's entry, and a page that is one list.
pub fn item(ui: &mut egui::Ui, on: bool, text: &str) -> egui::Response {
    const SIDE: f32 = 20.;
    let width = ui.available_width();
    let color = ui.visuals().text_color();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui.ctx().fonts_mut(|f| f.layout(text.to_owned(), font, color, (width - 3. * SIDE - 8.).max(20.)));
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, crate::metrics::button().max(galley.size().y + 16.)), Sense::click());
    if resp.is_pointer_button_down_on() || resp.has_focus() {
        ui.painter().rect_filled(rect, 0., ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let at = egui::pos2(rect.left() + SIDE, rect.center().y - galley.size().y / 2.);
    ui.painter().galley(crate::dir::place(rect, at, galley.size().x), galley, color);
    if on {
        let mark = crate::dir::flip_pos(rect, egui::pos2(rect.right() - SIDE - 8., rect.center().y));
        crate::icons::paint(ui.painter(), mark, crate::icons::Icon::Check, false, 18., ui.visuals().hyperlink_color);
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, text));
    resp
}

/// [`entry`] that writes `value` into `current` when tapped, as `selectable_value` does.
pub fn value<V: PartialEq>(ui: &mut egui::Ui, current: &mut V, value: V, text: impl Into<String>) -> egui::Response {
    let mut resp = entry(ui, *current == value, text);
    if resp.clicked() && *current != value {
        *current = value;
        resp.mark_changed();
    }
    resp
}
