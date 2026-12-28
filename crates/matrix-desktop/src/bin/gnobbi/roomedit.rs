//! «Modifica stanza»: name, topic and picture, limited to what the room's power levels allow.
use crate::session::{RoomEdit, Session};
use eframe::egui;
use matrix_desktop::{DesignTokens, i18n};

/// The picker only when the room's rule is one of its choices: a `restricted` room would lose its allow list on any pick.
fn pickable(a: &matrix_engine::operations::AccessInfo) -> bool {
    a.can_change && a.offered.contains(&a.current)
}

/// The form where it was asked: `here` is the separate window being drawn, `None` the main one.
pub fn window(ctx: &egui::Context, s: &mut Session, here: Option<&matrix_domain::RoomScope>, t: &DesignTokens) {
    let Some(e) = s.edit.as_ref().filter(|e| e.in_window.then_some(&e.scope) == here) else { return };
    let Some(room) = s.sidebar.rooms().iter().find(|r| r.scope == e.scope) else { return };
    let (rights, title) = (room.info.edit_rights, i18n::t(if room.info.is_space { "Edit space" } else { "Edit room" }));
    // The last right was taken away while the form was open.
    if !rights.any() {
        s.edit = None;
        return;
    }
    show(ctx, s, rights, title, t);
}

pub fn show(ctx: &egui::Context, s: &mut Session, rights: matrix_engine::EditRights, title: &str, t: &DesignTokens) {
    let (mut save, mut close, mut list) = (false, false, None);
    let Some(e): Option<&mut RoomEdit> = s.edit.as_mut() else { return };
    // A right lost while typing: the hidden field must not be saved.
    if !rights.name { e.name.clone_from(&e.original.0); }
    if !rights.topic { e.topic.clone_from(&e.original.1); }
    if !rights.avatar { e.avatar = None; }
    if !rights.access { if let Some(a) = &e.access { e.join.clone_from(&a.current); } }
    let closed = crate::dialog::show(ctx, "room-edit", title, egui::Order::Foreground, true, |ui| {
        if rights.name {
            ui.add(crate::metrics::line(&mut e.name).hint_text(i18n::t("Name")));
        }
        if rights.topic {
            ui.add(egui::TextEdit::multiline(&mut e.topic).hint_text(i18n::t("Topic")).desired_rows(3));
        }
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
        if let Some(a) = e.access.as_ref().filter(|a| rights.access && pickable(a)) {
            ui.horizontal_wrapped(|ui| {
                for rule in &a.offered {
                    let label = match rule.as_str() {
                        "public" => i18n::t_ctx("room_access", "Public"),
                        "knock" => i18n::t_ctx("room_access", "On request"),
                        _ => i18n::t_ctx("room_access", "Invite only"),
                    };
                    ui.selectable_value(&mut e.join, rule.clone(), label);
                }
            });
        }
        match e.visibility.as_ref().filter(|_| rights.access) {
            // Only a public room the user may change has the switch (the engine folds both into `can_change`).
            Some(Ok(v)) if v.can_change => {
                let mut on = v.listed;
                if ui.add_enabled_ui(!e.busy && !e.listing, |ui| crate::settings::switch(ui, i18n::t("Show in the public directory"), &mut on, t)).inner {
                    list = Some(on);
                }
            }
            // Not loaded yet. A missing endpoint (404/405) is an error like any other, shown below.
            Some(Ok(_)) | None => {}
            Some(Err(err)) => {
                ui.colored_label(ui.visuals().error_fg_color, i18n::t(if matches!(err, matrix_engine::operations::OperationError::Forbidden) { "Not allowed by the server" } else { "Operation failed, try again" }));
            }
        }
        if e.failed {
            ui.colored_label(ui.visuals().error_fg_color, i18n::t("Failed"));
        }
        ui.add_space(8.);
        let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), i18n::t("Save"), (true, !e.busy && !e.listing && (!rights.name || !e.name.trim().is_empty())), e.busy, crate::dialog::Tone::Primary(t));
        (close, save) = (no, yes.clicked());
    });
    close |= closed;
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
