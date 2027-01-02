//! Voice note controls. An absent row leaves the waveform untouched.
use crate::{list::rgb, speech_job::lang_models, touch_menu::Action};
use eframe::egui::{self, RichText, Ui};
use matrix_desktop::{DesignTokens, i18n, models::Model as Catalogued, speech_models};
use matrix_domain::ScopedTimelineId;
use matrix_engine::transcribe::{self, Availability, Backend, Lang};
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
pub enum Press {
    Start, Download, Cancel, Hide, Delete,
    /// Choose an own model file.
    Import,
    /// Into this interface language.
    Translate(&'static str), FetchTranslation, CancelTranslation, HideTranslation,
}

impl Press {
    /// A button of the translation block, drawn with the same states as the transcription one.
    pub fn for_translation(self, to: &'static str) -> Self {
        match self {
            Self::Start => Self::Translate(to),
            Self::Download => Self::FetchTranslation,
            Self::Cancel => Self::CancelTranslation,
            other => other,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Error { TooLong, Cpu, Language, Network, Storage, Invalid, Failed, Translation, InvalidModel, ModelTooLarge, Memory }

impl Error {
    fn label(self) -> &'static str {
        match self {
            Self::TooLong => i18n::t("Too long"),
            Self::Cpu => i18n::t("CPU not supported (no AVX2)"),
            Self::Language => i18n::t("Unsupported language"),
            Self::Network => i18n::t("Network unavailable"),
            Self::Storage => i18n::t("Not enough space"),
            Self::Invalid => i18n::t("Invalid download"),
            Self::Failed => i18n::t("Transcription failed"),
            Self::Translation => i18n::t("Translation failed"),
            Self::InvalidModel => i18n::t("Invalid model"),
            Self::ModelTooLarge => i18n::t("Model too large"),
            Self::Memory => i18n::t("Not enough memory"),
        }
    }
}

#[derive(Clone)]
pub enum Row {
    /// Consent for the speech model.
    Consent(&'static Catalogued), Download(u8), Queued, Running(Option<u8>),
    /// Consent for the models a language pair still needs.
    ConsentPair(Vec<&'static Catalogued>),
    /// The text and the language it was spoken in, when known.
    Result(Arc<Zeroizing<String>>, Option<String>), Empty, Failed(Error),
}

#[derive(Default)]
pub struct View {
    pub rows: Arc<HashMap<ScopedTimelineId, Row>>,
    /// The translation under a transcript, by the same note.
    pub translations: Arc<HashMap<ScopedTimelineId, Row>>,
    pub action: Option<(ScopedTimelineId, Press)>,
}

impl View {
    pub fn frame(&self) -> Self {
        Self { rows: self.rows.clone(), translations: self.translations.clone(), action: None }
    }
}

pub fn menu(availability: Availability, row: Option<&Row>) -> Option<Action> {
    if availability == Availability::Unsupported { return None; }
    match row {
        Some(Row::Result(..)) => Some(Action::HideTranscript),
        Some(Row::Consent(_) | Row::ConsentPair(_) | Row::Download(_) | Row::Queued | Row::Running(_)) => None,
        _ => Some(Action::Transcribe),
    }
}

/// «Translate» / «Hide translation», only under a shown transcript in another of the five languages.
/// `local` is the `mt-local` build; iOS below 26 never has a transcript to translate.
pub fn translation_menu(local: bool, to: &str, transcript: Option<&Row>, translation: Option<&Row>) -> Option<Action> {
    let Some(Row::Result(_, Some(from))) = transcript else { return None };
    if !local { return None; }
    match translation {
        Some(Row::Result(..)) => Some(Action::HideTranslation),
        Some(Row::ConsentPair(_) | Row::Download(_) | Row::Queued | Row::Running(_)) => None,
        _ => matrix_engine::transcribe::translation_route(from, to).is_some_and(|pairs| !pairs.is_empty()).then_some(Action::Translate),
    }
}

/// What choosing the entry `menu` or `translation_menu` offered asks for.
pub fn press(action: Action) -> Press {
    match action {
        Action::HideTranscript => Press::Hide,
        Action::HideTranslation => Press::HideTranslation,
        Action::Translate => Press::Translate(i18n::current()),
        _ => Press::Start,
    }
}

fn button(ui: &mut Ui, label: &str) -> bool {
    let h = crate::metrics::button();
    crate::metrics::clickable(ui.add(egui::Button::new(label).min_size(egui::vec2(h, h)))).clicked()
}

/// What a download button offers: its label, and the box behind «Info». The box is the one place where the app explains
/// something (asked by the owner); every sentence in it must stay true of the code.
pub enum Download<'a> {
    Speech(&'static Catalogued),
    /// The user's own file, by its size: never downloaded, and the app knows neither its source nor its licence.
    Own(u64),
    /// The system's own model (Apple 26): the app knows neither its size nor its licence, and the system updates it.
    SystemSpeech,
    /// The pairs spoken of: those to fetch, or those on disk.
    Translation(&'a [&'static Catalogued]),
}

/// Every size on screen is rounded the same way.
fn mb(bytes: u64) -> u64 { (bytes + 500_000) / 1_000_000 }

fn total_mb(models: &[&Catalogued]) -> u64 { mb(models.iter().map(|m| m.size).sum()) }

/// Where the (i) leaves the link to open, for the app to pick up.
fn source_link() -> egui::Id { egui::Id::new("model-source-link") }

pub fn take_source_link(ctx: &egui::Context) -> Option<matrix_desktop::SafeWebUrl> {
    ctx.data_mut(|d| {
        let url = d.get_temp(source_link());
        d.remove::<matrix_desktop::SafeWebUrl>(source_link());
        url
    })
}

impl<'a> Download<'a> {
    pub fn speech(model: &'static Catalogued) -> Self { if transcribe::backend() == Backend::Apple { Self::SystemSpeech } else { Self::Speech(model) } }

    pub fn label(&self) -> String {
        match self {
            Self::Speech(model) => i18n::t("Download speech model ({n} MB)").replace("{n}", &mb(model.size).to_string()),
            Self::Own(_) => String::new(),
            Self::SystemSpeech => i18n::t("Download speech model").to_owned(),
            Self::Translation(models) => {
                let label = if models.len() == 1 { i18n::t("Download translation model ({n} MB)") } else { i18n::t("Download translation models ({n} MB)") };
                label.replace("{n}", &total_mb(models).to_string())
            }
        }
    }

    fn lines(&self) -> Vec<String> {
        let size = |mb: u64| i18n::t("Size: {n} MB").replace("{n}", &mb.to_string());
        let license = |names: &str| i18n::t("License: {name}").replace("{name}", names);
        let once = || i18n::t("Downloaded only once: it stays on this device.").to_owned();
        let heard = || i18n::t("Transcription happens on this device: the audio does not leave it.").to_owned();
        match self {
            Self::Speech(model) => vec![i18n::t("Speech recognition model.").to_owned(), once(), heard(), size(mb(model.size)), license(model.license)],
            Self::Own(bytes) => vec![heard(), size(mb(*bytes))],
            Self::SystemSpeech => vec![i18n::t("Apple speech recognition model, downloaded by the system.").to_owned(), heard()],
            Self::Translation(models) => {
                let pairs: Vec<(&str, &str)> = models.iter().filter_map(|m| m.id.strip_prefix("opus-mt-")?.split_once('-')).collect();
                // One or two models: the directions. All of them: just the languages.
                let languages: Vec<String> = if pairs.len() <= 2 {
                    pairs.iter().map(|(from, to)| format!("{} → {}", language_name(from), language_name(to))).collect()
                } else {
                    LANGS.iter().filter(|c| pairs.iter().any(|(from, to)| from == *c || to == *c)).map(|c| language_name(c).to_owned()).collect()
                };
                let mut licenses: Vec<&str> = models.iter().map(|m| m.license).collect();
                licenses.sort_unstable();
                licenses.dedup();
                vec![
                    if models.len() == 1 { i18n::t("Translation model.") } else { i18n::t("Translation models.") }.to_owned(),
                    languages.join(", "),
                    if models.len() == 1 { once() } else { i18n::t("Downloaded only once: they stay on this device.").to_owned() },
                    i18n::t("Translation happens on this device: the text is not sent out to be translated.").to_owned(),
                    size(total_mb(models)),
                    license(&licenses.join(", ")),
                ]
            }
        }
    }

    /// The catalogued files the box names as sources. None for the system's model: the app does not know them.
    fn sources(&self) -> Vec<&'static Catalogued> {
        match self {
            Self::Speech(model) => vec![model],
            Self::SystemSpeech | Self::Own(_) => vec![],
            Self::Translation(models) => models.to_vec(),
        }
    }
}

/// The width of a button labelled `label` and of its «i» on one line.
fn width(ui: &Ui, label: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text = ui.painter().layout_no_wrap(label.to_owned(), font, egui::Color32::PLACEHOLDER).size().x;
    let h = crate::metrics::button();
    (text + 2. * ui.spacing().button_padding.x).max(h) + crate::metrics::get().gap + h
}

/// What `offer` takes on one line.
pub fn offer_width(ui: &Ui, what: &Download) -> f32 {
    width(ui, &what.label())
}

/// The download button and, beside it, the «i» that opens the box. True when the download was asked.
pub fn offer(ui: &mut Ui, what: &Download) -> bool {
    let h = crate::metrics::button();
    let button = egui::Button::new(what.label()).min_size(egui::vec2(h, h));
    // A label longer than the line wraps inside the button and leaves room for the «i».
    let response = if width(ui, &what.label()) > ui.available_width() {
        ui.add_sized(egui::vec2((ui.available_width() - h - crate::metrics::get().gap).max(h), h), button.wrap())
    } else {
        ui.add(button)
    };
    let pressed = crate::metrics::clickable(response).clicked();
    info(ui, what);
    pressed
}

/// The «i» and its box: what the model is, then where each file comes from, as a link.
pub fn info(ui: &mut Ui, what: &Download) {
    // Not `icons::button`: its id is the same in twin rows, which would share one box.
    let (rect, slot) = ui.allocate_exact_size(egui::Vec2::splat(crate::metrics::button()), egui::Sense::hover());
    let info = crate::icons::button_at(ui, rect, slot.id.with("info"), crate::icons::Icon::Info, false, crate::metrics::get().icon, i18n::t("Info"), None, true, 1.);
    egui::Popup::from_toggle_button_response(&info).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        crate::dir::scope(ui, |ui| {
            ui.set_width(crate::dir::fit(ui, 260.));
            // Eight links on a phone can be taller than the screen.
            egui::ScrollArea::vertical().max_height(ui.ctx().content_rect().height() * 0.6).show(ui, |ui| {
                for line in what.lines() { ui.add(egui::Label::new(line).wrap()); }
                for model in what.sources() { source(ui, model); }
                if matches!(what, Download::Translation(_)) { link(ui, i18n::t("Instructions"), GUIDE); }
            });
        });
    });
}

/// How to make and load one's own translation models.
const GUIDE: &str = "https://github.com/meska/gnobbi/blob/main/TRANSLATION_MODELS.md";

fn source(ui: &mut Ui, model: &Catalogued) {
    let host = model.url.split('/').nth(2).unwrap_or_default();
    link(ui, &format!("{} · {host}", model.id), model.url);
}

fn link(ui: &mut Ui, label: &str, url: &str) {
    let Some(url) = matrix_desktop::SafeWebUrl::parse(url) else { return };
    let text = RichText::new(label).color(ui.visuals().hyperlink_color);
    let link = egui::Button::new(text).frame_when_inactive(false).wrap().min_size(egui::vec2(0., crate::metrics::button()));
    if crate::metrics::clickable(ui.add(link)).clicked() {
        ui.data_mut(|d| d.insert_temp(source_link(), url));
        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
    }
}

fn progress(percent: u8, downloading: bool) -> String {
    let label = if downloading { i18n::t("Download {n} %") } else { i18n::t("In progress {n} %") };
    label.replace("{n}", &percent.min(100).to_string())
}

/// Status and buttons on one centred line; what does not fit moves whole to the next one. The timeline's rows are only as
/// tall as egui's text and its labels wrap word by word: here the row is as tall as a button and nothing wraps inside.
fn status_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = crate::metrics::button();
        ui.spacing_mut().item_spacing.x = crate::metrics::get().gap;
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.horizontal_wrapped(add).inner
    }).inner
}

