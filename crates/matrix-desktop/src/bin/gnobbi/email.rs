//! «Email» page, opened from the settings: the confirmed addresses (each with «Remove», asked once), «Add email», and while an
//! address waits for its link: «I confirmed» (with the password) and «Send again». Only the look; the steps are the engine's `EmailFlow`.
use crate::list::rgb;
use eframe::egui::{self, RichText};
use matrix_desktop::{DesignTokens, email_error_line, i18n::t as tr};
use matrix_engine::{email_account::EmailView, verification::{DevicePassword, EmailCommand}};

/// What the user is typing or has asked; the password is wiped when dropped.
#[derive(Default)]
pub struct Fields {
    pub address: String,
    pub password: String,
    /// «Remove» was tapped on this address and waits for its confirmation.
    pub remove: Option<String>,
    /// The list was asked for since the page opened.
    pub asked: bool,
}

impl Fields {
    pub fn wipe(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.password);
        (self.address, self.remove, self.asked) = Default::default();
    }
}

impl Drop for Fields {
    fn drop(&mut self) {
        self.wipe();
    }
}

#[derive(Default)]
pub struct Out {
    pub closed: bool,
    pub back: bool,
    pub command: Option<EmailCommand>,
}

/// The page as a drawer beside the rail (`panel`), with «‹» back to the settings.
pub fn show(ctx: &egui::Context, panel: Option<egui::Rect>, shown: bool, f: &mut Fields, view: &EmailView, busy: bool, t: &DesignTokens) -> Out {
    let (mut back, mut command) = (false, None);
    let closed = crate::rail::drawer_back(ctx, panel, "email-drawer", tr("Email"), shown, t, Some(&mut back), |ui, rect| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| command = body(ui, f, view, busy, t));
            });
        });
    });
    Out { closed, back, command }
}

/// A full-width button; `primary` uses the accent.
fn button(ui: &mut egui::Ui, label: &str, primary: bool, enabled: bool, t: &DesignTokens) -> bool {
    let m = crate::metrics::get();
    let (fill, ink) = if primary && enabled { (rgb(t.accent), t.on_accent) } else { (rgb(t.input), if enabled { t.text } else { t.secondary }) };
    let b = egui::Button::new(RichText::new(label).color(rgb(ink))).fill(fill).corner_radius(egui::CornerRadius::same(m.radius.max(12.) as u8));
    ui.scope(|ui| {
        ui.visuals_mut().disabled_alpha = 1.;
        ui.add_enabled_ui(enabled, |ui| ui.add_sized([ui.available_width(), crate::metrics::button()], b)).inner
    }).inner.clicked()
}

fn field(ui: &mut egui::Ui, text: &mut String, label: &str, secret: bool, enabled: bool, t: &DesignTokens) -> bool {
    let m = crate::metrics::get();
    let v = ui.visuals_mut();
    v.extreme_bg_color = rgb(t.input);
    v.selection.stroke = egui::Stroke::new(2., rgb(t.accent));
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.bg_stroke = egui::Stroke::NONE;
        w.corner_radius = egui::CornerRadius::same(m.radius.max(12.) as u8);
    }
    let title = ui.label(RichText::new(label).size(m.secondary).color(rgb(t.secondary)));
    ui.add_space(m.gap / 2.);
    let purpose = if secret { egui::IMEPurpose::Password } else { egui::IMEPurpose::Terminal };
    let r = ui.add_enabled_ui(enabled, |ui| ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(text).password(secret).ime_purpose(purpose))).inner.labelled_by(title.id);
    ui.add_space(m.gap);
    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

