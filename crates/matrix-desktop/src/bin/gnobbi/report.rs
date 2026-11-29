//! «Report» on someone else's message: reason (optional), «ignore this user too», send.
use crate::list::rgb;
use eframe::egui::{self, Align2};
use matrix_desktop::{DesignTokens, i18n};
use matrix_domain::RoomScope;

pub struct Dialog {
    pub scope: RoomScope,
    pub event: String,
    pub sender: String,
    pub reason: String,
    pub ignore: bool,
    pub busy: bool,
    pub error: Option<&'static str>,
}

impl Dialog {
    pub fn new(scope: RoomScope, event: String, sender: String) -> Self {
        Self { scope, event, sender, reason: String::new(), ignore: false, busy: false, error: None }
    }
}

pub fn window(ctx: &egui::Context, s: &mut crate::session::Session, t: &DesignTokens) {
    let Some(d) = &mut s.report else { return };
    let (mut send, mut cancel) = (false, false);
    egui::Window::new(i18n::t("Report")).id(egui::Id::new("report-dialog")).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, [0., 0.]).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.set_width(crate::dir::fit(ui, 340.));
        ui.add_enabled_ui(!d.busy, |ui| {
            ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(&mut d.reason).hint_text(i18n::t("Reason")));
            ui.checkbox(&mut d.ignore, i18n::t("Also ignore this user"));
        });
        if let Some(e) = d.error {
            ui.colored_label(rgb(t.error), e);
        }
        ui.add_space(8.);
        ui.horizontal(|ui| {
            if d.busy {
                ui.spinner();
                return;
            }
            send = ui.button(i18n::t("Send")).clicked();
            cancel = ui.button(i18n::t("Cancel")).clicked();
        });
    }));
    if cancel {
        s.report = None;
    } else if send {
        s.send_report();
    }
}