fn cancel_at_end(ui: &mut Ui) -> bool {
    let side = crate::metrics::button();
    if ui.available_size_before_wrap().x < side { ui.end_row(); }
    // Half a point short, so rounding never sends the X to a line of its own.
    ui.add_space((ui.available_size_before_wrap().x - side - 0.5).max(0.));
    crate::info::close_icon(ui, i18n::t("Cancel")).clicked()
}

pub fn bubble(ui: &mut Ui, row: &Row, t: &DesignTokens) -> Option<Press> {
    let secondary = |text: &str| RichText::new(text).color(rgb(t.secondary));
    match row {
        Row::Result(text, _) => {
            ui.add(egui::Label::new(secondary(text.as_str())).wrap().selectable(true));
        }
        Row::Empty => { ui.label(secondary(i18n::t("No speech"))); }
        Row::Failed(error) => return status_row(ui, |ui| {
            ui.colored_label(rgb(t.text), error.label());
            button(ui, i18n::t("Retry")).then_some(Press::Start)
        }),
        _ => return status_row(ui, |ui| {
            match row {
                Row::Consent(model) => if offer(ui, &Download::speech(model)) { return Some(Press::Download); },
                Row::ConsentPair(models) => if offer(ui, &Download::Translation(models)) { return Some(Press::Download); },
                Row::Download(n) | Row::Running(Some(n)) => {
                    let label = progress(*n, matches!(row, Row::Download(_)));
                    // Sized beforehand: a column laid out as it comes hangs from the top of the row.
                    let text = ui.painter().layout_no_wrap(label.clone(), egui::TextStyle::Body.resolve(ui.style()), rgb(t.secondary)).size();
                    let size = egui::vec2(text.x.max(120.), text.y + ui.spacing().item_spacing.y + 4.);
                    ui.allocate_ui_with_layout(size, crate::dir::col(), |ui| {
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
            // Consent is a choice between two buttons; what is running is cancelled by the X at the end of the bubble.
            let cancel = if matches!(row, Row::Consent(_) | Row::ConsentPair(_)) { button(ui, i18n::t("Cancel")) } else { cancel_at_end(ui) };
            cancel.then_some(Press::Cancel)
        }),
    }
    None
}

pub const LANGS: &[&str] = &["it", "en", "fr", "de", "es"];

pub fn language_name(code: &str) -> &str {
    match code {
        "it" => i18n::t("Italian"),
        "en" => i18n::t("English"),
        "fr" => i18n::t("French"),
        "de" => i18n::t("German"),
        "es" => i18n::t("Spanish"),
        // The others are only of own models: said in their own name.
        _ => transcribe::MODEL_LANGUAGES.iter().find(|(c, _)| *c == code).map_or(code, |(_, name)| name),
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model { #[default] Absent, Download(u8), Installed }

#[derive(Default)]
pub struct Settings {
    pub language: Option<&'static str>,
    pub model: Model,
    /// The chosen speech model (`speech_models` id); `None` until read from this device.
    pub selected: Option<String>,
    /// `selected` was just picked by the user: to be saved.
    pub picked: bool,
    /// The own model file on this device: id and bytes.
    pub custom: Option<(String, u64)>,
    pub importing: bool,
    pub import_error: Option<Error>,
    pub action: Option<Press>,
    /// One row per language beside English; `None` hides them (feature `mt-local` off).
    pub translation: Option<Vec<LangRow>>,
    /// The language of the row pressed.
    pub translation_action: Option<(&'static str, Press)>,
    /// The own translation models: pair («en-nl») and bytes.
    pub own: Vec<(String, u64)>,
    /// The pair a file is loaded for.
    pub own_from: Option<&'static str>,
    pub own_to: Option<&'static str>,
    pub own_busy: bool,
    pub own_error: Option<Error>,
    pub own_action: Option<OwnPress>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnPress {
    /// Choose the file of the model from one language into another.
    Load(&'static str, &'static str),
    Delete(String),
}

/// A language ↔ English: its two models.
pub struct LangRow {
    pub lang: &'static str,
    /// `Installed` only with both directions on disk.
    pub state: Model,
    pub have: Vec<&'static Catalogued>,
}

pub fn speech_page(ui: &mut Ui, state: &mut Settings, t: &DesignTokens) {
    let backend = support();
    if backend == Availability::Unsupported { return; }
    let auto = i18n::t("Auto");
    let current = state.language.map_or(auto, language_name);
    crate::settings::choice_in(ui, "transcription-language", i18n::t("Language"), current, |ui| {
        crate::choice_sheet::value(ui, &mut state.language, None, auto);
        for &code in LANGS { crate::choice_sheet::value(ui, &mut state.language, Some(code), language_name(code)); }
    });
    if matches!(backend, Availability::NeedsModel { .. }) { speech_row(ui, state, t); }
}

/// A named row per language. Italian → French goes through English: it needs the Italian and the French row.
pub fn translation_rows(ui: &mut Ui, state: &mut Settings) {
    if support() == Availability::Unsupported { return; }
    for row in state.translation.iter().flatten() {
        let all: Vec<_> = lang_models(row.lang).collect();
        let missing: Vec<_> = all.iter().copied().filter(|m| !row.have.contains(m)).collect();
        ui.add_space(crate::metrics::get().gap);
        let name = format!("{} – {}", language_name(row.lang), language_name("en"));
        ui.add(egui::Label::new(RichText::new(name).strong()).wrap());
        // One direction only (a note fetched it): said by name, with both buttons.
        let only = row.have.first().filter(|_| !missing.is_empty()).and_then(|m| m.id.strip_prefix("opus-mt-")?.split_once('-'))
            .map(|(from, to)| i18n::t("Only {from} → {to}").replace("{from}", language_name(from)).replace("{to}", language_name(to)));
        // The button and the box speak of what is still to fetch, else of what is on disk.
        let what = Download::Translation(if missing.is_empty() { &all } else { &missing });
        if let Some(press) = ui.push_id(row.lang, |ui| model_row(ui, row.state, &installed_label(total_mb(&all)), only, &what)).inner {
            state.translation_action = Some((row.lang, press));
        }
    }
}

/// The own models, each with «Delete», then the pair to load a file for.
pub fn own_rows(ui: &mut Ui, state: &mut Settings, t: &DesignTokens) {
    if support() == Availability::Unsupported || state.translation.is_none() { return; }
    for (pair, bytes) in &state.own {
        let Some((from, to)) = pair.split_once('-') else { continue };
        ui.add_space(crate::metrics::get().gap);
        let name = format!("{} → {}", language_name(from), language_name(to));
        ui.push_id(pair, |ui| status_row(ui, |ui| {
            ui.label(RichText::new(name).strong());
            ui.label(format!("{} · {} MB", i18n::t("From file"), mb(*bytes)));
            if button(ui, i18n::t("Delete")) { state.own_action = Some(OwnPress::Delete(pair.clone())); }
        }));
    }
    ui.add_space(crate::metrics::get().gap);
    let (mut from, mut to) = (state.own_from.unwrap_or("en"), state.own_to.unwrap_or("it"));
    for (id, label, code) in [("own-from", i18n::t("From language"), &mut from), ("own-to", i18n::t("To language"), &mut to)] {
        crate::settings::choice_in(ui, id, label, language_name(code), |ui| {
            for (c, _) in transcribe::MODEL_LANGUAGES { crate::choice_sheet::value(ui, code, c, language_name(c)); }
        });
    }
    (state.own_from, state.own_to) = (Some(from), Some(to));
    if state.own_busy {
        ui.label(i18n::t("In progress"));
        return;
    }
    if ui.add_enabled_ui(from != to, |ui| button(ui, i18n::t("Load from file"))).inner { state.own_action = Some(OwnPress::Load(from, to)); }
    if let Some(error) = state.own_error { ui.colored_label(rgb(t.error), error.label()); }
}

/// The body of a page under the settings: same scroll and margins.
fn page_body(ui: &mut egui::Ui, rect: egui::Rect, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.;
                add(ui);
            });
        });
    });
}

/// The languages never to translate («Don't translate <language>» on the bar), each with its X.
pub fn skip_rows(ui: &mut Ui, skip: &mut std::collections::BTreeSet<String>) {
    if skip.is_empty() { return; }
    ui.add_space(crate::metrics::get().gap);
    ui.label(RichText::new(i18n::t("Don't translate")).strong());
    let mut taken = None;
    for code in skip.iter() {
        let name = language_name(code);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), crate::metrics::button()), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(crate::metrics::button()), egui::Sense::hover());
            let label = format!("{}: {name}", i18n::t("Remove"));
            if crate::icons::button_at(ui, rect, resp.id.with("skip"), crate::icons::Icon::X, false, crate::metrics::get().icon, &label, None, true, 1.).clicked() {
                taken = Some(code.clone());
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.label(name));
        });
    }
    if let Some(code) = taken { skip.remove(&code); }
}

