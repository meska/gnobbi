//! Voice note controls. An absent row leaves the waveform untouched.
use crate::{list::rgb, speech_job::{speech_model, translation_models}, touch_menu::Action};
use eframe::egui::{self, RichText, Ui};
use matrix_desktop::{DesignTokens, i18n, models::Model as Catalogued};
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
pub enum Error { TooLong, Cpu, Language, Network, Storage, Invalid, Failed, Translation }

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
        }
    }
}

#[derive(Clone)]
pub enum Row {
    Consent, Download(u8), Queued, Running(Option<u8>),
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
        Some(Row::Consent | Row::ConsentPair(_) | Row::Download(_) | Row::Queued | Row::Running(_)) => None,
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
    Speech,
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
    pub fn speech() -> Self { if transcribe::backend() == Backend::Apple { Self::SystemSpeech } else { Self::Speech } }

    fn label(&self) -> String {
        match self {
            Self::Speech => i18n::t("Download speech model ({n} MB)").replace("{n}", &mb(speech_model().size).to_string()),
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
            Self::Speech => vec![i18n::t("Speech recognition model.").to_owned(), once(), heard(), size(mb(speech_model().size)), license(speech_model().license)],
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
            Self::Speech => vec![speech_model()],
            Self::SystemSpeech => vec![],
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
fn info(ui: &mut Ui, what: &Download) {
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
            });
        });
    });
}

