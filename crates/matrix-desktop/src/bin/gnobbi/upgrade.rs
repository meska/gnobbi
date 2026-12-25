//! «Upgrade room version»: the confirmation. One modal, title and two buttons; an error stays in it as one line.
use crate::list::rgb;
use eframe::egui;
use matrix_desktop::{DesignTokens, i18n};
use matrix_domain::RoomScope;

pub struct Dialog {
    pub scope: RoomScope,
    pub busy: bool,
    pub error: Option<&'static str>,
    /// Opened from a separate window of `scope`: drawn there, and the main window does not follow to the new room.
    pub in_window: bool,
}

/// `here`: the separate window being drawn, `None` for the main one.
pub fn window(ctx: &egui::Context, s: &mut crate::session::Session, here: Option<&RoomScope>, t: &DesignTokens) {
    let Some(d) = s.upgrade.as_mut().filter(|d| d.in_window.then_some(&d.scope) == here) else { return };
    let (mut go, mut cancel) = (false, false);
    let modal = egui::Modal::new(egui::Id::new("upgrade-dialog")).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(16)).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.set_width(crate::dir::fit(ui, 340.) - 20.);
        ui.spacing_mut().item_spacing.y = 12.;
        ui.heading(i18n::t("Upgrade room version"));
        if let Some(e) = d.error {
            ui.colored_label(rgb(t.error), e);
        }
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            let size = egui::vec2(96., crate::metrics::button());
            let ok = egui::Button::new(egui::RichText::new(i18n::t("Upgrade")).color(rgb(t.on_accent))).fill(rgb(t.accent)).min_size(size);
            go = ui.add_enabled(!d.busy, ok).clicked();
            cancel = ui.add_enabled(!d.busy, egui::Button::new(i18n::t("Cancel")).min_size(size)).clicked();
            if d.busy {
                ui.spinner();
            }
        });
    }));
    cancel |= modal.should_close() && !d.busy;
    if cancel {
        s.upgrade = None;
    } else if go {
        s.send_upgrade();
    }
}