/// The name of the one settings entry and of its page: only what this build has.
pub fn title() -> &'static str {
    if cfg!(feature = "mt-local") { i18n::t("Transcription and translation") } else { i18n::t("Transcription") }
}

/// The page over the settings, a section for transcription and one for translation; «‹» returns there. New preferences as in `settings::show`.
pub fn pages(ctx: &egui::Context, rail: &mut crate::rail::State, prefs: &matrix_desktop::Preferences, dirs: Option<&matrix_desktop::AppDirs>, t: &DesignTokens) -> Option<matrix_desktop::Preferences> {
    let mut p = prefs.clone();
    let mut back = false;
    let closed = crate::rail::drawer_back(ctx, rail.panel, "transcription-drawer", title(), rail.speech_page, t, Some(&mut back), |ui, rect| {
        page_body(ui, rect, |ui| {
            // With one part only the page title names it.
            let translation = cfg!(feature = "mt-local");
            if translation { crate::settings::section(ui, i18n::t("Transcription"), t); }
            speech_page(ui, &mut rail.transcription, t);
            if !translation { return; }
            crate::settings::section(ui, i18n::t("Translation"), t);
            translation_rows(ui, &mut rail.transcription);
            own_rows(ui, &mut rail.transcription, t);
            ui.add_space(crate::metrics::get().gap);
            let auto = i18n::t("Auto");
            let current = p.translate_to.as_deref().map_or(auto, language_name);
            let mut chosen = p.translate_to.clone();
            crate::settings::choice_in(ui, "translate-to", i18n::t("Translate to"), current, |ui| {
                crate::choice_sheet::value(ui, &mut chosen, None, auto);
                for code in transcribe::served_languages() { crate::choice_sheet::value(ui, &mut chosen, Some(code.to_owned()), language_name(code)); }
            });
            p.translate_to = chosen;
            skip_rows(ui, &mut p.translate_skip);
        });
    });
    if back {
        rail.set_settings(true);
    } else {
        rail.speech_page &= !closed;
    }
    if p.translate_to == prefs.translate_to && p.translate_skip == prefs.translate_skip {
        return None;
    }
    crate::settings::persist(dirs, &p);
    Some(p)
}

