//! «Report» on someone else's message (reason optional, «ignore this user too») or on a whole room (`event` is `None`, reason required).
use crate::list::rgb;
use eframe::egui::{self, Align2};
use matrix_desktop::{DesignTokens, i18n};
use matrix_domain::RoomScope;

pub struct Dialog {
    pub scope: RoomScope,
    pub event: Option<String>,
    pub sender: String,
    pub reason: String,
    pub ignore: bool,
    pub busy: bool,
    pub error: Option<&'static str>,
}

impl Dialog {
    /// A room report needs a reason; a message report does not.
    pub fn can_send(&self) -> bool {
        !self.busy && (self.event.is_some() || !self.reason.trim().is_empty())
    }

    pub fn new(scope: RoomScope, event: Option<String>, sender: String) -> Self {
        Self { scope, event, sender, reason: String::new(), ignore: false, busy: false, error: None }
    }
}

pub fn window(ctx: &egui::Context, s: &mut crate::session::Session, t: &DesignTokens) {
    let Some(d) = &mut s.report else { return };
    let (mut send, mut cancel) = (false, false);
    egui::Window::new(i18n::t(if d.event.is_some() { "Report" } else { "Report room" })).id(egui::Id::new("report-dialog")).collapsible(false).resizable(false).anchor(Align2::CENTER_CENTER, [0., 0.]).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.set_width(crate::dir::fit(ui, 340.));
        ui.add_enabled_ui(!d.busy, |ui| {
            ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(&mut d.reason).hint_text(i18n::t("Reason")));
            if d.event.is_some() {
                ui.checkbox(&mut d.ignore, i18n::t("Also ignore this user"));
            }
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
            send = ui.add_enabled(d.can_send(), egui::Button::new(i18n::t("Send"))).clicked();
            cancel = ui.button(i18n::t("Cancel")).clicked();
        });
    }));
    if cancel {
        s.report = None;
    } else if send {
        s.send_report();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope() -> RoomScope {
        RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:x") }
    }
    #[test]
    fn a_room_report_needs_a_reason_a_message_report_does_not() {
        let mut room = Dialog::new(scope(), None, String::new());
        assert!(!room.can_send());
        room.reason = "  \n ".into();
        assert!(!room.can_send(), "blank is empty");
        room.reason = "spam".into();
        assert!(room.can_send());
        room.busy = true;
        assert!(!room.can_send());
        assert!(Dialog::new(scope(), Some("$e".into()), "@u:x".into()).can_send());
    }
}
