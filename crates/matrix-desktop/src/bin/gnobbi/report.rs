//! «Report» on someone else's message (reason optional, «ignore this user too») or on a whole room (`event` is `None`, reason required).
use crate::list::rgb;
use eframe::egui;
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
    /// Opened from a separate window of `scope`: drawn there, not in the main window.
    pub in_window: bool,
}

impl Dialog {
    /// A room report needs a reason; a message report does not.
    pub fn can_send(&self) -> bool {
        !self.busy && (self.event.is_some() || !self.reason.trim().is_empty())
    }

    pub fn new(scope: RoomScope, event: Option<String>, sender: String) -> Self {
        Self { scope, event, sender, reason: String::new(), ignore: false, busy: false, error: None, in_window: false }
    }
}

/// `here`: the separate window being drawn, `None` for the main one.
pub fn window(ctx: &egui::Context, s: &mut crate::session::Session, here: Option<&RoomScope>, t: &DesignTokens) {
    let Some(d) = s.report.as_mut().filter(|d| d.in_window.then_some(&d.scope) == here) else { return };
    let (send, cancel) = body(ctx, d, t);
    if cancel {
        s.report = None;
    } else if send {
        s.send_report();
    }
}

/// The dialog alone: (send, cancel). A modal card like the confirmations: title, reason, the «ignore» switch, one error line, then
/// «Cancel» and the accent «Send» at the end edge. While sending everything is disabled and the buttons keep their place.
fn body(ctx: &egui::Context, d: &mut Dialog, t: &DesignTokens) -> (bool, bool) {
    let (mut send, mut cancel) = (false, false);
    let modal = egui::Modal::new(egui::Id::new("report-dialog")).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(16)).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.set_width(crate::dir::fit(ui, 340.) - 20.);
        ui.spacing_mut().item_spacing.y = 12.;
        ui.heading(i18n::t(if d.event.is_some() { "Report" } else { "Report room" }));
        ui.add_enabled_ui(!d.busy, |ui| {
            // A long reason wraps and scrolls inside the field: the card never outgrows a phone.
            let rows = ui.text_style_height(&egui::TextStyle::Body) * 5. + 16.;
            egui::ScrollArea::vertical().max_height(rows).show(ui, |ui| {
                ui.add(egui::TextEdit::multiline(&mut d.reason).hint_text(i18n::t("Reason")).desired_rows(2).desired_width(f32::INFINITY).horizontal_align(crate::dir::start()).margin(egui::Margin::symmetric(10, 8)));
            });
            if d.event.is_some() {
                crate::settings::switch(ui, i18n::t("Also ignore this user"), &mut d.ignore, t);
            }
        });
        if let Some(e) = d.error {
            ui.colored_label(rgb(t.error), e);
        }
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            let size = egui::vec2(96., crate::metrics::button());
            let go = egui::Button::new(egui::RichText::new(i18n::t("Send")).color(rgb(t.on_accent))).fill(rgb(t.accent)).min_size(size);
            send = ui.add_enabled(d.can_send(), go).clicked();
            cancel = ui.add_enabled(!d.busy, egui::Button::new(i18n::t("Cancel")).min_size(size)).clicked();
            if d.busy {
                ui.spinner();
            }
        });
    }));
    // Esc cancels; a click outside does not (it would throw away a typed reason).
    if modal.should_close() && !modal.backdrop_response.clicked() && !d.busy {
        cancel = true;
    }
    (send, cancel)
}

/// Debug builds, GNOBBI_EGUI_VIEW=report[-room][-text|-long|-busy|-error] or report-toast: the dialog (or the notice) alone, for screenshots without an account.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    thread_local!(static DEMO: std::cell::RefCell<Option<Dialog>> = const { std::cell::RefCell::new(None) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("report") else { return };
    if state == "-toast" {
        return crate::notice_toast(ctx, i18n::t("Report sent, user not ignored"));
    }
    DEMO.with_borrow_mut(|d| {
        let d = d.get_or_insert_with(|| {
            let scope = RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:x") };
            let mut d = Dialog::new(scope, (!state.contains("room")).then(|| "$e".to_owned()), "@u:x".to_owned());
            if !state.is_empty() && state != "-room" { d.reason = "Spam".to_owned(); }
            if state.ends_with("long") { d.reason = "Pubblicità ripetuta dello stesso negozio in ogni stanza, anche dopo due richiami degli amministratori".to_owned(); }
            d.ignore = state.ends_with("long");
            d.busy = state.ends_with("busy");
            if state.ends_with("error") { d.error = Some(i18n::t("Reporting is not supported by this server")); }
            d
        });
        body(ctx, d, t);
    });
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