fn installed_label(mb: u64) -> String { i18n::t("Installed · {n} MB").replace("{n}", &mb.to_string()) }

/// Which model, whether it is on this device, and the own file.
fn speech_row(ui: &mut Ui, state: &mut Settings, t: &DesignTokens) {
    let selected = state.selected.clone().unwrap_or_else(|| speech_models::DEFAULT.into());
    let name = |name: &str, bytes: u64| format!("{name} · {} MB", mb(bytes));
    let mut options: Vec<(String, String)> = speech_models::catalogue().iter().map(|&(id, n)| (id.to_owned(), name(n, speech_models::model(id).size))).collect();
    if let Some((id, bytes)) = &state.custom { options.push((id.clone(), name(i18n::t("From file"), *bytes))); }
    let current = options.iter().find(|(id, _)| *id == selected).map_or("", |(_, label)| label);
    // A download or a copy in progress concerns the model chosen when it started.
    let idle = !state.importing && !matches!(state.model, Model::Download(_));
    let mut chosen = selected.clone();
    ui.add_enabled_ui(idle, |ui| crate::settings::choice_in(ui, "transcription-model", i18n::t("Model"), current, |ui| {
        for (id, label) in &options { crate::choice_sheet::value(ui, &mut chosen, id.clone(), label); }
    }));
    if chosen != selected { (state.selected, state.picked) = (Some(chosen), true); }
    let (bytes, what) = match &state.custom {
        Some((id, bytes)) if *id == selected => (*bytes, Download::Own(*bytes)),
        _ => (speech_models::model(&selected).size, Download::Speech(speech_models::model(&selected))),
    };
    if let Some(press) = model_row(ui, state.model, &installed_label(mb(bytes)), None, &what) { state.action = Some(press); }
    if state.importing {
        ui.label(i18n::t("In progress"));
        return;
    }
    if ui.add_enabled_ui(idle, |ui| button(ui, i18n::t("Load from file"))).inner { state.action = Some(Press::Import); }
    if let Some(error) = state.import_error { ui.colored_label(rgb(t.error), error.label()); }
}

