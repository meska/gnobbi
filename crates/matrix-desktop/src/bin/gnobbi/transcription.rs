//! Voice note controls. An absent row leaves the waveform untouched.
use crate::{list::rgb, touch_menu::Action};
use eframe::egui::{self, RichText, Ui};
use matrix_desktop::{DesignTokens, i18n};
use matrix_domain::ScopedTimelineId;
use matrix_engine::transcribe::{Availability, Lang};
use std::{collections::HashMap, sync::Arc};
use zeroize::Zeroizing;

pub fn eligible(e: &matrix_desktop::DemoEvent) -> bool {
    !e.redacted && !e.utd && matches!(e.id.id, matrix_domain::TimelineId::Server(_))
        && (e.audio.is_some() || e.media.as_ref().is_some_and(|m| m.kind == matrix_engine::history::MediaKind::Audio))
}

pub fn support() -> Availability {
    matrix_engine::transcribe::availability(&Lang::Auto)
}

#[derive(Clone, Copy)]
pub enum Press { Start, Download, Cancel, Hide, Delete }

#[derive(Clone, Copy)]
pub enum Error { TooLong, Language, Network, Storage, Invalid, Failed }

impl Error {
    fn label(self) -> &'static str {
        match self {
            Self::TooLong => i18n::t("Too long"),
            Self::Language => i18n::t("Unsupported language"),
            Self::Network => i18n::t("Network unavailable"),
            Self::Storage => i18n::t("Not enough space"),
            Self::Invalid => i18n::t("Invalid download"),
            Self::Failed => i18n::t("Transcription failed"),
        }
    }
}

#[derive(Clone)]
pub enum Row {
    Consent, Download(u8), Queued, Running(Option<u8>),
    Result(Arc<Zeroizing<String>>), Empty, Failed(Error),
}

#[derive(Default)]
pub struct View {
    pub rows: Arc<HashMap<ScopedTimelineId, Row>>,
    pub action: Option<(ScopedTimelineId, Press)>,
}

impl View {
    pub fn frame(&self) -> Self {
        Self { rows: self.rows.clone(), action: None }
    }
}

pub fn menu(availability: Availability, row: Option<&Row>) -> Option<Action> {
    if availability == Availability::Unsupported { return None; }
    match row {
        Some(Row::Result(_)) => Some(Action::HideTranscript),
        Some(Row::Consent | Row::Download(_) | Row::Queued | Row::Running(_)) => None,
        _ => Some(Action::Transcribe),
    }
}

fn button(ui: &mut Ui, label: &str) -> bool {
    let h = crate::metrics::button();
    crate::metrics::clickable(ui.add(egui::Button::new(label).min_size(egui::vec2(h, h)))).clicked()
}

fn download() -> &'static str { i18n::t("Download · 60 MB") }

fn progress(percent: u8, downloading: bool) -> String {
    let label = if downloading { i18n::t("Download {n} %") } else { i18n::t("In progress {n} %") };
    label.replace("{n}", &percent.min(100).to_string())
}

pub fn bubble(ui: &mut Ui, row: &Row, t: &DesignTokens) -> Option<Press> {
    let secondary = |text: &str| RichText::new(text).color(rgb(t.secondary));
    match row {
        Row::Result(text) => {
            ui.add(egui::Label::new(secondary(text.as_str())).wrap().selectable(true));
        }
        Row::Empty => { ui.label(secondary(i18n::t("No speech"))); }
        Row::Failed(error) => return ui.horizontal_wrapped(|ui| {
            ui.colored_label(rgb(t.text), error.label());
            button(ui, i18n::t("Retry")).then_some(Press::Start)
        }).inner,
        _ => return ui.horizontal_wrapped(|ui| {
            match row {
                Row::Consent => if button(ui, download()) { return Some(Press::Download); },
                Row::Download(n) | Row::Running(Some(n)) => {
                    let label = progress(*n, matches!(row, Row::Download(_)));
                    ui.vertical(|ui| {
                        ui.set_width(120.);
                        let title = ui.label(secondary(&label));
                        ui.add(egui::ProgressBar::new(f32::from(*n) / 100.).fill(rgb(t.accent)).desired_width(120.).desired_height(4.)).labelled_by(title.id);
                    });
                }
                Row::Running(None) | Row::Queued => {
                    if matches!(row, Row::Running(None)) { ui.add(egui::Spinner::new().size(16.).color(rgb(t.secondary))); }
                    ui.label(secondary(i18n::t("In progress")));
                }
                _ => unreachable!(),
            }
            button(ui, i18n::t("Cancel")).then_some(Press::Cancel)
        }).inner,
    }
    None
}

pub const LANGS: &[&str] = &["it", "en"];

fn language_name(code: &str) -> &str {
    match code {
        "it" => i18n::t("Italian"),
        "en" => i18n::t("English"),
        _ => code,
    }
}

#[derive(Default)]
pub enum Model { #[default] Absent, Download(u8), Installed }

#[derive(Default)]
pub struct Settings {
    pub language: Option<&'static str>,
    pub model: Model,
    pub action: Option<Press>,
}

pub fn settings(ui: &mut Ui, state: &mut Settings, t: &DesignTokens) {
    let backend = support();
    if backend == Availability::Unsupported { return; }
    crate::settings::section(ui, i18n::t("Transcription"), t);
    let auto = i18n::t("Auto");
    let current = state.language.map_or(auto, language_name);
    crate::settings::choice_in(ui, "transcription-language", i18n::t("Language"), current, |ui| {
        ui.selectable_value(&mut state.language, None, auto);
        for &code in LANGS { ui.selectable_value(&mut state.language, Some(code), language_name(code)); }
    });
    if matches!(backend, Availability::NeedsModel { .. }) {
        let (status, label, press) = match state.model {
            Model::Absent => (i18n::t("Not installed").to_owned(), download(), Press::Download),
            Model::Download(n) => (progress(n, true), i18n::t("Cancel"), Press::Cancel),
            Model::Installed => (i18n::t("Installed · 60 MB").to_owned(), i18n::t("Delete"), Press::Delete),
        };
        ui.horizontal(|ui| {
            ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                if button(ui, label) { state.action = Some(press); }
                ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(status).wrap());
                });
            });
        });
    }
}
