//! The head of a page or card and the shell of the pages that float over the app, so they all close the same way.
use crate::icons::Icon;
use crate::list::rgb;
use eframe::egui::{self, Align, Vec2};
use matrix_desktop::{DesignTokens, i18n};

/// One column: «‹» before the title. Wide: an X (named `close`) at the end. `trailing` sits at the end too.
/// True when the «‹» or the X was clicked.
pub fn head(ui: &mut egui::Ui, title: &str, close: &str, t: &DesignTokens, trailing: impl FnOnce(&mut egui::Ui)) -> bool {
    head_for(ui, None, title, close, t, trailing)
}

/// [`head`] with the picture of the acting `account` before the title (windows that join or start a chat).
pub fn head_for(ui: &mut egui::Ui, account: Option<&crate::list::AccountMark>, title: &str, close: &str, t: &DesignTokens, trailing: impl FnOnce(&mut egui::Ui)) -> bool {
    let compact = crate::layout::compact(ui.ctx());
    let mut closed = false;
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), crate::metrics::button()), crate::dir::row(Align::Center), |ui| {
        if compact {
            closed = crate::icons::button(ui, Icon::CaretLeft, false, i18n::t("Back")).clicked();
        }
        ui.with_layout(crate::dir::row_rev(Align::Center), |ui| {
            if !compact {
                closed = crate::info::close_icon(ui, close).clicked();
            }
            trailing(ui);
            ui.with_layout(crate::dir::row(Align::Center), |ui| {
                if let Some(a) = account {
                    a.title(ui, t);
                }
                ui.add(egui::Label::new(egui::RichText::new(title).size(crate::metrics::get().title).strong().color(rgb(t.text))).truncate().selectable(false));
            });
        });
    });
    closed
}

/// One column: the whole screen. Wide: a centred card. True on Esc or a click outside the card.
pub fn show(ctx: &egui::Context, id: &'static str, t: &DesignTokens, body: impl FnOnce(&mut egui::Ui)) -> bool {
    let mut closed = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let margin = crate::metrics::PAGE_MARGIN;
    if crate::layout::compact(ctx) {
        let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
        let page = egui::Area::new(egui::Id::unique(id)).order(egui::Order::Foreground).fixed_pos(all.min).show(ctx, |ui| {
            // The bands outside the safe area too: the area's own painter is clipped to it.
            egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::list_fill(t));
            ui.allocate_rect(all, egui::Sense::click()); // nothing under the page gets the taps
            let inner = safe.shrink2(Vec2::new(f32::from(margin), 8.));
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inner));
            ui.set_clip_rect(safe);
            crate::dir::scope(&mut ui, body);
        });
        // The phone's composer is an overlay of the same order: the page stays over it. A menu of the page's own stays over the page.
        if !egui::Popup::is_any_open(ctx) {
            ctx.move_to_top(page.response.layer_id);
        }
    } else {
        let frame = egui::Frame::popup(&ctx.style_of(ctx.theme())).fill(rgb(t.surface)).stroke(egui::Stroke::NONE).corner_radius(12).inner_margin(egui::Margin::same(margin));
        let room = ctx.content_rect().height() - 2. * f32::from(margin) - 16.;
        closed |= egui::Modal::new(egui::Id::unique(id)).frame(frame).show(ctx, |ui| {
            // An area offers its content the size it had last frame: a card opened on one line would keep a later list that short.
            ui.set_max_height(room);
            crate::dir::scope(ui, body);
        }).should_close();
    }
    closed
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    /// One way to close: «‹» in one column, the X when wide.
    #[test]
    fn the_head_has_one_closer() {
        for (width, want, gone) in [(436., "Back", "Close page"), (1280., "Close page", "Back")] {
            let bounds = crate::media_cards::probe::bounds(egui::vec2(width, 400.), |ui| {
                super::head(ui, "Title", "Close page", &matrix_desktop::DARK, |_| {});
            });
            assert!(bounds.iter().any(|b| b.1 == want), "{width}: no {want}");
            assert!(!bounds.iter().any(|b| b.1 == gone), "{width}: {gone} too");
        }
    }
}
