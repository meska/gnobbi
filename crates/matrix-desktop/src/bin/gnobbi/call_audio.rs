//! The «Calls» page of the settings. Only what really does something is shown: a phone
//! picks the devices and processes the sound itself (iOS does it in hardware, and Android is not
//! verified), so there only the bitrate is chosen.
use crate::settings::{choice, choice_cut, switch};
use eframe::egui;
use matrix_desktop::call::AudioSettings;
use matrix_desktop::{AppDirs, DesignTokens, Preferences, i18n};
use matrix_domain::call::{CALL_KBPS, CALL_VOLUME_MAX};

/// Draws the page; returns the new preferences when something changed (already saved).
pub fn page(ctx: &egui::Context, rail: &mut crate::rail::State, prefs: &Preferences, dirs: Option<&AppDirs>, t: &DesignTokens) -> Option<Preferences> {
    let mut p = prefs.clone();
    let (mut changed, mut back) = (false, false);
    let mut test = false;
    // On a phone this page stays under the test that slides over it.
    let shown = rail.call_audio || (crate::layout::compact(ctx) && rail.call_test_open);
    let closed = crate::rail::drawer_back(ctx, rail.panel, "call-audio-drawer", i18n::t("Calls"), shown, t, Some(&mut back), |ui, rect| {
        crate::settings::page_body(ui, rect, |ui| {
            changed = crate::calls::settings(ui, &mut p, t);
            changed |= show(ui, &mut p, t);
            test = crate::settings::nav_row(ui, i18n::t("Call test"), crate::icons::Icon::Phone, t).clicked();
        });
    });
    if test {
        rail.set_call_test(true);
    } else if back {
        rail.set_settings(true);
    } else if closed {
        rail.call_audio = false;
    }
    if !changed {
        return None;
    }
    crate::settings::persist(dirs, &p);
    Some(p)
}

/// `true` when a choice changed.
fn show(ui: &mut egui::Ui, p: &mut Preferences, t: &DesignTokens) -> bool {
    let phone = cfg!(any(target_os = "ios", target_os = "android"));
    let a = &mut p.call_audio;
    let mut changed = false;
    if !phone {
        changed |= device(ui, i18n::t("Microphone"), &mut a.microphone, |d| d.0);
        changed |= volume(ui, i18n::t("Input volume"), &mut a.input_volume);
        changed |= device(ui, i18n::t("Speaker"), &mut a.speaker, |d| d.1);
        changed |= volume(ui, i18n::t("Output volume"), &mut a.output_volume);
        changed |= processing(ui, a, t);
    }
    let label = |kbps: u32| format!("{kbps} kbit/s");
    choice(ui, i18n::t("Audio quality"), &label(a.kbps), |ui| {
        for kbps in CALL_KBPS {
            changed |= crate::choice_sheet::value(ui, &mut a.kbps, kbps, label(kbps)).changed();
        }
    });
    changed
}

/// A volume in percent: the label and, at the other end, its slider.
fn volume(ui: &mut egui::Ui, label: &str, value: &mut u16) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.set_min_height(crate::metrics::button());
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            let slider = ui.add(egui::Slider::new(value, 0..=CALL_VOLUME_MAX).step_by(5.).suffix("%").trailing_fill(true));
            changed = slider.changed();
            let text = crate::settings::wrapped_label(ui, label);
            slider.labelled_by(text.id);
        });
    });
    changed
}

fn processing(ui: &mut egui::Ui, a: &mut AudioSettings, t: &DesignTokens) -> bool {
    let mut changed = switch(ui, i18n::t("Echo cancellation"), &mut a.echo_cancellation, t);
    changed |= switch(ui, i18n::t("Noise suppression"), &mut a.noise_suppression, t);
    changed | switch(ui, i18n::t("Automatic gain"), &mut a.auto_gain, t)
}

type Devices = (Vec<String>, Vec<String>);

/// One device list: «Default» and what the system has, read when the list opens.
fn device(ui: &mut egui::Ui, label: &str, saved: &mut Option<String>, pick: fn(Devices) -> Vec<String>) -> bool {
    let mut changed = false;
    let shown = saved.clone().unwrap_or_else(|| i18n::t("Default").to_owned());
    choice_cut(ui, label, &shown, |ui| {
        let (id, pass) = (ui.scope_id().with("devices"), ui.ctx().cumulative_pass_nr());
        let cached = ui.data(|d| d.get_temp::<(u64, Vec<String>)>(id));
        // Asking the system takes a while: once per opening of the list.
        let names = match cached {
            Some((last, names)) if pass <= last + 1 => names,
            _ => pick(matrix_desktop::call::devices()),
        };
        ui.data_mut(|d| d.insert_temp(id, (pass, names.clone())));
        changed |= crate::choice_sheet::value(ui, saved, None, i18n::t("Default")).changed();
        for name in names {
            changed |= crate::choice_sheet::value(ui, saved, Some(name.clone()), name).changed();
        }
    });
    changed
}