/// `part` is the status of a model only partly on disk: it can be completed or removed.
fn model_row(ui: &mut Ui, model: Model, installed: &str, part: Option<String>, what: &Download) -> Option<Press> {
    let delete = (model == Model::Absent && part.is_some()).then(|| i18n::t("Delete"));
    let (status, label, press) = match model {
        Model::Absent => (part.unwrap_or_else(|| i18n::t("Not installed").to_owned()), None, Press::Download),
        Model::Download(n) => (progress(n, true), Some(i18n::t("Cancel")), Press::Cancel),
        Model::Installed => (installed.to_owned(), Some(i18n::t("Delete")), Press::Delete),
    };
    let need = width(ui, &label.map_or_else(|| what.label(), str::to_owned)) + delete.map_or(0., |d| width(ui, d) - crate::metrics::button());
    let mut pressed = None;
    let mut row = |ui: &mut Ui, status: Option<&str>| {
        ui.horizontal(|ui| {
            ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                // At the end of the row, but in reading order: the button, then its «i», as in the bubble.
                let size = egui::vec2((need.ceil() + 1.).min(ui.available_width()), crate::metrics::button());
                ui.allocate_ui_with_layout(size, crate::dir::row(egui::Align::Center), |ui| match label {
                    // A download is cancelled by an X, the last control of the row.
                    Some(_) if matches!(model, Model::Download(_)) => { info(ui, what); if crate::info::close_icon(ui, i18n::t("Cancel")).clicked() { pressed = Some(press); } }
                    Some(label) => { if button(ui, label) { pressed = Some(press); } info(ui, what); }
                    None => {
                        if delete.is_some_and(|d| button(ui, d)) { pressed = Some(Press::Delete); }
                        if offer(ui, what) { pressed = Some(press); }
                    }
                });
                if let Some(status) = status {
                    ui.with_layout(crate::dir::row(egui::Align::Center), |ui| { ui.add(egui::Label::new(status).wrap()); });
                }
            });
        });
    };
    // Controls that do not fit beside the status take their own line.
    let font = egui::TextStyle::Body.resolve(ui.style());
    let beside = ui.painter().layout_no_wrap(status.clone(), font, egui::Color32::PLACEHOLDER).size().x + ui.spacing().item_spacing.x;
    if beside + need > ui.available_width() {
        ui.add(egui::Label::new(status.as_str()).wrap());
        row(ui, None);
    } else {
        row(ui, Some(&status));
    }
    pressed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{speech_job::translation_models, touch_menu::Action};
    use crate::speech_job::speech_model;
    use matrix_desktop::models::MODELS;

    fn row(text: &str) -> Row { Row::Result(Arc::new(Zeroizing::new(text.into())), Some("it".into())) }

    /// One frame of `draw` with the pointer events given; the labelled nodes (the screen reader's view) come back with their bounds.
    fn frame(ctx: &egui::Context, events: Vec<egui::Event>, draw: &mut dyn FnMut(&mut Ui)) -> Vec<(String, egui::Rect)> {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(480., 400.))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| draw(ui));
        out.textures_delta.clear();
        out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter_map(|(_, n)| {
            let b = n.bounds()?;
            let text = n.label().or_else(|| n.value())?.to_owned();
            Some((text, egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
        }).collect()
    }

    fn pair(names: &[&str]) -> Vec<&'static Catalogued> {
        names.iter().map(|n| MODELS.iter().find(|m| m.id == format!("opus-mt-{n}")).unwrap()).collect()
    }

    fn context() -> egui::Context {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        ctx
    }

    /// Taps the control called `name` (found through its accessible label) and returns what `draw` reported.
    fn tap<T: Copy>(name: &str, draw: &mut dyn FnMut(&mut Ui) -> Option<T>) -> Option<T> {
        let ctx = context();
        let mut got = None;
        let mut run = |ctx: &egui::Context, events| frame(ctx, events, &mut |ui| { if let Some(v) = draw(ui) { got = Some(v); } });
        let mut nodes = Vec::new();
        for _ in 0..3 { nodes = run(&ctx, vec![]); }
        // The tree's order is not the screen's: the topmost match.
        let at = nodes.iter().filter(|(l, _)| l.contains(name)).min_by(|a, b| a.1.top().total_cmp(&b.1.top())).unwrap_or_else(|| panic!("no control «{name}» in {nodes:?}")).1.center();
        for pressed in [None, Some(true), Some(false)] {
            let mut events = vec![egui::Event::PointerMoved(at)];
            if let Some(pressed) = pressed {
                events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            }
            run(&ctx, events);
        }
        got
    }

    #[test]
    fn the_menu_offers_what_the_row_allows_and_nothing_when_unsupported() {
        use Availability::*;
        assert!(menu(Unsupported, None).is_none() && menu(Unsupported, Some(&row("x"))).is_none());
        for supported in [Ready, NeedsModel { id: "m", bytes: 1 }, NeedsSystemAsset] {
            assert_eq!(menu(supported, None), Some(Action::Transcribe));
            assert_eq!(menu(supported, Some(&Row::Empty)), Some(Action::Transcribe));
            assert_eq!(menu(supported, Some(&Row::Failed(Error::Failed))), Some(Action::Transcribe));
            assert_eq!(menu(supported, Some(&row("x"))), Some(Action::HideTranscript));
            for busy in [Row::Consent(speech_model()), Row::Download(1), Row::Queued, Row::Running(None)] { assert!(menu(supported, Some(&busy)).is_none()); }
        }
    }

    #[test]
    fn translate_is_offered_only_for_another_served_language_under_a_shown_transcript() {
        let spoken = |from: Option<&str>| Row::Result(Arc::new(Zeroizing::new("x".into())), from.map(str::to_owned));
        let offer = |local, to, t: &Row| translation_menu(local, to, Some(t), None);
        for from in LANGS {
            for to in LANGS { assert_eq!(offer(true, to, &spoken(Some(from))), (from != to).then_some(Action::Translate), "{from}>{to}"); }
        }
        assert_eq!(offer(false, "en", &spoken(Some("it"))), None, "no mt-local");
        assert_eq!(offer(true, "ru", &spoken(Some("it"))), None, "interface language not served");
        assert_eq!(offer(true, "en", &spoken(Some("pt"))), None, "spoken language not served");
        assert_eq!(offer(true, "en", &spoken(None)), None, "spoken language unknown");
        for hidden in [Row::Consent(speech_model()), Row::Running(None), Row::Empty] { assert_eq!(offer(true, "en", &hidden), None); }
        assert_eq!(translation_menu(true, "en", None, None), None);
        let shown = spoken(Some("it"));
        let under = |t: Row| translation_menu(true, "en", Some(&shown), Some(&t));
        assert_eq!(under(spoken(None)), Some(Action::HideTranslation));
        assert_eq!(under(Row::Failed(Error::Translation)), Some(Action::Translate));
        for busy in [Row::ConsentPair(vec![]), Row::Download(1), Row::Running(None)] { assert_eq!(under(busy), None); }
    }

    #[test]
    fn the_pair_consent_shows_its_size_and_reports_the_press() {
        let t = &matrix_desktop::LIGHT;
        for (name, want) in [("Download translation models (132 MB)", Press::Download), ("Cancel", Press::Cancel)] {
            assert_eq!(tap(name, &mut |ui| bubble(ui, &Row::ConsentPair(pair(&["it-en", "en-fr"])), t).map(|p| std::mem::discriminant(&p))), Some(std::mem::discriminant(&want)));
        }
    }

    #[test]
    fn the_result_text_is_in_the_accessibility_tree() {
        let ctx = context();
        let t = &matrix_desktop::LIGHT;
        let nodes = (0..3).map(|_| frame(&ctx, vec![], &mut |ui| { bubble(ui, &row("ciao mondo"), t); })).last().unwrap();
        assert!(nodes.iter().any(|(l, _)| l == "ciao mondo"), "{nodes:?}");
    }

    /// The rects of a status row as the timeline draws it (touch: it lowers the row height back to egui's), in a `width` wide column.
    fn status_rects(state: &Row, width: f32, touch: bool) -> (Vec<egui::Rect>, Vec<egui::Rect>) {
        crate::mobile::FORCE_TOUCH.set(touch);
        let ctx = context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.))), ..Default::default() };
        let (mut buttons, mut rest) = (vec![], vec![]);
        for _ in 0..4 {
            let mut out = ctx.run_ui(input.clone(), |ui| {
                ui.spacing_mut().interact_size.y = egui::style::Spacing::default().interact_size.y;
                ui.spacing_mut().item_spacing.x = 0.;
                ui.vertical(|ui| { bubble(ui, state, &matrix_desktop::DARK); });
            });
            out.textures_delta.clear();
            (buttons, rest) = (vec![], vec![]);
            for (_, n) in out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes) {
                use egui::accesskit::Role;
                let Some(b) = n.bounds() else { continue };
                let rect = egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32));
                match n.role() {
                    Role::Button => buttons.push(rect),
                    Role::Label | Role::ProgressIndicator => rest.push(rect),
                    _ => {}
                }
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
        (buttons, rest)
    }

    #[test]
    fn status_and_buttons_never_overlap_and_share_a_centre_line() {
        let states = [Row::Consent(speech_model()), Row::ConsentPair(pair(&["it-en", "en-fr"])), Row::Download(100), Row::Queued, Row::Running(None), Row::Running(Some(100)),
            Row::Failed(Error::Storage), Row::Failed(Error::Translation)];
        // 436 and 1280 windows' bubbles, the phone at zoom 150, and a column too narrow for one line.
        let mut bad = std::collections::BTreeSet::new();
        for (width, touch) in [(330., true), (250., true), (160., true), (330., false), (160., false)] {
            for (n, state) in states.iter().enumerate() {
                let (buttons, rest) = status_rects(state, width, touch);
                let mut fail = |why: &str| { bad.insert(format!("{why}: state {n}, {width} pt, touch {touch}: buttons {buttons:?} status {rest:?}")); };
                if buttons.is_empty() { fail("no button"); continue; }
                let all: Vec<_> = buttons.iter().chain(&rest).collect();
                for (i, a) in all.iter().enumerate() {
                    if a.left() < -0.5 || a.right() > width + 0.5 { fail("outside"); }
                    if all[i + 1..].iter().any(|b| a.expand(1.).intersects(b.expand(1.))) { fail("overlap or touching"); }
                }
                if rest.is_empty() { continue; }
                let status = rest.iter().fold(egui::Rect::NOTHING, |all, r| all.union(*r));
                let parts = if matches!(state, Row::Download(_) | Row::Running(Some(_))) { vec![status] } else { rest.clone() };
                if buttons.iter().any(|b| b.top() < status.bottom() && parts.iter().any(|r| (r.center().y - b.center().y).abs() > 1.)) { fail("not centred"); }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// The labels on screen before and after a tap on the «i» beside the download button.
    fn info(draw: &mut dyn FnMut(&mut Ui)) -> (Vec<String>, Vec<String>) {
        let ctx = context();
        let mut nodes = Vec::new();
        for _ in 0..3 { nodes = frame(&ctx, vec![], draw); }
        let before: Vec<String> = nodes.iter().map(|n| n.0.clone()).collect();
        let at = nodes.iter().find(|(l, _)| l == "Info").unwrap_or_else(|| panic!("no «Info» in {before:?}")).1.center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![], vec![]] { nodes = frame(&ctx, events, draw); }
        (before, nodes.into_iter().map(|n| n.0).collect())
    }

    #[test]
    fn the_download_button_names_the_model_and_the_box_opens_only_on_info() {
        let t = &matrix_desktop::LIGHT;
        if support() == Availability::Unsupported { return; }
        let (before, after) = info(&mut |ui| { bubble(ui, &Row::Consent(speech_model()), t); });
        assert!(before.iter().any(|l| l == "Download speech model (60 MB)"), "{before:?}");
        let box_lines = ["Speech recognition model.", "Downloaded only once: it stays on this device.",
            "Transcription happens on this device: the audio does not leave it.", "Size: 60 MB", "License: MIT"];
        for line in box_lines {
            assert!(!before.iter().any(|l| l == line), "shown under the button: {line}");
            assert!(after.iter().any(|l| l == line), "missing {line:?} in {after:?}");
        }
    }

    #[test]
    fn the_translation_box_names_the_languages_and_the_licences_of_what_it_downloads() {
        let t = &matrix_desktop::LIGHT;
        let row = Row::ConsentPair(pair(&["it-en", "en-de"]));
        let (before, after) = info(&mut |ui| { bubble(ui, &row, t); });
        assert!(before.iter().any(|l| l == "Download translation models (132 MB)"), "{before:?}");
        for line in ["Translation models.", "Italian → English, English → German", "Downloaded only once: they stay on this device.", "Translation happens on this device: the text is not sent out to be translated.",
            "Size: 132 MB", "License: Apache-2.0, CC-BY-4.0"] {
            assert!(after.iter().any(|l| l == line), "missing {line:?} in {after:?}");
        }
        assert_eq!(Download::Translation(&pair(&["it-en"])).label(), "Download translation model (70 MB)");
        let all: Vec<_> = translation_models().collect();
        assert_eq!(Download::Translation(&all).lines()[1], "Italian, English, French, German, Spanish");
    }

    #[test]
    fn the_system_model_box_claims_neither_size_nor_licence_nor_a_single_download() {
        assert_eq!(Download::SystemSpeech.label(), "Download speech model");
        assert_eq!(Download::SystemSpeech.lines(), ["Apple speech recognition model, downloaded by the system.",
            "Transcription happens on this device: the audio does not leave it."]);
    }

    #[test]
    fn every_state_is_drawn_and_its_buttons_report_the_press() {
        let t = &matrix_desktop::LIGHT;
        let pressed = |name: &str, state: Row| tap(name, &mut |ui| bubble(ui, &state, t).map(|p| std::mem::discriminant(&p)));
        assert_eq!(pressed("Download", Row::Consent(speech_model())), Some(std::mem::discriminant(&Press::Download)));
        assert_eq!(pressed("Cancel", Row::Consent(speech_model())), Some(std::mem::discriminant(&Press::Cancel)));
        assert_eq!(pressed("Cancel", Row::Download(30)), Some(std::mem::discriminant(&Press::Cancel)));
        assert_eq!(pressed("Cancel", Row::Queued), Some(std::mem::discriminant(&Press::Cancel)));
        assert_eq!(pressed("Cancel", Row::Running(None)), Some(std::mem::discriminant(&Press::Cancel)));
        assert_eq!(pressed("Cancel", Row::Running(Some(70))), Some(std::mem::discriminant(&Press::Cancel)));
        for error in [Error::TooLong, Error::Cpu, Error::Language, Error::Network, Error::Storage, Error::Invalid, Error::Failed] {
            assert_eq!(pressed("Retry", Row::Failed(error)), Some(std::mem::discriminant(&Press::Start)));
        }
        let ctx = context();
        let texts = |state: Row| -> Vec<String> { (0..3).map(|_| frame(&ctx, vec![], &mut |ui| { bubble(ui, &state, t); })).last().unwrap().into_iter().map(|n| n.0).collect() };
        assert!(texts(Row::Empty).iter().any(|l| l == "No speech"));
        assert!(texts(Row::Download(30)).iter().any(|l| l.contains("30")));
        assert!(texts(Row::Running(Some(70))).iter().any(|l| l.contains("70")));
        assert!(texts(Row::Failed(Error::TooLong)).iter().any(|l| l == "Too long"));
    }

    /// A note being transcribed: the cancel is an icon at the far end of the bubble, mirrored in RTL.
    #[test]
    fn the_cancel_of_a_running_note_is_an_x_at_the_end_of_the_bubble() {
        let t = &matrix_desktop::LIGHT;
        let mut wrong = Vec::new();
        for lang in ["en", "ar"] {
            matrix_desktop::i18n::apply(matrix_desktop::i18n::Preference::Fixed(lang), None);
            for width in [200., 320.] {
                for (n, state) in [Row::Download(30), Row::Queued, Row::Running(None), Row::Running(Some(70))].into_iter().enumerate() {
                    let ctx = context();
                    let mut draw = |ui: &mut Ui| crate::dir::scope(ui, |ui| { ui.set_width(width); bubble(ui, &state, t); });
                    let mut nodes = Vec::new();
                    for _ in 0..3 { nodes = frame(&ctx, vec![], &mut draw); }
                    let side = crate::metrics::button();
                    let Some(x) = nodes.iter().find(|(l, _)| l == i18n::t("Cancel")).map(|n| n.1) else { panic!("no cancel in {nodes:?}") };
                    let edge = if lang == "ar" { x.left() - (480. - width) } else { width - x.right() };
                    if edge.abs() > 1. || (x.width() - side).abs() > 0.5 { wrong.push(format!("{lang} {width} state {n}: {x:?} {edge}")); }
                }
            }
            if support() != Availability::Unsupported {
                // A settings row downloading a model, on either page: the cancel is the last control, after its «i».
                for page in [(|ui, state| speech_page(ui, state, &matrix_desktop::LIGHT)) as fn(&mut Ui, &mut Settings), translation_rows] {
                    let (ctx, mut state) = (context(), Settings { model: Model::Download(10), translation: Some(rows(&[], Some("it"))), ..Default::default() });
                    let mut draw = |ui: &mut Ui| crate::dir::scope(ui, |ui| page(ui, &mut state));
                    let mut nodes = Vec::new();
                    for _ in 0..3 { nodes = frame(&ctx, vec![], &mut draw); }
                    let Some(x) = nodes.iter().find(|(l, _)| l == i18n::t("Cancel")).map(|n| n.1) else { panic!("no cancel in {nodes:?}") };
                    let Some(info) = nodes.iter().find(|(l, r)| l == i18n::t("Info") && (r.center().y - x.center().y).abs() < 1.).map(|n| n.1) else { panic!("no «i» beside {x:?} in {nodes:?}") };
                    let after = if lang == "ar" { x.right() <= info.left() } else { x.left() >= info.right() };
                    if !after || (x.width() - crate::metrics::button()).abs() > 0.5 { wrong.push(format!("{lang} settings: {x:?} info {info:?}")); }
                }
            }
        }
        matrix_desktop::i18n::apply(matrix_desktop::i18n::Preference::Fixed("en"), None);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn the_settings_model_row_follows_the_state() {
        for (model, name, want) in [(Model::Absent, "Download", Press::Download), (Model::Download(10), "Cancel", Press::Cancel), (Model::Installed, "Delete", Press::Delete)] {
            let mut state = Settings { model, ..Default::default() };
            let got = tap(name, &mut |ui| { speech_page(ui, &mut state, &matrix_desktop::LIGHT); state.action.take().map(|p| std::mem::discriminant(&p)) });
            if support() == Availability::Unsupported { assert!(got.is_none()); } else { assert_eq!(got, Some(std::mem::discriminant(&want)), "{name}"); }
        }
    }

    #[test]
    fn the_settings_offer_the_models_with_their_size_and_an_own_file() {
        if support() == Availability::Unsupported { return; }
        let t = &matrix_desktop::LIGHT;
        let shown = |state: &mut Settings| -> Vec<String> {
            let ctx = context();
            (0..3).map(|_| frame(&ctx, vec![], &mut |ui| speech_page(ui, state, t))).last().unwrap().into_iter().map(|n| n.0).collect()
        };
        if !matches!(support(), Availability::NeedsModel { .. }) { return; }
        let nodes = shown(&mut Settings::default());
        let default = if cfg!(any(target_os = "linux", windows)) { "Small · 190 MB" } else { "Base · 60 MB" };
        assert!(nodes.iter().any(|l| l == default), "{nodes:?}");
        let mut state = Settings { model: Model::Installed, selected: Some("own".into()), custom: Some(("own".into(), 512_000_000)), import_error: Some(Error::InvalidModel), ..Default::default() };
        let nodes = shown(&mut state);
        for want in ["From file · 512 MB", "Installed · 512 MB", "Invalid model", "Load from file"] {
            assert!(nodes.iter().any(|l| l == want), "{want}: {nodes:?}");
        }
        let mut state = Settings::default();
        let got = tap("Load from file", &mut |ui| { speech_page(ui, &mut state, t); state.action.take().map(|p| std::mem::discriminant(&p)) });
        assert_eq!(got, Some(std::mem::discriminant(&Press::Import)));
    }

    /// Rows as read from a disk holding `have`; `fetching` is the language being downloaded.
    fn rows(have: &[&str], fetching: Option<&str>) -> Vec<LangRow> {
        let have = pair(have);
        LANGS.iter().copied().filter(|l| *l != "en").map(|lang| {
            let have: Vec<_> = lang_models(lang).filter(|m| have.contains(m)).collect();
            let state = if fetching == Some(lang) { Model::Download(10) } else if have.len() == 2 { Model::Installed } else { Model::Absent };
            LangRow { lang, state, have }
        }).collect()
    }

    #[test]
    fn each_button_of_a_row_reports_its_language() {
        if support() == Availability::Unsupported { return; }
        // The only row that is not «Not installed» alone, so the first control with that name is its own.
        for (have, fetching, name, want) in [
            (&[][..], None, "Download translation models", Press::Download),
            (&["it-en"][..], None, "Delete", Press::Delete),
            (&["it-en"][..], None, "Download translation model (70 MB)", Press::Download),
            (&["it-en", "en-it"][..], None, "Delete", Press::Delete),
            (&[][..], Some("it"), "Cancel", Press::Cancel),
        ] {
            let mut state = Settings { translation: Some(rows(have, fetching)), ..Default::default() };
            let got = tap(name, &mut |ui| { translation_rows(ui, &mut state); state.translation_action.take().map(|(l, p)| (l, std::mem::discriminant(&p))) });
            assert_eq!(got, Some(("it", std::mem::discriminant(&want))), "{have:?} {name}");
        }
        let mut state = Settings { translation: Some(rows(&["de-en", "en-de"], None)), ..Default::default() };
        let got = tap("Delete", &mut |ui| { translation_rows(ui, &mut state); state.translation_action.take().map(|(l, _)| l) });
        assert_eq!(got, Some("de"));
        let ctx = context();
        let nodes = (0..3).map(|_| frame(&ctx, vec![], &mut |ui| translation_rows(ui, &mut Settings::default()))).last().unwrap();
        assert!(nodes.iter().all(|(l, _)| !l.contains(" – ")), "{nodes:?}");
    }

    const ALL: [&str; 8] = ["it-en", "en-it", "fr-en", "en-fr", "de-en", "en-de", "es-en", "en-es"];

    fn both(ui: &mut Ui, state: &mut Settings) {
        speech_page(ui, state, &matrix_desktop::LIGHT);
        translation_rows(ui, state);
    }

    /// The labels of the two pages, then those after a tap on the `n`th «i» from the top, and where the controls are.
    fn settings_info(state: &mut Settings, n: usize, ctx: &egui::Context) -> (Vec<(String, egui::Rect)>, Vec<String>) {
        let mut draw = |ui: &mut Ui| both(ui, state);
        let mut before = Vec::new();
        for _ in 0..3 { before = frame(ctx, vec![], &mut draw); }
        let mut buttons: Vec<egui::Rect> = before.iter().filter(|(l, _)| l == "Info").map(|n| n.1).collect();
        buttons.sort_by(|a, b| a.top().total_cmp(&b.top()));
        let at = buttons.get(n).unwrap_or_else(|| panic!("no «Info» {n} in {before:?}")).center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let mut nodes = Vec::new();
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![], vec![]] { nodes = frame(ctx, events, &mut draw); }
        (before, nodes.into_iter().map(|n| n.0).collect())
    }

    /// Taps `name` in a context already drawn and returns the link left for the app.
    fn tap_on(ctx: &egui::Context, name: &str, draw: &mut dyn FnMut(&mut Ui)) -> Option<matrix_desktop::SafeWebUrl> {
        let mut nodes = Vec::new();
        for _ in 0..2 { nodes = frame(ctx, vec![], draw); }
        let at = nodes.iter().find(|(l, _)| l == name).unwrap_or_else(|| panic!("no «{name}» in {nodes:?}")).1.center();
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] { frame(ctx, events, draw); }
        take_source_link(ctx)
    }

    #[test]
    fn what_is_installed_has_its_info_with_the_source_of_each_file() {
        if support() == Availability::Unsupported { return; }
        let installed = || Settings { model: Model::Installed, translation: Some(rows(&ALL, None)), ..Default::default() };
        let (before, speech) = settings_info(&mut installed(), 0, &context());
        assert_eq!(before.iter().filter(|(l, _)| l == "Info").count(), 5, "{before:?}");
        // The «i» comes after its button, as in the bubble.
        let x = |name: &str| before.iter().filter(|(l, _)| l == name).map(|n| n.1.center()).min_by(|a, b| a.y.total_cmp(&b.y)).unwrap().x;
        assert!(x("Info") > x("Delete"), "{before:?}");
        let source = format!("{} · huggingface.co", speech_models::DEFAULT);
        assert!(speech.iter().any(|l| *l == source), "{speech:?}");
        let (ctx, mut state) = (context(), installed());
        settings_info(&mut state, 0, &ctx);
        let link = tap_on(&ctx, &source, &mut |ui| both(ui, &mut state));
        assert_eq!(link.map(|url| url.as_str().to_owned()).as_deref(), Some(speech_models::model(speech_models::DEFAULT).url));
        // The second «i» is the Italian row's: its two files and no other.
        let (_, translation) = settings_info(&mut installed(), 1, &context());
        assert!(!translation.iter().any(|l| l.contains("opus-mt-fr")), "{translation:?}");
        for name in ["it-en", "en-it"] {
            let line = format!("opus-mt-{name} · github.com");
            assert!(translation.iter().any(|l| *l == line), "missing {line:?} in {translation:?}");
        }
    }

    #[test]
    fn only_the_translation_box_links_the_instructions() {
        if support() == Availability::Unsupported { return; }
        let installed = || Settings { model: Model::Installed, translation: Some(rows(&ALL, None)), ..Default::default() };
        let (_, speech) = settings_info(&mut installed(), 0, &context());
        assert!(!speech.iter().any(|l| l == "Instructions"), "{speech:?}");
        let (ctx, mut state) = (context(), installed());
        settings_info(&mut state, 1, &ctx);
        let link = tap_on(&ctx, "Instructions", &mut |ui| both(ui, &mut state));
        assert_eq!(link.map(|url| url.as_str().to_owned()).as_deref(), Some("https://github.com/meska/gnobbi/blob/main/TRANSLATION_MODELS.md"));
    }

    #[test]
    fn with_one_pair_missing_the_button_and_the_box_speak_of_that_pair_only() {
        if support() == Availability::Unsupported { return; }
        let mut state = Settings { model: Model::Installed, translation: Some(rows(&ALL[1..], None)), ..Default::default() };
        // Speech, then the Italian row.
        let (before, after) = settings_info(&mut state, 1, &context());
        assert!(before.iter().any(|(l, _)| l == "Download translation model (70 MB)"), "{before:?}");
        for line in ["Translation model.", "Italian → English", "Size: 70 MB", "License: Apache-2.0", "opus-mt-it-en · github.com"] {
            assert!(after.iter().any(|l| l == line), "missing {line:?} in {after:?}");
        }
        assert!(!after.iter().any(|l| l.contains("CC-BY") || l.starts_with("opus-mt-en")), "{after:?}");
    }

    /// The translation page with these pairs on disk, as the app reads them from the folders.
    fn translation_labels(names: &[&str]) -> Vec<String> {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = matrix_desktop::AppDirs { config: tmp.path().join("c"), data: tmp.path().join("d"), cache: tmp.path().join("k") };
        for model in pair(names) { std::fs::create_dir(matrix_desktop::models::path(&dirs, model).unwrap()).unwrap(); }
        let ctx = context();
        let mut row = crate::speech_job::Translation::new(dirs);
        let mut state = Settings { model: Model::Installed, translation: Some(row.rows(&ctx)), ..Default::default() };
        // Taller than a frame of the other tests: every row is on it.
        let nodes = (0..3).map(|_| frame(&ctx, vec![], &mut |ui| both(ui, &mut state))).last().unwrap();
        // A text is in the tree twice, as the widget and as its run of glyphs: one of each place.
        let mut seen: Vec<(String, egui::Rect)> = Vec::new();
        for (text, rect) in nodes {
            if !seen.iter().any(|(t, r)| *t == text && r.intersects(rect)) { seen.push((text, rect)); }
        }
        seen.into_iter().map(|n| n.0).collect()
    }

    fn count(labels: &[String], start: &str) -> usize { labels.iter().filter(|l| l.starts_with(start)).count() }

    const NAMES: [&str; 4] = ["Italian – English", "French – English", "German – English", "Spanish – English"];

    #[test]
    fn each_language_has_its_named_row_whatever_is_installed() {
        if support() == Availability::Unsupported { return; }
        // Pairs on disk, then how many rows are whole, half and absent.
        for (have, whole, half) in [
            (&[][..], 0, &[][..]),
            (&["it-en"], 0, &["Only Italian → English"]),
            (&["en-de"], 0, &["Only English → German"]),
            // What a note from Italian to French downloads: neither language works both ways.
            (&["it-en", "en-fr"], 0, &["Only Italian → English", "Only English → French"]),
            (&["it-en", "en-it", "en-fr"], 1, &["Only English → French"]),
            (&ALL, 4, &[]),
        ] {
            let labels = translation_labels(have);
            for name in NAMES { assert_eq!(labels.iter().filter(|l| *l == name).count(), 1, "{have:?}: {name} in {labels:?}"); }
            // The speech model is installed too, and says so.
            assert_eq!(count(&labels, "Installed · "), 1 + whole, "{have:?}: {labels:?}");
            for line in half { assert!(labels.iter().any(|l| l == line), "{have:?}: {line} in {labels:?}"); }
            assert_eq!(count(&labels, "Only "), half.len(), "{have:?}: {labels:?}");
            assert_eq!(count(&labels, "Not installed"), 4 - whole - half.len(), "{have:?}: {labels:?}");
            assert_eq!(count(&labels, "Download translation model"), 4 - whole, "{have:?}: {labels:?}");
        }
    }

    #[test]
    fn the_size_on_a_row_is_the_size_of_its_own_models() {
        if support() == Availability::Unsupported { return; }
        let labels = translation_labels(&["it-en", "en-it", "fr-en"]);
        for line in ["Installed · 139 MB", "Download translation model (62 MB)", "Download translation models (129 MB)", "Download translation models (136 MB)"] {
            assert!(labels.iter().any(|l| l == line), "{line}: {labels:?}");
        }
    }

    #[test]
    fn own_models_are_listed_with_delete_and_a_file_is_loaded_for_two_different_languages() {
        if support() == Availability::Unsupported { return; }
        let state = |to| Settings { translation: Some(Vec::new()), own: vec![("en-nl".into(), 80_000_000)], own_to: to, ..Default::default() };
        let press = |name: &str, mut s: Settings| tap(name, &mut |ui| { own_rows(ui, &mut s, &matrix_desktop::LIGHT); s.own_action.take().map(|a| match a { OwnPress::Load(f, t) => (f, t), OwnPress::Delete(p) => ("delete", if p == "en-nl" { "en-nl" } else { "?" }) }) });
        assert_eq!(press("Delete", state(None)), Some(("delete", "en-nl")));
        assert_eq!(press("Load from file", state(None)), Some(("en", "it")));
        assert_eq!(press("Load from file", state(Some("en"))), None, "the same language twice");
        let mut busy = state(None);
        (busy.own_busy, busy.own_error) = (true, Some(Error::InvalidModel));
        let ctx = context();
        let labels: Vec<String> = frame(&ctx, vec![], &mut |ui| own_rows(ui, &mut busy, &matrix_desktop::LIGHT)).into_iter().map(|n| n.0).collect();
        assert!(labels.iter().any(|l| l == "In progress") && labels.iter().any(|l| l.contains("Nederlands")) && !labels.iter().any(|l| l == "Load from file"), "{labels:?}");
    }

    #[test]
    fn all_five_languages_have_a_name_that_is_not_the_code() {
        assert_eq!(LANGS, ["it", "en", "fr", "de", "es"]);
        for code in LANGS { assert_ne!(language_name(code), *code); }
    }

    /// The texts of the settings, or of the page over them, after the slide: the two are one column each.
    fn drawer_labels(page: bool) -> Vec<(String, egui::Rect)> {
        let (t, prefs) = (&matrix_desktop::LIGHT, matrix_desktop::Preferences::default());
        let mut rail = crate::rail::State { panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(64., 2000.))), ..Default::default() };
        if page { rail.set_speech_page(true); } else { rail.set_settings(true); }
        rail.transcription.translation = cfg!(feature = "mt-local").then(|| rows(&[], None));
        let ctx = context();
        let mut nodes = Vec::new();
        for _ in 0..40 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 2000.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                if page { pages(ui.ctx(), &mut rail, &prefs, None, t); } else { crate::settings::show(ui.ctx(), &mut rail, &prefs, false, None, t); }
            });
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                nodes = update.nodes.into_iter().filter_map(|(_, n)| {
                    let b = n.bounds()?;
                    Some((n.label().or_else(|| n.value())?.to_owned(), egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
                }).collect();
            }
        }
        nodes
    }

    #[test]
    fn the_settings_have_one_entry_and_one_page_for_transcription_and_translation() {
        if support() == Availability::Unsupported { return; }
        let both = cfg!(feature = "mt-local");
        let entry = if both { "Transcription and translation" } else { "Transcription" };
        let names: Vec<String> = drawer_labels(false).into_iter().map(|n| n.0).filter(|l| l.starts_with("Transcription") || l == "Translation").collect();
        assert_eq!(names, [entry]);
        let page = drawer_labels(true);
        let top = |name: &str| page.iter().filter(|(l, _)| l == name).map(|n| n.1.top()).min_by(f32::total_cmp);
        assert!(top("Language").is_some(), "{page:?}");
        if both {
            let order = ["Transcription", "Language", "Translation", "Italian – English", "Translate to"].map(|n| top(n).unwrap_or_else(|| panic!("no «{n}» in {page:?}")));
            assert!(order.is_sorted(), "{order:?}");
        } else {
            // One part only: the page title names it, no heading repeats it.
            for name in ["Transcription", "Translation", "Translate to"] { assert!(top(name).is_none(), "{name}: {page:?}"); }
        }
    }

    /// 436 pt at zoom 150 is 291 pt: the settings row leaves 182 pt between its icon and «›», the page header 227.
    #[test]
    fn the_joint_name_stays_on_one_line_on_a_zoomed_phone_in_every_language() {
        let ctx = context();
        frame(&ctx, vec![], &mut |_| {});
        let long: Vec<String> = i18n::LANGUAGES.iter().filter_map(|l| {
            let text = i18n::tr(l.code, "", "Transcription and translation");
            let width = |size| ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), egui::FontId::proportional(size), egui::Color32::WHITE).size().x);
            let (row, head) = (width(14.), width(17.));
            (row > 182. || head > 227.).then(|| format!("{}: {text} (row {row:.0}, header {head:.0})", l.code))
        }).collect();
        assert!(long.is_empty(), "{}", long.join("\n"));
    }
}
