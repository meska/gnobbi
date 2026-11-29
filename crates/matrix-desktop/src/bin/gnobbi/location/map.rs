//! Desktop: the dialog with an OpenStreetMap map. A click chooses the point, the marker and its coordinates are the
//! preview, «Send» is the only way out that sends. The map starts from the system's position when one arrives (it is
//! then the chosen point, with its accuracy) and from a neutral world view otherwise. Tiles: the app's own store (`crate::tiles`,
//! shared with the bubbles: one client, a disk cache that obeys the server's cache headers), only the tiles in view, no prefetch.
use super::{Outcome, STATE, State, lock};
use crate::session::Session;
use eframe::egui;
use matrix_desktop::{SafeWebUrl, i18n};
use matrix_domain::Fix;
use std::cell::RefCell;
use walkers::{MapMemory, Position, lat_lon};

struct Dialog {
    memory: MapMemory,
    /// What the map is anchored to before the first drag.
    center: Position,
    picked: Option<Fix>,
}

thread_local! {
    static DIALOG: RefCell<Option<Dialog>> = const { RefCell::new(None) };
}

pub fn active() -> bool {
    DIALOG.with(|d| d.borrow().is_some())
}

pub fn open() {
    let mut memory = MapMemory::default();
    let center = lat_lon(20., 0.);
    let _ = memory.set_zoom(2.);
    memory.center_at(center);
    DIALOG.with(|d| *d.borrow_mut() = Some(Dialog { memory, center, picked: None }));
}

fn marker(ui: &egui::Ui, at: egui::Pos2, t: &matrix_desktop::DesignTokens) {
    ui.painter().circle_filled(at, 9., crate::list::rgb(t.accent));
    ui.painter().circle_stroke(at, 9., egui::Stroke::new(2., crate::list::rgb(t.on_accent)));
}

/// The page to open when the credit was clicked, if it was.
pub fn show(ctx: &egui::Context, s: &mut Session, t: &matrix_desktop::DesignTokens) -> Option<SafeWebUrl> {
    let mut send = None;
    let mut close = false;
    let mut link = None;
    DIALOG.with(|d| {
        let mut d = d.borrow_mut();
        let Some(dialog) = d.as_mut() else { return };
        let mut tiles = crate::tiles::Shared(ctx.clone());
        // The system answered: it is the starting point, unless the user already chose one.
        let reading = std::mem::replace(&mut *lock(&STATE), State::Idle);
        if let State::Done(Outcome::Fix(fix)) = reading
            && dialog.picked.is_none()
        {
            dialog.picked = Some(fix);
            dialog.center = lat_lon(fix.lat, fix.lon);
            dialog.memory.center_at(dialog.center);
            let _ = dialog.memory.set_zoom(15.);
        } else if reading == State::Reading {
            *lock(&STATE) = State::Reading;
        }
        let modal = egui::Modal::new(egui::Id::new("location-map")).show(ctx, |ui| crate::dir::scope(ui, |ui| {
            let width = crate::dir::fit(ui, 520.);
            ui.set_width(width);
            ui.heading(i18n::t("Location"));
            ui.allocate_ui(egui::vec2(width, (width * 0.6).min(340.)), |ui| {
                let picked = &mut dialog.picked;
                walkers::Map::new(Some(&mut tiles), &mut dialog.memory, dialog.center).show(ui, |ui, response, projector, _| {
                    if response.clicked()
                        && let Some(p) = response.interact_pointer_pos()
                    {
                        let at = projector.unproject(p.to_vec2());
                        // Outside ±180° (the map repeats) the click is ignored.
                        *picked = Fix::new(at.y(), at.x(), None).or(*picked);
                    }
                    if let Some(f) = picked {
                        marker(ui, projector.project(lat_lon(f.lat, f.lon)).to_pos2(), t);
                    }
                });
            });
            link = crate::tiles::credit(ui, 12.);
            if let Some(f) = dialog.picked {
                ui.label(f.body());
                if let Some(u) = f.accuracy {
                    ui.label(super::accuracy_label(u));
                }
            }
            let tall = egui::vec2(0., crate::metrics::button());
            ui.horizontal_wrapped(|ui| {
                close |= ui.add(egui::Button::new(i18n::t("Cancel")).min_size(tall)).clicked();
                let go = egui::Button::new(egui::RichText::new(i18n::t("Send")).color(crate::list::rgb(t.on_accent))).fill(crate::list::rgb(t.accent)).min_size(tall);
                if ui.add_enabled(dialog.picked.is_some(), go).clicked() {
                    send = dialog.picked;
                }
            });
        }));
        close |= modal.should_close();
        if send.is_some() || close {
            *d = None;
            *lock(&STATE) = State::Idle;
        }
    });
    if let Some(fix) = send {
        s.send_location(fix);
    }
    link
}
