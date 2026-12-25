//! «Modifica stanza»: name, topic and picture, limited to what the room's power levels allow.
use crate::session::{RoomEdit, Session};
use eframe::egui;
use matrix_desktop::i18n;

/// The picker only when the room's rule is one of its choices: a `restricted` room would lose its allow list on any pick.
fn pickable(a: &matrix_engine::operations::AccessInfo) -> bool {
    a.can_change && a.offered.contains(&a.current)
}

/// The form where it was asked: `here` is the separate window being drawn, `None` the main one.
pub fn window(ctx: &egui::Context, s: &mut Session, here: Option<&matrix_domain::RoomScope>) {
    let Some(e) = s.edit.as_ref().filter(|e| e.in_window.then_some(&e.scope) == here) else { return };
    let Some(room) = s.sidebar.rooms().iter().find(|r| r.scope == e.scope) else { return };
    let (rights, title) = (room.info.edit_rights, i18n::t(if room.info.is_space { "Edit space" } else { "Edit room" }));
    show(ctx, s, rights, title);
}

pub fn show(ctx: &egui::Context, s: &mut Session, rights: matrix_engine::EditRights, title: &str) {
    let (mut save, mut close, mut list) = (false, false, None);
    let Some(e): Option<&mut RoomEdit> = s.edit.as_mut() else { return };
    egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0., 0.]).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        ui.set_min_width(crate::dir::fit(ui, 320.));
        ui.add_enabled(rights.name, crate::metrics::line(&mut e.name).hint_text(i18n::t("Name")));
        ui.add_enabled(rights.topic, egui::TextEdit::multiline(&mut e.topic).hint_text(i18n::t("Topic")).desired_rows(3));
        if rights.avatar {
            if let Some(p) = &e.avatar {
                ui.label(i18n::t("Photo: {name}").replace("{name}", &p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
            }
            if ui.button(i18n::t("Choose photo…")).clicked() {
                crate::pick::start(ui.ctx(), i18n::t("Room photo"), true);
            }
            if let Some(p) = crate::pick::done(i18n::t("Room photo")) {
                e.avatar = Some(p);
            }
        }
        if let Some(a) = e.access.as_ref() {
            // Always shown; usable only when `pickable` (read-only without rights or for a rule the picker cannot show).
            let usable = pickable(a);
            ui.add_enabled_ui(usable, |ui| ui.horizontal_wrapped(|ui| {
                for rule in &a.offered {
                    let label = match rule.as_str() {
                        "public" => i18n::t_ctx("room_access", "Public"),
                        "knock" => i18n::t_ctx("room_access", "On request"),
                        _ => i18n::t_ctx("room_access", "Invite only"),
                    };
                    ui.selectable_value(&mut e.join, rule.clone(), label);
                }
            }));
        }
        match &e.visibility {
            Some(Ok(v)) => {
                let mut on = v.listed;
                // Enabled only for a public room the user may change (the engine already folds both into `can_change`).
                if ui.add_enabled(v.can_change && !e.busy && !e.listing, egui::Checkbox::new(&mut on, i18n::t("Show in the public directory"))).changed() {
                    list = Some(on);
                }
            }
            // Not loaded yet. A missing endpoint (404/405) is an error like any other, shown below.
            None => {}
            Some(Err(err)) => {
                ui.colored_label(ui.visuals().error_fg_color, i18n::t(if matches!(err, matrix_engine::operations::OperationError::Forbidden) { "Not allowed by the server" } else { "Operation failed, try again" }));
            }
        }
        if e.failed {
            ui.colored_label(ui.visuals().error_fg_color, i18n::t("Failed"));
        }
        ui.horizontal_wrapped(|ui| {
            save = ui.add_enabled(!e.busy && !e.listing && !e.name.trim().is_empty(), egui::Button::new(i18n::t("Save"))).clicked();
            close = ui.button(i18n::t("Cancel")).clicked();
        });
    }));
    if save {
        s.save_edit();
    }
    if let Some(on) = list {
        s.set_visibility(on);
    }
    if close {
        s.edit = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_engine::operations::AccessInfo;

    fn info(current: &str, can_change: bool) -> AccessInfo {
        AccessInfo { current: current.into(), offered: vec!["public".into(), "knock".into(), "invite".into()], can_change }
    }

    #[test]
    fn the_picker_is_offered_only_for_a_rule_it_can_show() {
        assert!(pickable(&info("knock", true)));
        assert!(!pickable(&info("knock", false)));
        assert!(!pickable(&info("restricted", true)));
        assert!(!pickable(&info("knock_restricted", true)));
    }
}