fn source(ui: &mut Ui, model: &Catalogued) {
    let Some(url) = matrix_desktop::SafeWebUrl::parse(model.url) else { return };
    let host = model.url.split('/').nth(2).unwrap_or_default();
    let text = RichText::new(format!("{} · {host}", model.id)).color(ui.visuals().hyperlink_color);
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
                Row::Consent => if offer(ui, &Download::speech()) { return Some(Press::Download); },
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
            button(ui, i18n::t("Cancel")).then_some(Press::Cancel)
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
        _ => code,
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model { #[default] Absent, Download(u8), Installed }

#[derive(Default)]
pub struct Settings {
    pub language: Option<&'static str>,
    pub model: Model,
    pub action: Option<Press>,
    /// `None` hides the translation row (feature `mt-local` off).
    /// With the state, the pairs on disk.
    pub translation: Option<(Model, Vec<&'static Catalogued>)>,
    pub translation_action: Option<Press>,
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
    if matches!(backend, Availability::NeedsModel { .. })
        && let Some(press) = model_row(ui, state.model, &installed_label(mb(speech_model().size)), &Download::speech())
    {
        state.action = Some(press);
    }
    if let Some((model, have)) = &state.translation {
        crate::settings::section(ui, i18n::t("Translation"), t);
        let installed = installed_label(total_mb(have));
        let missing: Vec<_> = translation_models().filter(|m| !have.contains(m)).collect();
        // Only some pairs (a note downloaded them): they can be removed, the row below fetches the rest.
        if *model == Model::Absent && !have.is_empty()
            && let Some(press) = model_row(ui, Model::Installed, &installed, &Download::Translation(have)) { state.translation_action = Some(press); }
        // Each row's button and box speak of its own pairs: those on disk, or those still to fetch.
        let what = if *model == Model::Installed || missing.is_empty() { have } else { &missing };
        if let Some(press) = model_row(ui, *model, &installed, &Download::Translation(what)) { state.translation_action = Some(press); }
    }
}

fn installed_label(mb: u64) -> String { i18n::t("Installed · {n} MB").replace("{n}", &mb.to_string()) }

fn model_row(ui: &mut Ui, model: Model, installed: &str, what: &Download) -> Option<Press> {
    let (status, label, press) = match model {
        Model::Absent => (i18n::t("Not installed").to_owned(), None, Press::Download),
        Model::Download(n) => (progress(n, true), Some(i18n::t("Cancel")), Press::Cancel),
        Model::Installed => (installed.to_owned(), Some(i18n::t("Delete")), Press::Delete),
    };
    let need = width(ui, &label.map_or_else(|| what.label(), str::to_owned));
    let mut pressed = false;
    let mut row = |ui: &mut Ui, status: Option<&str>| {
        ui.horizontal(|ui| {
            ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                // At the end of the row, but in reading order: the button, then its «i», as in the bubble.
                let size = egui::vec2((need.ceil() + 1.).min(ui.available_width()), crate::metrics::button());
                ui.allocate_ui_with_layout(size, crate::dir::row(egui::Align::Center), |ui| match label {
                    Some(label) => { pressed |= button(ui, label); info(ui, what); }
                    None => pressed |= offer(ui, what),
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
    pressed.then_some(press)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::touch_menu::Action;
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
        let at = nodes.iter().find(|(l, _)| l.contains(name)).unwrap_or_else(|| panic!("no control «{name}» in {nodes:?}")).1.center();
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
            for busy in [Row::Consent, Row::Download(1), Row::Queued, Row::Running(None)] { assert!(menu(supported, Some(&busy)).is_none()); }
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
        for hidden in [Row::Consent, Row::Running(None), Row::Empty] { assert_eq!(offer(true, "en", &hidden), None); }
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
        let states = [Row::Consent, Row::ConsentPair(pair(&["it-en", "en-fr"])), Row::Download(100), Row::Queued, Row::Running(None), Row::Running(Some(100)),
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
        let (before, after) = info(&mut |ui| { bubble(ui, &Row::Consent, t); });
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
        assert_eq!(pressed("Download", Row::Consent), Some(std::mem::discriminant(&Press::Download)));
        assert_eq!(pressed("Cancel", Row::Consent), Some(std::mem::discriminant(&Press::Cancel)));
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

    #[test]
    fn the_settings_model_row_follows_the_state() {
        let t = &matrix_desktop::LIGHT;
        for (model, name, want) in [(Model::Absent, "Download", Press::Download), (Model::Download(10), "Cancel", Press::Cancel), (Model::Installed, "Delete", Press::Delete)] {
            let mut state = Settings { model, ..Default::default() };
            let got = tap(name, &mut |ui| { settings(ui, &mut state, t); state.action.take().map(|p| std::mem::discriminant(&p)) });
            if support() == Availability::Unsupported { assert!(got.is_none()); } else { assert_eq!(got, Some(std::mem::discriminant(&want)), "{name}"); }
        }
    }

    #[test]
    fn the_translation_row_is_hidden_until_asked_and_follows_its_state() {
        let t = &matrix_desktop::LIGHT;
        if support() == Availability::Unsupported { return; }
        let size = mb(crate::speech_job::translation_bytes()).to_string();
        let fetch = format!("Download translation models ({size} MB)");
        for (model, name, want) in [(Model::Absent, fetch.as_str(), Press::Download), (Model::Download(10), "Cancel", Press::Cancel), (Model::Installed, "Delete", Press::Delete)] {
            // The speech row is installed and shows «Delete»: its press goes to `action`, never to the translation one.
            let have = if model == Model::Installed { translation_models().collect() } else { vec![] };
            let mut state = Settings { model: Model::Download(0), translation: Some((model, have)), ..Default::default() };
            if matches!(model, Model::Download(_)) { state.model = Model::Installed; }
            if matches!(model, Model::Installed) { state.model = Model::Absent; }
            let got = tap(name, &mut |ui| { settings(ui, &mut state, t); state.translation_action.take().map(|p| std::mem::discriminant(&p)) });
            assert_eq!(got, Some(std::mem::discriminant(&want)), "{name}");
        }
        // Some pairs came with a note: they can be removed, and the rest downloaded.
        let rest = format!("Download translation models ({} MB)", total_mb(&pair(&ALL[1..7])));
        for (name, want) in [("Delete", Press::Delete), (rest.as_str(), Press::Download)] {
            let mut state = Settings { model: Model::Download(0), translation: Some((Model::Absent, pair(&["it-en", "en-es"]))), ..Default::default() };
            let got = tap(name, &mut |ui| { settings(ui, &mut state, t); state.translation_action.take().map(|p| std::mem::discriminant(&p)) });
            assert_eq!(got, Some(std::mem::discriminant(&want)), "{name}");
        }
        let mut hidden = Settings::default();
        let ctx = context();
        let nodes = (0..3).map(|_| frame(&ctx, vec![], &mut |ui| settings(ui, &mut hidden, t))).last().unwrap();
        assert!(!nodes.iter().any(|(l, _)| *l == fetch || l == "Translation"), "{nodes:?}");
    }

    /// The translation field of the settings with these pairs on disk.
    fn on_disk(names: &[&str]) -> Vec<&'static Catalogued> { pair(names) }

    const ALL: [&str; 8] = ["it-en", "en-it", "fr-en", "en-fr", "de-en", "en-de", "es-en", "en-es"];

    /// The labels of the settings, then those after a tap on the `n`th «i» from the top, and where the controls are.
    fn settings_info(state: &mut Settings, n: usize, ctx: &egui::Context) -> (Vec<(String, egui::Rect)>, Vec<String>) {
        let t = &matrix_desktop::LIGHT;
        let mut draw = |ui: &mut Ui| settings(ui, state, t);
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
        let installed = || Settings { model: Model::Installed, translation: Some((Model::Installed, on_disk(&ALL))), ..Default::default() };
        let (before, speech) = settings_info(&mut installed(), 0, &context());
        assert_eq!(before.iter().filter(|(l, _)| l == "Info").count(), 2, "{before:?}");
        // The «i» comes after its button, as in the bubble.
        let x = |name: &str| before.iter().filter(|(l, _)| l == name).map(|n| n.1.center()).min_by(|a, b| a.y.total_cmp(&b.y)).unwrap().x;
        assert!(x("Info") > x("Delete"), "{before:?}");
        assert!(speech.iter().any(|l| l == "ggml-base-q5_1 · huggingface.co"), "{speech:?}");
        let (ctx, mut state) = (context(), installed());
        settings_info(&mut state, 0, &ctx);
        let link = tap_on(&ctx, "ggml-base-q5_1 · huggingface.co", &mut |ui| settings(ui, &mut state, &matrix_desktop::LIGHT));
        assert_eq!(link.map(|url| url.as_str().to_owned()).as_deref(), Some(speech_model().url));
        let (_, translation) = settings_info(&mut installed(), 1, &context());
        for name in ALL {
            let line = format!("opus-mt-{name} · github.com");
            assert!(translation.iter().any(|l| *l == line), "missing {line:?} in {translation:?}");
        }
    }

    #[test]
    fn with_one_pair_missing_the_button_and_the_box_speak_of_that_pair_only() {
        if support() == Availability::Unsupported { return; }
        let mut state = Settings { model: Model::Installed, translation: Some((Model::Absent, on_disk(&ALL[1..]))), ..Default::default() };
        // Speech, what is installed, what is missing.
        let (before, after) = settings_info(&mut state, 2, &context());
        assert!(before.iter().any(|(l, _)| l == "Download translation model (70 MB)"), "{before:?}");
        for line in ["Translation model.", "Italian → English", "Size: 70 MB", "License: Apache-2.0", "opus-mt-it-en · github.com"] {
            assert!(after.iter().any(|l| l == line), "missing {line:?} in {after:?}");
        }
        assert!(!after.iter().any(|l| l.contains("CC-BY") || l.starts_with("opus-mt-en")), "{after:?}");
    }

    #[test]
    fn all_five_languages_have_a_name_that_is_not_the_code() {
        assert_eq!(LANGS, ["it", "en", "fr", "de", "es"]);
        for code in LANGS { assert_ne!(language_name(code), *code); }
    }
}