/// The content alone: the command the user asked for in this frame, if any.
pub fn body(ui: &mut egui::Ui, f: &mut Fields, view: &EmailView, busy: bool, t: &DesignTokens) -> Option<EmailCommand> {
    use crate::icons::{self, Icon};
    let m = crate::metrics::get();
    let mut command = None;
    ui.add_space(m.gap);
    for address in &view.emails {
        let shown = RichText::new(address).color(rgb(t.text));
        let remove = crate::metrics::button_width(ui, tr("Remove"));
        if f.remove.as_deref() == Some(address) {
            ui.with_layout(crate::dir::col(), |ui| ui.add(egui::Label::new(shown).wrap()));
            let width = remove + ui.spacing().item_spacing.x + crate::metrics::button_width(ui, tr("Cancel"));
            // From the far end inwards: «Remove» reads first.
            crate::metrics::action_row(ui, tr("Remove this address?"), width, |ui| {
                if button(ui, tr("Cancel"), false, true, t) {
                    f.remove = None;
                }
                if button(ui, tr("Remove"), true, !busy, t) {
                    command = Some(EmailCommand::Remove(address.clone()));
                    f.remove = None;
                }
            });
        } else if crate::metrics::action_row(ui, shown, remove, |ui| button(ui, tr("Remove"), false, !busy, t)) {
            f.remove = Some(address.clone());
        }
        ui.add_space(m.gap);
    }
    if let Some(pending) = &view.pending {
        f.address.clear();
        ui.add(egui::Label::new(icons::with_label(Icon::Clock, &format!("{} · {pending}", tr("Waiting for confirmation")))).wrap());
        ui.add_space(m.gap);
        let enter = field(ui, &mut f.password, tr("Password"), true, !busy, t);
        let ready = !busy && !f.password.is_empty();
        if (button(ui, tr("I confirmed"), true, ready, t) || (enter && ready)) && ready {
            command = Some(EmailCommand::Confirm(DevicePassword::new(std::mem::take(&mut f.password))));
        }
        if button(ui, tr("Send again"), false, !busy, t) {
            command = Some(EmailCommand::Resend);
        }
        if button(ui, tr("Cancel"), false, !busy, t) {
            command = Some(EmailCommand::Cancel);
            f.password.clear();
        }
    } else {
        let enter = field(ui, &mut f.address, tr("Email address"), false, !busy, t);
        let ready = !busy && !f.address.trim().is_empty();
        if (button(ui, tr("Add email"), true, ready, t) || (enter && ready)) && ready {
            command = Some(EmailCommand::Add(f.address.clone()));
        }
    }
    // The one error line of the last step.
    if let Some(error) = view.error {
        ui.add_space(m.gap);
        ui.scope(|ui| {
            ui.visuals_mut().override_text_color = Some(rgb(t.error));
            ui.add(egui::Label::new(icons::with_label(Icon::WarningCircle, email_error_line(error))).wrap());
        });
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(f: &mut Fields, view: &EmailView, events: Vec<egui::Event>) -> Option<EmailCommand> {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), events, ..Default::default() };
        let mut command = None;
        let mut out = ctx.run_ui(input, |ui| command = body(ui, f, view, false, &matrix_desktop::LIGHT));
        out.textures_delta.clear();
        command
    }

    /// The address is typed exactly; the account password is a secret.
    #[test]
    fn keyboard_purposes_of_the_email_page() {
        use egui::IMEPurpose::{Password, Terminal};
        for (pending, expected) in [(None, Terminal), (Some("a@x.test".to_owned()), Password)] {
            let ctx = crate::exact_fields_tests::context();
            let (mut f, view) = (Fields::default(), EmailView { pending, ..Default::default() });
            let found = crate::exact_fields_tests::purposes(&ctx, |ui| { body(ui, &mut f, &view, false, &matrix_desktop::LIGHT); });
            assert_eq!(found, [expected]);
        }
    }

    /// No command without input; a pending address hides the address field and wipes what was typed.
    #[test]
    fn nothing_is_sent_without_a_tap_and_pending_clears_the_address() {
        let mut f = Fields::default();
        f.address = "a@x.test".into();
        assert!(frame(&mut f, &EmailView::default(), vec![]).is_none());
        let view = EmailView { pending: Some("a@x.test".into()), ..Default::default() };
        assert!(frame(&mut f, &view, vec![]).is_none());
        assert!(f.address.is_empty());
    }
}
