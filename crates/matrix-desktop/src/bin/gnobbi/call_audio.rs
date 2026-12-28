//! The «Audio» block of the «Calls» settings. Only what really does something is shown: a phone
//! picks the devices and processes the sound itself (iOS does it in hardware, and Android is not
//! verified), so there only the bitrate is chosen.
use crate::settings::{choice, choice_cut, section, switch};
use eframe::egui;
use matrix_desktop::call::AudioSettings;
use matrix_desktop::{DesignTokens, Preferences, i18n};
use matrix_domain::call::CALL_KBPS;

/// `true` when a choice changed.
pub fn show(ui: &mut egui::Ui, p: &mut Preferences, t: &DesignTokens) -> bool {
    section(ui, i18n::t("Audio"), t);
    let phone = cfg!(any(target_os = "ios", target_os = "android"));
    let a = &mut p.call_audio;
    let mut changed = false;
    if !phone {
        changed |= device(ui, i18n::t("Microphone"), &mut a.microphone, |d| d.0);
        changed |= device(ui, i18n::t("Speaker"), &mut a.speaker, |d| d.1);
        changed |= processing(ui, a, t);
    }
    let label = |kbps: u32| format!("{kbps} kbit/s");
    choice(ui, i18n::t("Audio quality"), &label(a.kbps), |ui| {
        for kbps in CALL_KBPS {
            changed |= ui.selectable_value(&mut a.kbps, kbps, label(kbps)).changed();
        }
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
        changed |= ui.selectable_value(saved, None, i18n::t("Default")).changed();
        for name in names {
            changed |= ui.selectable_value(saved, Some(name.clone()), name).changed();
        }
    });
    changed
}
