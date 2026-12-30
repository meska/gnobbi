//! The one dialog shape: a centred card in a wide window, a full page on a phone; «Cancel» before the action, on one 50/50 row.

use crate::list::rgb;
use eframe::egui::{self, RichText, Sense, Vec2};
use matrix_desktop::{DesignTokens, i18n};

const PAD: i8 = 16;
/// The card of a wide window, cut to the screen by `dir::fit`.
const CARD: f32 = 340.;
const PAGE: &str = "dialog-page-open";
const FOOT: &str = "dialog-foot";

/// True when the user closed it (X or Esc; only with `closable`). A click outside does not: it would throw away what was typed.
pub fn show(ctx: &egui::Context, id: &str, title: &str, order: egui::Order, closable: bool, body: impl FnOnce(&mut egui::Ui)) -> bool {
    window(ctx, id, title, None, order, closable, body)
}

/// [`show`] with the picture of the acting account before the title (windows that join or start a chat).
pub fn show_for(ctx: &egui::Context, id: &str, title: &str, account: (&crate::list::AccountMark, &DesignTokens), order: egui::Order, closable: bool, body: impl FnOnce(&mut egui::Ui)) -> bool {
    window(ctx, id, title, Some(account), order, closable, body)
}

/// Whether a phone page of this module was up this frame or the one before: what floats over the chat stays away.
pub fn page_open(ctx: &egui::Context) -> bool {
    let now = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<u64>(egui::Id::new(PAGE))).is_some_and(|at| at + 1 >= now)
}

fn window(ctx: &egui::Context, id: &str, title: &str, account: Option<(&crate::list::AccountMark, &DesignTokens)>, order: egui::Order, closable: bool, body: impl FnOnce(&mut egui::Ui)) -> bool {
    let id = egui::Id::new(id);
    let page = crate::layout::compact(ctx);
    let safe = ctx.content_rect();
    if page {
        let now = ctx.cumulative_frame_nr();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(PAGE), now));
    }
    // The keyboard is already out of the safe area (`mobile::Insets`): taking it off again cut the lists in half.
    let height = safe.height().max(120.);
    let (area, frame) = if page {
        (egui::Area::new(id).kind(egui::UiKind::Modal).sense(Sense::hover()).fixed_pos(safe.min), egui::Frame::NONE)
    } else {
        (egui::Modal::default_area(id), egui::Frame::popup(&ctx.global_style()).inner_margin(PAD))
    };
    let mut closed = false;
    let modal = egui::Modal::new(id).area(area.order(order)).frame(frame).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        let mut content = |ui: &mut egui::Ui, body: Box<dyn FnOnce(&mut egui::Ui) + '_>| {
            ui.horizontal(|ui| ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                if closable && !page && crate::info::close_icon(ui, i18n::t("Close")).clicked() {
                    closed = true;
                }
                ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
                    // Same way out as every other page (`page::head`): «‹» on a phone, the X on a card.
                    if closable && page && crate::icons::button(ui, crate::icons::Icon::CaretLeft, false, i18n::t("Back")).clicked() {
                        closed = true;
                    }
                    if let Some((a, t)) = account {
                        a.title(ui, t);
                    }
                    // A long single word («Wiederherstellungsschlüssel») takes the body size rather than breaking in two.
                    let m = crate::metrics::get();
                    let widest = title.split_whitespace().map(|w| ui.painter().layout_no_wrap(w.to_owned(), egui::FontId::proportional(m.title), egui::Color32::PLACEHOLDER).size().x).fold(0., f32::max);
                    let size = if widest > ui.available_width() { m.body } else { m.title };
                    ui.add(egui::Label::new(RichText::new(title).size(size).strong()).wrap())
                });
            }));
            ui.add_space(8.);
            let max = if page { ui.available_height() } else { (height - 120.).max(80.) };
            egui::ScrollArea::vertical().id_salt("dialog-body").max_height(max).min_scrolled_height(max).auto_shrink([false, !page]).show(ui, body);
        };
        if page {
            let all = ctx.viewport_rect();
            egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., ui.visuals().window_fill);
            let size = Vec2::new(safe.width(), height);
            ui.allocate_ui_with_layout(size, crate::dir::col(), |ui| {
                ui.set_min_size(size);
                egui::Frame::NONE.inner_margin(egui::Margin::symmetric(PAD, 8)).show(ui, |ui| {
                    ui.set_width(size.x - 2. * f32::from(PAD));
                    ui.set_height(size.y - 16.);
                    content(ui, Box::new(body));
                });
            });
        } else {
            ui.set_width(crate::dir::fit(ui, CARD));
            content(ui, Box::new(body));
        }
    }));
    closed || (closable && modal.should_close() && !modal.backdrop_response.clicked())
}

/// A dialog's list: it takes all the height left above [`foot`], never a pixel cap. A desktop card is as short as its rows.
pub fn list<R>(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let below = ui.data(|d| d.get_temp::<f32>(ui.id().with(FOOT))).unwrap_or(2. * crate::metrics::button());
    let max = (ui.available_height() - below - ui.spacing().item_spacing.y).max(crate::rows::ROW);
    let page = crate::layout::compact(ui.ctx());
    let area = egui::ScrollArea::vertical().max_height(max).min_scrolled_height(max).auto_shrink([false, !page]).show(ui, body);
    crate::touch_list::after(ui.ctx(), &area);
    area.inner
}

