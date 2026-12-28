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
    /// Consent for the models of a language pair, with their size in MB.
    ConsentPair(u64),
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

fn download() -> &'static str { i18n::t("Download · 60 MB") }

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
                Row::Consent => if button(ui, download()) { return Some(Press::Download); },
                Row::ConsentPair(mb) => if button(ui, &i18n::t("Download · {n} MB").replace("{n}", &mb.to_string())) { return Some(Press::Download); },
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
    /// With the state, the bytes of the pairs on disk.
    pub translation: Option<(Model, u64)>,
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
        && let Some(press) = model_row(ui, state.model, i18n::t("Installed · 60 MB"), download())
    {
        state.action = Some(press);
    }
    if let Some((model, have)) = state.translation {
        crate::settings::section(ui, i18n::t("Translation"), t);
        let mb = |bytes: u64| (bytes / 1_000_000).to_string();
        let installed = i18n::t("Installed · {n} MB").replace("{n}", &mb(have));
        let fetch = i18n::t("Download · {n} MB").replace("{n}", &mb(crate::speech_job::translation_bytes() - have));
        // Only some pairs (a note downloaded them): they can be removed, the row below fetches the rest.
        if model == Model::Absent && have > 0
            && let Some(press) = model_row(ui, Model::Installed, &installed, &fetch) { state.translation_action = Some(press); }
        if let Some(press) = model_row(ui, model, &installed, &fetch) { state.translation_action = Some(press); }
    }
}

fn model_row(ui: &mut Ui, model: Model, installed: &str, fetch: &str) -> Option<Press> {
    let (status, label, press) = match model {
        Model::Absent => (i18n::t("Not installed").to_owned(), fetch, Press::Download),
        Model::Download(n) => (progress(n, true), i18n::t("Cancel"), Press::Cancel),
        Model::Installed => (installed.to_owned(), i18n::t("Delete"), Press::Delete),
    };
    let mut pressed = None;
    ui.horizontal(|ui| {
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            if button(ui, label) { pressed = Some(press); }
            ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(status).wrap());
            });
        });
    });
    pressed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::touch_menu::Action;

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
        for busy in [Row::ConsentPair(1), Row::Download(1), Row::Running(None)] { assert_eq!(under(busy), None); }
    }

    #[test]
    fn the_pair_consent_shows_its_size_and_reports_the_press() {
        let t = &matrix_desktop::LIGHT;
        for (name, want) in [("Download · 132 MB", Press::Download), ("Cancel", Press::Cancel)] {
            assert_eq!(tap(name, &mut |ui| bubble(ui, &Row::ConsentPair(132), t).map(|p| std::mem::discriminant(&p))), Some(std::mem::discriminant(&want)));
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
        let states = [Row::Consent, Row::ConsentPair(132), Row::Download(100), Row::Queued, Row::Running(None), Row::Running(Some(100)),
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
        let size = (crate::speech_job::translation_bytes() / 1_000_000).to_string();
        let fetch = format!("Download · {size} MB");
        for (model, name, want) in [(Model::Absent, fetch.as_str(), Press::Download), (Model::Download(10), "Cancel", Press::Cancel), (Model::Installed, "Delete", Press::Delete)] {
            // The speech row is installed and shows «Delete»: its press goes to `action`, never to the translation one.
            let have = if model == Model::Installed { crate::speech_job::translation_bytes() } else { 0 };
            let mut state = Settings { model: Model::Download(0), translation: Some((model, have)), ..Default::default() };
            if matches!(model, Model::Download(_)) { state.model = Model::Installed; }
            if matches!(model, Model::Installed) { state.model = Model::Absent; }
            let got = tap(name, &mut |ui| { settings(ui, &mut state, t); state.translation_action.take().map(|p| std::mem::discriminant(&p)) });
            assert_eq!(got, Some(std::mem::discriminant(&want)), "{name}");
        }
        // Some pairs came with a note: they can be removed, and the rest downloaded.
        let have = 70_000_000;
        let rest = format!("Download · {} MB", (crate::speech_job::translation_bytes() - have) / 1_000_000);
        for (name, want) in [("Delete", Press::Delete), (rest.as_str(), Press::Download)] {
            let mut state = Settings { model: Model::Download(0), translation: Some((Model::Absent, have)), ..Default::default() };
            let got = tap(name, &mut |ui| { settings(ui, &mut state, t); state.translation_action.take().map(|p| std::mem::discriminant(&p)) });
            assert_eq!(got, Some(std::mem::discriminant(&want)), "{name}");
        }
        let mut hidden = Settings::default();
        let ctx = context();
        let nodes = (0..3).map(|_| frame(&ctx, vec![], &mut |ui| settings(ui, &mut hidden, t))).last().unwrap();
        assert!(!nodes.iter().any(|(l, _)| *l == fetch || l == "Translation"), "{nodes:?}");
    }

    #[test]
    fn all_five_languages_have_a_name_that_is_not_the_code() {
        assert_eq!(LANGS, ["it", "en", "fr", "de", "es"]);
        for code in LANGS { assert_ne!(language_name(code), *code); }
    }
}
