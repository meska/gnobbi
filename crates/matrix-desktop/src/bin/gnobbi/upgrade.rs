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
    let current = s.sidebar.rooms().iter().find(|r| r.scope == d.scope).and_then(|r| r.info.room_version.as_deref());
    let versions = current.zip(s.recommended_version.as_deref());
    let (mut go, mut cancel) = (false, false);
    let modal = egui::Modal::new(egui::Id::new("upgrade-dialog")).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(16)).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.set_width(crate::dir::fit(ui, 340.) - 20.);
        ui.spacing_mut().item_spacing.y = 12.;
        ui.heading(i18n::t("Upgrade room version"));
        if let Some((from, to)) = versions {
            ui.horizontal(|ui| {
                ui.label(from);
                // The row runs from the reading side: the arrow follows it.
                ui.label(if crate::dir::rtl() { "←" } else { "→" });
                ui.label(to);
            });
        }
        if let Some(e) = d.error {
            ui.colored_label(rgb(t.error), e);
        }
        let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), i18n::t("Upgrade"), (!d.busy, !d.busy), d.busy, crate::dialog::Tone::Primary(t));
        (cancel, go) = (no, yes.clicked());
    }));
    cancel |= modal.should_close() && !d.busy;
    if cancel {
        s.upgrade = None;
    } else if go {
        s.send_upgrade();
    }
}