/// What sits under [`list`] in the same `ui`: measured, so the next frame's list leaves exactly its room.
pub fn foot<R>(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let top = ui.cursor().top();
    let out = body(ui);
    let (key, height) = (ui.id().with(FOOT), ui.min_rect().bottom() - top);
    if ui.data(|d| d.get_temp::<f32>(key)) != Some(height) {
        ui.data_mut(|d| d.insert_temp(key, height));
        ui.ctx().request_repaint();
    }
    out
}

#[derive(Clone, Copy)]
pub enum Tone<'a> {
    /// The accent fill.
    Primary(&'a DesignTokens),
    /// The error fill, for what cannot be undone.
    Danger,
}

/// `cancel` then `go`, equal width and button height; stacked full width (same order) when a label does not fit half the row.
/// `on` enables each; `busy` turns a spinner on `go`. Returns (cancel clicked, the response of `go`).
pub fn actions(ui: &mut egui::Ui, cancel: &str, go: &str, on: (bool, bool), busy: bool, tone: Tone) -> (bool, egui::Response) {
    let gap = ui.spacing().item_spacing.x;
    let half = ((ui.available_width() - gap) / 2.).floor();
    let font = egui::TextStyle::Button.resolve(ui.style());
    let wide = |label: &str| ui.painter().layout_no_wrap(label.to_owned(), font.clone(), egui::Color32::PLACEHOLDER).size().x + 2. * ui.spacing().button_padding.x > half;
    let stacked = wide(cancel) || wide(go);
    let size = Vec2::new(if stacked { ui.available_width() } else { half }, crate::metrics::button());
    // Text on the error fill is the surface colour: tests/mention_contrast.rs holds it at >=4.5:1 in every theme.
    let (ink, fill) = match tone {
        Tone::Primary(t) => (rgb(t.on_accent), rgb(t.accent)),
        Tone::Danger => (ui.visuals().window_fill, ui.visuals().error_fg_color),
    };
    let draw = |ui: &mut egui::Ui| {
        let no = ui.add_enabled_ui(on.0, |ui| ui.add_sized(size, egui::Button::new(cancel).wrap())).inner.clicked();
        let yes = ui.add_enabled_ui(on.1, |ui| ui.add_sized(size, egui::Button::new(RichText::new(go).color(ink)).fill(fill).wrap())).inner;
        if busy {
            let at = crate::dir::flip_pos(yes.rect, egui::pos2(yes.rect.left() + 16., yes.rect.center().y));
            egui::Spinner::new().color(ink).paint_at(ui, egui::Rect::from_center_size(at, Vec2::splat(16.)));
        }
        (no, yes)
    };
    if stacked { ui.vertical(draw).inner } else { ui.horizontal(draw).inner }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &egui::Context, width: f32, events: Vec<egui::Event>, closable: bool) -> (bool, Vec<egui::Rect>) {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.))), events, ..Default::default() };
        let (mut closed, mut rects) = (false, Vec::new());
        let mut out = ctx.run_ui(input, |ui| {
            closed = show(ui.ctx(), "d", "Öffentliche Räume entdecken", egui::Order::Foreground, closable, |ui| {
                let (no, yes) = actions(ui, "Abbrechen", "Hinzufügen", (true, true), false, Tone::Danger);
                let _ = no;
                rects.push(ui.min_rect());
                rects.push(yes.rect);
            });
        });
        out.textures_delta.clear();
        (closed, rects)
    }

    #[test]
    fn a_phone_dialog_is_a_page_and_a_wide_one_a_card() {
        for (width, page) in [(291., true), (436., true), (1280., false)] {
            let ctx = crate::icons::test_context();
            let mut rects = Vec::new();
            for _ in 0..4 {
                rects = frame(&ctx, width, vec![], true).1;
            }
            let inner = rects[rects.len() - 2];
            if page {
                assert!((inner.left() - 16.).abs() < 1. && (inner.width() - (width - 32.)).abs() < 2., "{width}: {inner:?}");
            } else {
                assert!((inner.width() - CARD).abs() < 1. && (inner.center().x - width / 2.).abs() < 2., "{width}: {inner:?}");
            }
            assert!(rects.iter().all(|r| r.left() >= 0. && r.right() <= width), "{width}: {rects:?}");
        }
    }

    #[test]
    fn a_dialog_has_the_closer_of_a_page() {
        for (width, want, gone) in [(436., "Back", "Close"), (1280., "Close", "Back")] {
            let bounds = crate::media_cards::probe::bounds(egui::vec2(width, 800.), |ui| {
                show(ui.ctx(), "d", "Title", egui::Order::Foreground, true, |_| {});
            });
            assert!(bounds.iter().any(|b| b.1 == want), "{width}: no {want}");
            assert!(!bounds.iter().any(|b| b.1 == gone), "{width}: {gone} too");
        }
    }

    #[test]
    fn escape_closes_only_a_closable_dialog() {
        for closable in [true, false] {
            let ctx = crate::icons::test_context();
            for _ in 0..3 {
                frame(&ctx, 436., vec![], closable);
            }
            let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
            assert_eq!(frame(&ctx, 436., vec![esc], closable).0, closable);
        }
    }

    #[test]
    fn a_phone_page_is_announced_to_what_floats_over_the_chat() {
        for (width, page) in [(436., true), (1280., false)] {
            let ctx = crate::icons::test_context();
            frame(&ctx, width, vec![], true);
            assert_eq!(page_open(&ctx), page, "{width}");
        }
    }
}
