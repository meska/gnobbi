//! Settings drawer: the saved preferences the GPUI app offers for look and behaviour. Every change is written at once.
use crate::list::rgb;
use eframe::egui::{self, Sense, Vec2};
use matrix_desktop::i18n::{self, t as tr};
use matrix_desktop::{AppDirs, DesignTokens, Preferences};

#[cfg(test)]
thread_local! { pub static FORCE_OS: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) }; }

/// The system the settings pages are drawn for (`std::env::consts::OS`; tests pick another one).
pub fn os() -> &'static str {
    #[cfg(test)]
    if let Some(os) = FORCE_OS.get() { return os; }
    std::env::consts::OS
}

/// The shared switch: fixed positive label, track on the right, on means active.
pub fn switch(ui: &mut egui::Ui, label: &str, on: &mut bool, t: &DesignTokens) -> bool {
    switch_with(ui, label, on, t, |ui| { wrapped_label(ui, label); })
}

/// A switch row: the whole of it is the one click target, the track included.
fn switch_with(ui: &mut egui::Ui, label: &str, on: &mut bool, t: &DesignTokens, name: impl FnOnce(&mut egui::Ui)) -> bool {
    clickable_row(ui, |ui| {
        let resp = ui.response().on_hover_cursor(egui::CursorIcon::PointingHand);
        let changed = resp.clicked();
        *on ^= changed;
        ui.horizontal(|ui| {
            ui.set_min_height(crate::mobile::target(0.));
            ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                let (rect, _) = ui.allocate_exact_size(TOGGLE, Sense::hover());
                track(ui, rect, *on, resp.has_focus(), t);
                name(ui);
            });
        });
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Switch, resp.enabled(), *on, label));
        changed
    }).inner
}

/// A row that takes the clicks its own controls leave: its text is not selectable, so a tap on it counts too.
pub fn clickable_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<R> {
    ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
        ui.style_mut().interaction.selectable_labels = false;
        add(ui)
    })
}

/// [`switch`] whose label is an address: one line, cut with «…» when it does not fit, so the switch stays in place.
fn address_switch(ui: &mut egui::Ui, address: &str, on: &mut bool, t: &DesignTokens) -> bool {
    switch_with(ui, address, on, t, |ui| {
        ui.with_layout(crate::dir::row(egui::Align::Center), |ui| ui.add(egui::Label::new(address).truncate()));
    })
}

/// «Notifications via email» for the account page: one heading, then a row per address (the same form with one address or many); the address flipped this frame, with its new state.
pub fn email_notifications(ui: &mut egui::Ui, rows: &[(String, bool)], t: &DesignTokens) -> Option<(String, bool)> {
    if rows.is_empty() {
        return None;
    }
    section(ui, tr("Notifications via email"), t);
    let mut flipped = None;
    for (address, on) in rows {
        let mut now = *on;
        if address_switch(ui, address, &mut now, t) {
            flipped = Some((address.clone(), now));
        }
    }
    flipped
}

/// The size of the switch.
pub const TOGGLE: Vec2 = Vec2::new(36., 20.);

/// The switch's track and knob, painted in `rect` ([`TOGGLE`] big).
pub fn paint_toggle(painter: &egui::Painter, rect: egui::Rect, on: bool, track: egui::Color32, knob: egui::Color32) {
    let at = if on { 26. } else { 10. };
    painter.rect_filled(rect, 10., track);
    painter.circle_filled(crate::dir::flip_pos(rect, egui::pos2(rect.left() + at, rect.center().y)), 8., knob);
}

/// [`paint_toggle`] in the theme's colours, ringed when it has the keyboard.
fn track(ui: &egui::Ui, rect: egui::Rect, on: bool, focus: bool, t: &DesignTokens) {
    paint_toggle(ui.painter(), rect, on, rgb(if on { t.accent } else { t.disabled }), rgb(t.on_accent));
    if focus {
        ui.painter().rect_stroke(rect.expand(2.), 12., egui::Stroke::new(1.5, rgb(t.accent)), egui::StrokeKind::Outside);
    }
}

/// The switch alone; `label` is what a screen reader says.
pub fn toggle(ui: &mut egui::Ui, label: &str, on: &mut bool, t: &DesignTokens) -> bool {
    let (rect, resp) = ui.allocate_exact_size(TOGGLE, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.clicked() {
        *on = !*on;
    }
    track(ui, rect, *on, resp.has_focus(), t);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Switch, true, *on, label));
    resp.clicked()
}

/// Section title of the drawer.
pub fn section(ui: &mut egui::Ui, title: &str, t: &DesignTokens) {
    ui.add_space(14.);
    ui.label(egui::RichText::new(title).size(13.).strong().color(rgb(t.accent)));
}

/// A row that opens another drawer: icon, label, «›» on the right.
pub fn nav_row(ui: &mut egui::Ui, label: &str, icon: crate::icons::Icon, t: &DesignTokens) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), crate::metrics::button() + 8.), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect, 8., rgb(t.input));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8., egui::Stroke::new(1.5, rgb(t.accent)), egui::StrokeKind::Inside);
    }
    let flip = |p| crate::dir::flip_pos(rect, p);
    crate::icons::paint(ui.painter(), flip(rect.left_center() + Vec2::new(20., 0.)), icon, false, crate::metrics::get().icon + 4., rgb(t.secondary));
    ui.painter().text(flip(rect.left_center() + Vec2::new(44., 0.)), crate::dir::align(egui::Align2::LEFT_CENTER), label, egui::FontId::proportional(14.), rgb(t.text));
    crate::icons::paint(ui.painter(), flip(rect.right_center() - Vec2::new(16., 0.)), crate::icons::Icon::CaretRight, false, crate::metrics::get().icon - 2., rgb(t.secondary));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    resp
}

/// The scrolling column of a page opened from the settings, with their margins.
#[cfg(feature = "calls")]
pub fn page_body(ui: &mut egui::Ui, rect: egui::Rect, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 8, bottom: 20 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.;
                add(ui);
            });
        });
    });
}

/// The row label, placed after the control so that it wraps in the width the control leaves (long translations).
pub fn wrapped_label(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.with_layout(crate::dir::row(egui::Align::Center), |ui| ui.add(egui::Label::new(label).wrap())).inner
}

/// One choice among a few: fixed label, the list on the right.
pub fn choice(ui: &mut egui::Ui, label: &str, selected: &str, add: impl FnOnce(&mut egui::Ui)) {
    choice_in(ui, label, label, selected, add);
}

/// [`choice`] for a label that appears more than once on the page: `scope` tells the lists apart.
pub(super) fn choice_in(ui: &mut egui::Ui, scope: &str, label: &str, selected: &str, add: impl FnOnce(&mut egui::Ui)) {
    choice_row(ui, scope, label, selected, false, add);
}

/// [`choice`] whose value is as long as the system likes (a device name): the closed list keeps its
/// width and cuts it with «…».
pub(super) fn choice_cut(ui: &mut egui::Ui, label: &str, selected: &str, add: impl FnOnce(&mut egui::Ui)) {
    choice_row(ui, label, label, selected, true, add);
}

fn choice_row(ui: &mut egui::Ui, scope: &str, label: &str, selected: &str, cut: bool, add: impl FnOnce(&mut egui::Ui)) {
    // One row when the label fits beside the list, else the list goes under it; a label never breaks inside a word.
    let natural = egui::WidgetText::from(label).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Body).size().x;
    let width = ui.available_width();
    crate::metrics::adaptive_row(ui, ("choice", scope), crate::metrics::get().gap, |row| {
        let mut name = None;
        // Not `wrapped_label`: its row layout takes all the height it is offered, a gap under every choice.
        row.elastic(natural.min(width), |ui| name = Some(ui.add(egui::Label::new(label).wrap()).id));
        row.end(|ui| {
            let mut width = CHOICE_WIDTH.min(width);
            if cut {
                ui.set_max_width(width);
            } else if crate::choice_sheet::phone(ui.ctx()) {
                // A drop-down grows with its value by itself; the phone's closed list is told how wide.
                width = width.max(crate::choice_sheet::closed_width(ui, selected).min(ui.ctx().content_rect().width() - 40.));
            }
            let mut list = egui::ComboBox::from_id_salt(scope);
            if cut {
                list = list.truncate();
            }
            let combo = crate::choice_sheet::show(ui, scope, label, selected, width, list, |ui| crate::dir::scope(ui, add));
            if let Some(name) = name {
                combo.labelled_by(name);
            }
        });
    });
}

const CHOICE_WIDTH: f32 = 150.;

/// The state of the updater and, when it can be asked, «Update». True when pressed.
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos"))]
fn update_line(ui: &mut egui::Ui, text: String, offer: bool) -> bool {
    let label = tr("Update");
    let width = if offer { crate::metrics::button_width(ui, label) } else { 0. };
    crate::metrics::action_row(ui, text, width, |ui| offer && ui.button(label).clicked())
}

/// «Update available · v» with «Update», then the same control as under the room list. Nothing when idle.
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos"))]
fn update_row(ui: &mut egui::Ui, dirs: Option<&AppDirs>, t: &DesignTokens) {
    use matrix_desktop::update::{self, Status};
    let pressed = match update::status() {
        Status::Idle => false,
        Status::Available { version } => update_line(ui, update::indicator_row(&version), true),
        status => crate::update_button::control(ui, &status, update::retryable(), t),
    };
    if pressed && let Some(d) = dirs {
        update::start_update(d.clone(), matrix_engine::lock_for_update);
    }
}

/// «Download automatico»: a limit per kind. A phone has two groups, mobile data and Wi-Fi; the desktop one, which is the Wi-Fi one.
fn auto_download(ui: &mut egui::Ui, auto: &mut matrix_desktop::auto_download::AutoDownload) -> bool {
    use matrix_desktop::auto_download::{Kind, Limit, Network};
    let phone = matrix_desktop::Preferences::phone_os(os());
    let mut changed = false;
    for net in Network::ALL {
        if !phone && net == Network::Mobile {
            continue;
        }
        if phone {
            ui.add_space(crate::metrics::get().gap);
            ui.label(egui::RichText::new(tr(if net == Network::Mobile { "Mobile network" } else { "Wi-Fi" })).strong());
        }
        for kind in Kind::ALL {
            let current = auto.limit(kind, net);
            choice_in(ui, &format!("auto-download-{net:?}-{kind:?}"), kind.label(), current.label(), |ui| {
                for limit in Limit::ALL {
                    if crate::choice_sheet::entry(ui, limit == current, limit.label()).clicked() {
                        auto.set(kind, net, limit);
                        changed = true;
                    }
                }
            });
        }
    }
    changed
}

/// «500 MB», «2 GB», «1.4 GB»: whole MB below 1 GB.
fn size_label(bytes: u64) -> String {
    let gb = bytes as f64 / (1u64 << 30) as f64;
    if gb < 1. {
        format!("{} MB", (bytes + (1 << 19)) >> 20)
    } else {
        format!("{} GB", (gb * 10.).round() / 10.)
    }
}

/// «Cache dei media»: the largest size, then the space taken with «Clear». Returns (size changed, clear asked).
fn media_cache(ui: &mut egui::Ui, mb: &mut u32, used: Option<u64>) -> (bool, bool) {
    let (mut changed, mut clear) = (false, false);
    ui.scope(|ui| {
        // All the sizes at once, also with touch-sized rows: the default list height hides the largest.
        let rows = matrix_desktop::MEDIA_CACHE_MB.len() as f32;
        ui.spacing_mut().combo_height = rows * (crate::metrics::button() + ui.spacing().item_spacing.y);
        choice(ui, tr("Media cache"), &size_label(u64::from(*mb) << 20), |ui| {
            for offered in matrix_desktop::MEDIA_CACHE_MB {
                if crate::choice_sheet::entry(ui, offered == *mb, size_label(u64::from(offered) << 20)).clicked() {
                    *mb = offered;
                    changed = true;
                }
            }
        });
    });
    ui.horizontal(|ui| {
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            let button = ui.button(tr("Clear"));
            button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{}: {}", tr("Media cache"), tr("Clear"))));
            clear = button.clicked();
            let used = used.map_or_else(|| "–".to_owned(), size_label);
            wrapped_label(ui, &format!("{}: {used}", tr("Space used")));
        });
    });
    (changed, clear)
}

/// Draws the drawer beside the rail; returns the new preferences when something was changed (already saved).
pub fn show(ctx: &egui::Context, rail: &mut crate::rail::State, prefs: &Preferences, several_accounts: bool, dirs: Option<&AppDirs>, t: &DesignTokens) -> Option<Preferences> {
    let mut p = prefs.clone();
    let mut changed = false;
    let (mut devices, mut accounts, mut customize, mut feedback, mut about) = (false, false, false, false, false);
    let (mut transcription, mut ignored) = (false, false);
    #[cfg(feature = "calls")]
    let (mut call_audio, mut call_test) = (false, false);
    // One column: the pages that return here («‹») slide over this one, which stays under them.
    let under = crate::layout::compact(ctx) && (rail.accounts || rail.devices || rail.customize || rail.call_audio || rail.call_test_open || rail.about || rail.password || rail.speech_page || rail.ignored);
    let closed = crate::rail::drawer(ctx, rail.panel, "settings-drawer", tr("Settings"), rail.settings || under, t, |ui, rect| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.;
                    section(ui, tr("Account and security"), t);
                    accounts = nav_row(ui, tr("Account"), crate::icons::Icon::Users, t).clicked();
                    devices = nav_row(ui, tr("Devices"), crate::icons::Icon::Desktop, t).clicked();
                    customize = nav_row(ui, tr("Customize"), crate::icons::Icon::Palette, t).clicked();
                    section(ui, tr("Privacy"), t);
                    ignored = nav_row(ui, tr("Ignored users"), crate::icons::Icon::Users, t).clicked();
                    section(ui, tr("Chat"), t);
                    changed |= switch(ui, tr("Read receipts"), &mut p.read_receipts, t);
                    changed |= switch(ui, tr("Hide deleted messages"), &mut p.hide_redacted, t);
                    changed |= switch(ui, tr("Show status messages"), &mut p.show_status, t);
                    changed |= switch(ui, tr("Message preview"), &mut p.message_preview, t);
                    changed |= switch(ui, tr("Link previews"), &mut p.link_previews, t);
                    if several_accounts {
                        changed |= switch(ui, tr("One list for all accounts"), &mut p.unified_list, t);
                        // Only meaningful with the merged list: greyed out (not hidden) while it is off.
                        ui.add_enabled_ui(p.unified_list, |ui| changed |= switch(ui, tr("Show rooms of all accounts"), &mut p.unified_all, t));
                    }
                    #[cfg(feature = "stt-whisper")]
                    if crate::transcription::support() != matrix_engine::transcribe::Availability::Unsupported {
                        transcription = nav_row(ui, crate::transcription::title(), crate::icons::Icon::Microphone, t).clicked();
                    }
                    section(ui, tr("Automatic download"), t);
                    changed |= auto_download(ui, &mut p.auto_download);
                    changed |= switch(ui, tr("Load maps automatically"), &mut p.auto_maps, t);
                    if os() == "linux" { changed |= switch(ui, tr("System player"), &mut p.system_video, t); }
                    // The size is read again each time the drawer comes on screen.
                    let (seen, pass) = (egui::Id::new("media-cache-seen"), ui.ctx().cumulative_pass_nr());
                    if ui.ctx().data(|d| d.get_temp::<u64>(seen)).is_none_or(|last| last + 1 < pass) {
                        matrix_engine::media_cache::refresh();
                    }
                    ui.ctx().data_mut(|d| d.insert_temp(seen, pass));
                    let (resized, clear) = media_cache(ui, &mut p.media_cache_mb, matrix_engine::media_cache::used());
                    changed |= resized;
                    if clear {
                        matrix_engine::media_cache::clear();
                    }
                    section(ui, tr("Notifications"), t);
                    changed |= switch(ui, tr("Notifications"), &mut p.notifications, t);
                    let push = crate::push_choice::providers();
                    if let Some((_, shown)) = push.items.get(push.current) {
                        choice(ui, tr("Push"), shown, |ui| {
                            for (i, (id, label)) in push.items.iter().enumerate() {
                                if crate::choice_sheet::entry(ui, i == push.current, label).clicked() {
                                    crate::push_choice::select(id);
                                }
                            }
                        });
                        if matrix_desktop::push::discovery_failed() {
                            ui.label(tr("Push not available"));
                        }
                    }
                    #[cfg(feature = "calls")]
                    {
                        changed |= crate::calls::settings(ui, &mut p, t);
                        call_audio = nav_row(ui, tr("Audio"), crate::icons::Icon::SpeakerHigh, t).clicked();
                        call_test = nav_row(ui, tr("Call test"), crate::icons::Icon::Phone, t).clicked();
                    }
                    // A phone has no tray: the section is there only when something is under it.
                    let tray = !Preferences::phone_os(os());
                    // The updater engine exists on Linux, Windows, the macOS Developer ID app and the Android `direct` build (store builds have no updater).
                    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos"))]
                    let updates = (cfg!(not(any(target_os = "android", target_os = "macos"))) && !matrix_desktop::update::store_managed()) || matrix_desktop::update::self_updates();
                    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos")))]
                    let updates = false;
                    if tray || updates {
                        section(ui, tr("System"), t);
                    }
                    if tray {
                        changed |= switch(ui, tr("Close to tray"), &mut p.close_to_tray, t);
                    }
                    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos"))]
                    if updates {
                        changed |= switch(ui, tr("Automatic updates"), &mut p.update_check_enabled, t);
                        update_row(ui, dirs, t);
                    }
                    #[cfg(target_os = "linux")]
                    {
                        use matrix_desktop::desktop_entry::detect::{Env, needs_menu_entry};
                        let id = egui::Id::new("desktop-entry-result");
                        // Filesystem read once, redone after a click, not every frame.
                        let need_id = egui::Id::new("desktop-entry-needed");
                        let needed = match ui.ctx().data(|data| data.get_temp::<bool>(need_id)) {
                            Some(v) => v,
                            None => {
                                let v = needs_menu_entry(&Env::from_process());
                                ui.ctx().data_mut(|data| data.insert_temp(need_id, v));
                                v
                            }
                        };
                        if needed && ui.button(tr("Add to menu")).clicked() {
                            let installed = crate::desktop_entry::install(p.icon).is_ok();
                            let opted_in = installed && (!p.desktop_entry_dont_ask || dirs.is_some_and(|d| { Preferences::update_later(d, |saved| saved.desktop_entry_dont_ask = false, |_| {}); true }));
                            ui.ctx().data_mut(|data| {
                                data.insert_temp(id, opted_in);
                                data.insert_temp(need_id, needs_menu_entry(&Env::from_process()));
                            });
                            if opted_in && p.desktop_entry_dont_ask {
                                p.desktop_entry_dont_ask = false;
                                changed = true;
                            }
                        }
                        if let Some(ok) = ui.ctx().data(|data| data.get_temp::<bool>(id)) {
                            ui.label(if ok { tr("Added to menu") } else { tr("Could not add to menu") });
                        }
                    }
                    feedback = nav_row(ui, tr("Send feedback"), crate::icons::Icon::ChatCircleDots, t).clicked();
                    about = nav_row(ui, i18n::t_ctx("menu", "About Gnobbi"), crate::icons::Icon::Info, t).clicked();
                });
            });
        });
    });
    rail.feedback |= feedback;
    if closed {
        rail.settings = false;
    }
    if devices {
        rail.set_devices(true);
    }
    if accounts {
        rail.set_accounts(true);
    }
    if customize {
        rail.set_customize(true);
    }
    #[cfg(feature = "calls")]
    if call_audio {
        rail.set_call_audio(true);
    } else if call_test {
        rail.set_call_test(true);
    }
    if about {
        rail.set_about(true);
    }
    if transcription {
        rail.set_speech_page(true);
    }
    if ignored {
        rail.set_ignored(true);
    }
    if !changed {
        return None;
    }
    persist(dirs, &p);
    Some(p)
}

/// Saves what the settings drawers change, field by field, so a setting they do not know is never rewritten.
pub fn persist(dirs: Option<&AppDirs>, p: &Preferences) {
    if let Some(dirs) = dirs {
        // Field by field, so a setting this window does not know is never rewritten.
        let new = p.clone();
        Preferences::update_later(dirs, move |saved| {
            saved.theme = new.theme;
            saved.accent = new.accent;
            saved.auto_night = new.auto_night;
            saved.media_preview = new.media_preview;
            saved.icon = new.icon;
            saved.read_receipts = new.read_receipts;
            saved.receive_calls = new.receive_calls;
            saved.call_audio = new.call_audio;
            saved.hide_redacted = new.hide_redacted;
            saved.show_status = new.show_status;
            saved.message_preview = new.message_preview;
            saved.link_previews = new.link_previews;
            saved.unified_list = new.unified_list;
            saved.unified_all = new.unified_all;
            saved.notifications = new.notifications;
            saved.close_to_tray = new.close_to_tray;
            saved.update_check_enabled = new.update_check_enabled;
            saved.language = new.language;
            saved.translate_to = new.translate_to;
            saved.translate_skip = new.translate_skip;
            saved.text_size = new.text_size;
            saved.density = new.density;
            saved.auto_download = new.auto_download;
            saved.media_cache_mb = new.media_cache_mb;
            saved.auto_maps = new.auto_maps;
            saved.system_video = new.system_video;
            saved.debug = new.debug;
            saved.frame_times = new.frame_times;
            saved.layout_boxes = new.layout_boxes;
            saved.origin_labels = new.origin_labels;
        }, |_| {});
    }
}

#[cfg(test)]
mod tests {
    /// A phone at zoom 150 (291 pt): no «choice» label breaks inside a word, and the list stays on screen.
    #[test]
    fn a_choice_label_never_breaks_inside_a_word_in_any_catalog() {
        use super::{choice, tr};
        use eframe::egui;
        use matrix_desktop::i18n;
        const LABELS: [&str; 10] = ["Text size", "Buttons and icons size", "Language", "Theme", "Accent", "Chat background", "Icon", "Automatic night", "Push", "Pack"];
        crate::mobile::FORCE_TOUCH.set(true);
        let mut failures = Vec::new();
        for lang in i18n::LANGUAGES.iter().map(|l| l.code) {
            i18n::apply(i18n::Preference::Fixed(lang), None);
            for width in [291., 436.] {
                let ctx = crate::icons::test_context();
                ctx.enable_accesskit();
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.))), ..Default::default() };
                let mut out = None;
                for _ in 0..4 {
                    // As on «Customize»: 20 pt margins and the longest value, «follow the system (150%)».
                    let shown = format!("{} (150%)", matrix_desktop::TextSize::System.label());
                    let mut o = ctx.run_ui(input.clone(), |ui| {
                        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(20, 0)).show(ui, |ui| LABELS.iter().for_each(|l| choice(ui, tr(l), &shown, |_| {})));
                    });
                    o.textures_delta.clear();
                    out = Some(o);
                }
                let out = out.unwrap();
                let mut tops: Vec<f64> = out.platform_output.accesskit_update.iter().flat_map(|u| &u.nodes).filter(|(_, n)| n.role() == egui::accesskit::Role::ComboBox).filter_map(|(_, n)| n.bounds().map(|b| b.y0)).collect();
                tops.sort_by(f64::total_cmp);
                if tops.windows(2).any(|w| w[1] - w[0] > 130.) {
                    failures.push(format!("{lang} {width}: a gap between the choices {tops:?}"));
                }
                for c in &out.shapes {
                    let egui::Shape::Text(t) = &c.shape else { continue };
                    let broken = t.galley.rows.windows(2).any(|w| !w[0].ends_with_newline && w[0].glyphs.last().zip(w[1].glyphs.first()).is_some_and(|(a, b)| !a.chr.is_whitespace() && !b.chr.is_whitespace() && a.chr != '-' && a.chr.is_alphabetic() && !matches!(a.chr, '\u{3000}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')));
                    if broken {
                        failures.push(format!("{lang} {width}: «{}» broken in a word", t.galley.text()));
                    }
                }
                let nodes = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes);
                for b in nodes.filter(|(_, n)| n.role() == egui::accesskit::Role::ComboBox).filter_map(|(_, n)| n.bounds()) {
                    if b.x0 < -0.5 || b.x1 as f32 > width - 19.5 {
                        failures.push(format!("{lang} {width}: list outside the screen {b:?}"));
                    }
                }
            }
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Draws `add` on a 436 pt touch screen; returns every painted text with its rect and the rects of the lists.
    fn phone_page(mut add: impl FnMut(&mut egui::Ui)) -> (Vec<(String, egui::Rect)>, Vec<egui::Rect>) {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), ..Default::default() };
        let mut out = None;
        for _ in 0..4 {
            let mut o = ctx.run_ui(input.clone(), &mut add);
            o.textures_delta.clear();
            out = Some(o);
        }
        crate::mobile::FORCE_TOUCH.set(false);
        let out = out.unwrap();
        let texts = out.shapes.iter().filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.galley.rect.translate(t.pos.to_vec2()))),
            _ => None,
        });
        let texts = texts.collect();
        let lists = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter(|(_, n)| n.role() == egui::accesskit::Role::ComboBox);
        let lists = lists.filter_map(|(_, n)| n.bounds()).map(|b| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))).collect();
        (texts, lists)
    }

    #[test]
    fn a_choice_label_is_centred_on_its_list() {
        let (texts, lists) = phone_page(|ui| super::choice(ui, "Theme", "System", |_| {}));
        let label = texts.iter().find(|(s, _)| s == "Theme").unwrap().1;
        assert!((label.center().y - lists[0].center().y).abs() <= 1., "label {label:?}, list {:?}", lists[0]);
    }

    #[test]
    fn a_phone_download_group_stands_apart_from_what_is_above() {
        super::FORCE_OS.set(Some("android"));
        let mut auto = Default::default();
        let (texts, lists) = phone_page(|ui| {
            super::section(ui, "Automatic download", &matrix_desktop::DARK);
            super::auto_download(ui, &mut auto);
        });
        super::FORCE_OS.set(None);
        let of = |name: &str| texts.iter().find(|(s, _)| s == name).unwrap_or_else(|| panic!("{name}: {texts:?}")).1;
        let (title, mobile, wifi) = (of("Automatic download"), of("Mobile network"), of("Wi-Fi"));
        assert!(mobile.top() - title.bottom() >= 8., "title {title:?}, group {mobile:?}");
        let above = lists.iter().map(|l| l.bottom()).filter(|y| *y <= wifi.top()).fold(0., f32::max);
        assert!(wifi.top() - above >= 8., "list bottom {above}, group {wifi:?}");
    }

    /// A 436 pt touch screen driven by the finger; `seen` is every text painted inside its clip.
    struct Phone { ctx: egui::Context, time: f64, seen: Vec<(String, egui::Rect)> }

    impl Phone {
        fn new() -> Self {
            crate::mobile::FORCE_TOUCH.set(true);
            let ctx = crate::icons::test_context();
            crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
            Phone { ctx, time: 0., seen: Vec::new() }
        }

        fn frame(&mut self, events: Vec<egui::Event>, add: &mut dyn FnMut(&mut egui::Ui)) {
            self.time += 0.1;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), time: Some(self.time), events, ..Default::default() };
            let mut out = self.ctx.run_ui(input, |ui| add(ui));
            out.textures_delta.clear();
            self.seen = out.shapes.iter().filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => {
                    let r = t.galley.rect.translate(t.pos.to_vec2());
                    c.clip_rect.expand(0.5).contains_rect(r).then(|| (t.galley.text().to_owned(), r))
                }
                _ => None,
            }).collect();
        }

        fn settle(&mut self, add: &mut dyn FnMut(&mut egui::Ui)) {
            for _ in 0..8 { self.frame(vec![], add); }
        }

        fn tap(&mut self, at: egui::Pos2, add: &mut dyn FnMut(&mut egui::Ui)) {
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![egui::Event::PointerMoved(at), button(true)], add);
            self.frame(vec![button(false)], add);
            self.settle(add);
        }

        fn at(&self, name: &str) -> Option<egui::Rect> {
            self.seen.iter().rev().find(|(s, _)| s == name).map(|(_, r)| *r)
        }
    }

    impl Drop for Phone {
        fn drop(&mut self) { crate::mobile::FORCE_TOUCH.set(false); }
    }

    #[test]
    fn a_phone_choice_opens_a_sheet_with_every_entry_and_the_chosen_one_on_screen() {
        use matrix_desktop::auto_download::{AutoDownload, Kind, Limit, Network};
        super::FORCE_OS.set(Some("android"));
        let mut auto = AutoDownload::default();
        let last = *Limit::ALL.last().unwrap();
        auto.set(Kind::ALL[0], Network::Mobile, last);
        let mut page = |ui: &mut egui::Ui| { super::auto_download(ui, &mut auto); };
        let mut phone = Phone::new();
        phone.settle(&mut page);
        // The first one is the mobile-network photo row (Wi-Fi has the same value further down).
        let closed = phone.seen.iter().find(|(s, _)| s == last.label()).expect("the closed list shows its value").1;
        phone.tap(closed.center(), &mut page);
        let missing: Vec<&str> = Limit::ALL.iter().map(|l| l.label()).filter(|l| phone.at(l).is_none()).collect();
        assert!(missing.is_empty(), "not on screen: {missing:?}, painted {:?}", phone.seen);
        let entry = phone.at(last.label()).unwrap();
        assert!(entry.center().y > 400., "the sheet rises from the bottom: {entry:?}");
        // A tap on an entry chooses it and closes the sheet.
        let first = Limit::ALL[0];
        let at = phone.at(first.label()).unwrap().center();
        phone.tap(at, &mut page);
        super::FORCE_OS.set(None);
        assert!(phone.at(Limit::ALL[1].label()).is_none(), "the sheet is gone: {:?}", phone.seen);
        assert_eq!(auto.limit(Kind::ALL[0], Network::Mobile), first);
    }

    #[test]
    fn a_tap_anywhere_on_a_switch_row_flips_it_once() {
        let t = matrix_desktop::DARK;
        let mut on = false;
        let mut row = egui::Rect::NOTHING;
        let mut phone = Phone::new();
        // Label, empty middle and the oval itself.
        for (tap, (x, expected)) in [(None, true), (Some(218.), false), (Some(436. - 18.), true)].into_iter().enumerate() {
            let mut page = |ui: &mut egui::Ui| { super::switch(ui, "Link previews", &mut on, &t); row = ui.min_rect(); };
            phone.settle(&mut page);
            let at = phone.at("Link previews").unwrap().center();
            phone.tap(egui::pos2(x.unwrap_or(at.x), at.y), &mut page);
            assert_eq!(on, expected, "tap {tap}, row {row:?}");
        }
        assert!(row.height() >= crate::metrics::button(), "a finger fits the row: {row:?}");
    }

    #[test]
    fn a_tap_on_an_email_address_flips_its_switch() {
        let t = matrix_desktop::DARK;
        let rows = vec![("anna@example.org".to_owned(), false)];
        let mut flipped = Vec::new();
        let mut page = |ui: &mut egui::Ui| flipped.extend(super::email_notifications(ui, &rows, &t));
        let mut phone = Phone::new();
        phone.settle(&mut page);
        let at = phone.at("anna@example.org").unwrap().center();
        phone.tap(at, &mut page);
        assert_eq!(flipped, [("anna@example.org".to_owned(), true)]);
    }

    use eframe::egui;

    /// A long list: the chosen entry, far down, is brought into view; the ones above stay reachable by dragging.
    #[test]
    fn a_long_sheet_opens_on_the_chosen_entry() {
        let mut chosen = 35;
        let mut page = |ui: &mut egui::Ui| {
            crate::choice_sheet::show(ui, "long", "Number", &format!("value {chosen}"), 150., egui::ComboBox::from_id_salt("long"), |ui| {
                for n in 0..40 { crate::choice_sheet::value(ui, &mut chosen, n, format!("entry {n}")); }
            });
        };
        let mut phone = Phone::new();
        phone.settle(&mut page);
        let closed = phone.at("value 35").unwrap().center();
        phone.tap(closed, &mut page);
        assert!(phone.at("entry 35").is_some() && phone.at("Number").is_some(), "{:?}", phone.seen);
        assert!(phone.at("entry 0").is_none(), "the list scrolls: {:?}", phone.seen);
    }

    fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(s: &egui::Shape, out: &mut Vec<String>) {
            match s {
                egui::Shape::Text(t) => out.push(format!("{}{}", t.galley.text(), if t.galley.elided { "…" } else { "" })), // « …» marks a cut text
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    /// «Cambia password» lives in Account → Account attivo: the settings list no longer has the row, at any width, with one account or several.
    #[test]
    fn settings_list_has_no_change_password_row() {
        for (width, several) in [(436., false), (1280., true)] {
            let ctx = crate::icons::test_context();
            let mut rail = crate::rail::State { settings: true, panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 800.))), ..Default::default() };
            let (mut seen, mut account) = (vec![], false);
            for _ in 0..40 {
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.))), ..Default::default() }, |ui| {
                    crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
                    super::show(ui.ctx(), &mut rail, &matrix_desktop::Preferences::default(), several, None, &matrix_desktop::DARK);
                });
                out.textures_delta.clear();
                seen = texts(&out.shapes);
            }
            account |= seen.iter().any(|s| s == matrix_desktop::i18n::t("Account"));
            assert!(account, "{width}: the drawer was drawn (row «Account» present)");
            assert!(!seen.iter().any(|s| s == matrix_desktop::i18n::t("Change password")), "{width}: no «Change password» row in the settings");
            assert!(!seen.iter().any(|s| s == matrix_desktop::i18n::t("Reset identity")), "{width}: «Reset identity» lives in Account, not in the settings list");
            assert!(!seen.iter().any(|s| s.contains(matrix_desktop::i18n::t("Notifications via email"))), "{width}: the email switches live in Account, not in the settings list");
            assert!(!seen.iter().any(|s| s == matrix_desktop::i18n::t("Email")), "{width}: the «Email» row lives in Account, not in the settings list");
        }
    }

    /// Every text of the settings list and of «Customize», drawn as on `os` with every desktop choice saved on.
    fn rows_on(os: &'static str) -> [Vec<String>; 2] {
        super::FORCE_OS.set(Some(os));
        let saved = matrix_desktop::Preferences { close_to_tray: true, system_video: true, ..Default::default() };
        let pages = [false, true].map(|custom| {
            let ctx = crate::icons::test_context();
            let panel = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 3000.)));
            let mut rail = crate::rail::State { settings: !custom, customize: custom, panel, ..Default::default() };
            let mut seen = vec![];
            for _ in 0..40 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 3000.))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    crate::metrics::apply(ui.ctx(), &saved, 1.);
                    if custom {
                        crate::customize::show(ui.ctx(), &mut rail, &saved, 1., None, &matrix_desktop::DARK);
                    } else {
                        super::show(ui.ctx(), &mut rail, &saved, false, None, &matrix_desktop::DARK);
                    }
                });
                out.textures_delta.clear();
                seen = texts(&out.shapes);
            }
            seen
        });
        super::FORCE_OS.set(None);
        pages
    }

    /// «Calls» keeps what is received; the sound and the test are pages of their own, opened by their rows.
    #[cfg(feature = "calls")]
    #[test]
    fn calls_open_audio_and_the_test_as_pages() {
        use egui::{Event, Modifiers, PointerButton};
        fn placed(s: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| placed(s, out)),
                egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.pos + t.galley.rect.center().to_vec2())),
                _ => {}
            }
        }
        for width in [436., 1280.] {
            for (row, page, kept) in [("Audio", "Audio quality", "Call server"), ("Call test", "Call server", "Audio quality")] {
                let ctx = crate::icons::test_context();
                let saved = matrix_desktop::Preferences::default();
                let panel = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 3000.)));
                let mut rail = crate::rail::State { settings: true, panel, ..Default::default() };
                let mut frame = |rail: &mut crate::rail::State, events| {
                    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 3000.))), events, ..Default::default() };
                    let mut out = ctx.run_ui(input, |ui| {
                        crate::metrics::apply(ui.ctx(), &saved, 1.);
                        super::show(ui.ctx(), rail, &saved, false, None, &matrix_desktop::DARK);
                        crate::call_audio::page(ui.ctx(), rail, &saved, None, &matrix_desktop::DARK);
                        crate::call_test::page(ui.ctx(), rail, &saved.call_audio, &matrix_desktop::DARK);
                    });
                    out.textures_delta.clear();
                    let mut seen = vec![];
                    out.shapes.iter().for_each(|c| placed(&c.shape, &mut seen));
                    seen
                };
                let mut seen = vec![];
                for _ in 0..40 { seen = frame(&mut rail, vec![]); }
                let has = |seen: &[(String, egui::Pos2)], key: &'static str| seen.iter().any(|(s, _)| s == tr_(key));
                for key in ["Calls", "Receive calls", "Audio", "Call test"] {
                    assert!(has(&seen, key), "{width}: «{key}» missing from the settings");
                }
                for key in ["Calls from", "Contacts only", "Everyone"] {
                    assert!(!has(&seen, key), "{width}: «{key}» is gone");
                }
                for key in ["Microphone", "Speaker", "Audio quality", "Echo cancellation", "Call server"] {
                    assert!(!has(&seen, key), "{width}: «{key}» belongs to a page");
                }
                let at = seen.iter().find(|(s, _)| s == tr_(row)).unwrap().1;
                let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
                for events in [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] { frame(&mut rail, events); }
                assert_eq!((rail.call_audio, rail.call_test_open), (row == "Audio", row == "Call test"), "{width}: «{row}» opens its page");
                assert!(!rail.settings, "{width}: one drawer at a time");
                for _ in 0..40 { seen = frame(&mut rail, vec![]); }
                assert!(has(&seen, page) && !has(&seen, kept), "{width} «{row}»: {seen:?}");
                rail.set_settings(true); // «‹»
                assert!(!rail.call_audio && !rail.call_test_open);
            }
        }
    }

    /// Desktop-only rows: none on a phone, each one still on the desktop systems that have it.
    #[test]
    fn desktop_only_rows_follow_the_platform() {
        let mut wrong = Vec::new();
        for os in ["linux", "macos", "windows", "android", "ios"] {
            let [drawer, custom] = rows_on(os);
            let seen = [drawer.clone(), custom].concat();
            let desktop = !matches!(os, "android" | "ios");
            // «System» is also a value on «Customize»: the heading is looked for in the settings list only, and it needs a row under it.
            // («Automatic updates» follows the build the test runs as, not the forced system.)
            let under = drawer.iter().any(|s| s == tr_("Close to tray") || s == tr_("Automatic updates"));
            if drawer.iter().any(|s| s == tr_("System")) != under {
                wrong.push(format!("{os}: «System» section shown = {}", !under));
            }
            // The control rows: both pages were really drawn.
            for row in ["Read receipts", "Notifications", "Send feedback", "Theme", "Automatic night"] {
                assert!(seen.iter().any(|s| s == tr_(row)), "{os}: «{row}» missing: {seen:?}");
            }
            for (row, expected) in [("Close to tray", desktop), ("System player", os == "linux"), ("Icon", os != "android")] {
                if seen.iter().any(|s| s == tr_(row)) != expected {
                    wrong.push(format!("{os}: «{row}» shown = {}", !expected));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Choices saved on do nothing on a phone and are kept as they are on the desktop; iOS keeps the icon.
    #[test]
    fn saved_desktop_choices_are_inert_on_a_phone() {
        use matrix_desktop::IconChoice;
        let saved = matrix_desktop::Preferences { close_to_tray: true, icon: IconChoice::Gnome, ..Default::default() };
        for os in ["android", "ios"] {
            assert!(!saved.closes_to_tray(os), "{os}: close to tray");
        }
        assert_eq!(saved.icon_on("android"), IconChoice::default(), "android: icon");
        for os in ["ios", "linux", "macos", "windows"] {
            assert_eq!(saved.icon_on(os), IconChoice::Gnome, "{os}: icon");
        }
        for os in ["linux", "macos", "windows"] {
            assert!(saved.closes_to_tray(os), "{os}: close to tray");
        }
    }

    fn tr_(key: &'static str) -> &'static str {
        matrix_desktop::i18n::t(key)
    }

    /// The drawer's save path writes «Layout boxes» to disk (it is copied field by field, so a missing line loses the switch).
    #[test]
    fn persist_saves_the_layout_boxes_switch() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = matrix_desktop::AppDirs { config: dir.path().join("c"), data: dir.path().join("d"), cache: dir.path().join("k") };
        super::persist(Some(&dirs), &matrix_desktop::Preferences { layout_boxes: true, ..Default::default() });
        matrix_desktop::flush_writes();
        assert!(matrix_desktop::Preferences::load(&dirs).layout_boxes);
    }

    #[test]
    fn persist_saves_the_call_choices() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = matrix_desktop::AppDirs { config: dir.path().join("c"), data: dir.path().join("d"), cache: dir.path().join("k") };
        let fresh = matrix_desktop::Preferences::load(&dirs);
        assert!(fresh.receive_calls);
        super::persist(Some(&dirs), &matrix_desktop::Preferences { receive_calls: false, ..Default::default() });
        matrix_desktop::flush_writes();
        let saved = matrix_desktop::Preferences::load(&dirs);
        assert!(!saved.receive_calls);
    }

    #[test]
    fn persist_saves_the_sound_of_the_calls() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = matrix_desktop::AppDirs { config: dir.path().join("c"), data: dir.path().join("d"), cache: dir.path().join("k") };
        let fresh = matrix_desktop::Preferences::load(&dirs).call_audio;
        assert_eq!(fresh, Default::default());
        assert!(fresh.echo_cancellation && fresh.noise_suppression && fresh.auto_gain && fresh.kbps == 48);
        let mut chosen = matrix_desktop::Preferences::default();
        chosen.call_audio.microphone = Some("USB mic".into());
        chosen.call_audio.speaker = Some("Headset".into());
        (chosen.call_audio.input_volume, chosen.call_audio.output_volume) = (50, 200);
        (chosen.call_audio.echo_cancellation, chosen.call_audio.noise_suppression, chosen.call_audio.auto_gain, chosen.call_audio.kbps) = (false, false, false, 12);
        super::persist(Some(&dirs), &chosen);
        matrix_desktop::flush_writes();
        assert_eq!(matrix_desktop::Preferences::load(&dirs).call_audio, chosen.call_audio);
        // Back to the system's devices; a bitrate nobody offers is the default one.
        chosen.call_audio.microphone = None;
        chosen.call_audio.kbps = 7;
        super::persist(Some(&dirs), &chosen);
        matrix_desktop::flush_writes();
        let saved = matrix_desktop::Preferences::load(&dirs).call_audio;
        assert_eq!((saved.microphone, saved.kbps), (None, 48));
    }

    /// «Cache dei media»: label and values only, «Clear» on the row of the space taken, at phone zoom too.
    #[test]
    fn media_cache_shows_label_size_space_and_clear_only() {
        use matrix_desktop::i18n::t;
        assert_eq!([500u64 << 20, 1 << 30, 2 << 30, 10 << 30].map(super::size_label), ["500 MB", "1 GB", "2 GB", "10 GB"]);
        assert_eq!((super::size_label(0), super::size_label(1536 << 20)), ("0 MB".to_owned(), "1.5 GB".to_owned()));
        for width in [291., 436., 1280.] {
            let ctx = crate::icons::test_context();
            let (mut seen, mut mb) = (vec![], 2048);
            for _ in 0..4 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| assert_eq!(super::media_cache(ui, &mut mb, Some(340 << 20)), (false, false)));
                out.textures_delta.clear();
                seen = texts(&out.shapes);
            }
            seen.sort();
            let mut wanted = vec![t("Media cache").to_owned(), "2 GB".to_owned(), format!("{}: 340 MB", t("Space used")), t("Clear").to_owned()];
            wanted.sort();
            assert_eq!(seen, wanted, "{width}");
        }
    }

    /// The drawer's save path writes the chosen size to disk.
    #[test]
    fn persist_saves_the_media_cache_size() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = matrix_desktop::AppDirs { config: dir.path().join("c"), data: dir.path().join("d"), cache: dir.path().join("k") };
        super::persist(Some(&dirs), &matrix_desktop::Preferences { media_cache_mb: 500, ..Default::default() });
        matrix_desktop::flush_writes();
        assert_eq!(matrix_desktop::Preferences::load(&dirs).media_cache_mb, 500);
    }

    /// Another test's slow write must not make this thread's flush give up (it gives up after 3 s, without saying).
    #[test]
    fn a_slow_write_of_another_test_does_not_hold_up_this_ones_flush() {
        let dir = tempfile::tempdir().unwrap();
        let dirs = |name: &str| matrix_desktop::AppDirs { config: dir.path().join(name), data: dir.path().join("d"), cache: dir.path().join("k") };
        let (other, mine) = (dirs("other"), dirs("mine"));
        let (started, running) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            matrix_desktop::Preferences::update_later(&other, move |_| { started.send(()).unwrap(); std::thread::sleep(std::time::Duration::from_secs(4)); }, |_| {});
        });
        running.recv().unwrap();
        super::persist(Some(&mine), &matrix_desktop::Preferences { media_cache_mb: 500, ..Default::default() });
        matrix_desktop::flush_writes();
        assert_eq!(matrix_desktop::Preferences::load(&mine).media_cache_mb, 500);
    }

    /// The email section of the Account page at `width` with these email addresses; returns the pass output, the accesskit JSON and the flipped address.
    fn page(width: f32, addresses: &[(String, bool)], click: Option<egui::Pos2>) -> (Vec<String>, serde_json::Value, Option<(String, bool)>) {
        page_zoom(width, 1., addresses, click)
    }

    /// Same at interface zoom `zoom` on a `width` px wide drawer (so `width / zoom` UI points, as on screen).
    fn page_zoom(width: f32, zoom: f32, addresses: &[(String, bool)], click: Option<egui::Pos2>) -> (Vec<String>, serde_json::Value, Option<(String, bool)>) {
        let width = width / zoom;
        let ctx = crate::icons::test_context();
        ctx.keep_accesskit_update();
        let (mut seen, mut flipped, mut tracks) = (vec![], None, vec![]);
        for frame in 0..40 {
            let mut events = vec![];
            if let (Some(p), 38..) = (click, frame) {
                let pressed = frame == 38;
                events.push(egui::Event::PointerMoved(p));
                events.push(egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() });
            }
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.))), events, ..Default::default() }, |ui| {
                crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), zoom);
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.;
                    flipped = super::email_notifications(ui, addresses, &matrix_desktop::DARK).or(flipped.take());
                });
            });
            out.textures_delta.clear();
            seen = texts(&out.shapes);
            // The tracks as painted: [x, width] of every rect as big as a switch.
            tracks = out.shapes.iter().filter_map(|c| match &c.shape { egui::Shape::Rect(r) if r.rect.height() == super::TOGGLE.y => Some([r.rect.left(), r.rect.width()]), _ => None }).collect::<Vec<_>>();
            if frame < 38 { flipped = None; }
        }
        let tree = ctx.last_accesskit_update().expect("tree kept");
        let mut v = matrix_desktop::a11y_dump::to_json(&tree, 1., (width, 1200.));
        v["tracks"] = tracks.into();
        (seen, v, flipped)
    }

    fn addrs(n: usize) -> Vec<(String, bool)> {
        ["marco.mescalchin@mecom.work", "marco@example.org", "m@x.it"].iter().take(n).map(|a| (a.to_string(), false)).collect()
    }

    fn switches(v: &serde_json::Value) -> Vec<&serde_json::Value> {
        v["nodes"].as_array().unwrap().iter().filter(|n| n["label"].as_str().is_some_and(|l| l.contains('@'))).collect()
    }

    /// (left, width) of the painted tracks.
    fn tracks(v: &serde_json::Value) -> Vec<(f32, f32)> {
        v["tracks"].as_array().unwrap().iter().map(|r| (r[0].as_f64().unwrap() as f32, r[1].as_f64().unwrap() as f32)).collect()
    }

    /// The heading appears once with 1, 2 or 3 addresses, and never as part of a row.
    #[test]
    fn email_heading_is_not_repeated() {
        let heading = matrix_desktop::i18n::t("Notifications via email");
        for n in 1..=3 {
            let (seen, _, _) = page(436., &addrs(n), None);
            assert_eq!(seen.iter().filter(|s| s.contains(heading)).count(), 1, "{n} addresses: {seen:?}");
        }
        assert_eq!(page(436., &[], None).0.iter().filter(|s| s.contains(heading)).count(), 0);
    }

    /// A long address stays on one line (cut with «…») and leaves the switch where it is.
    #[test]
    fn long_address_is_one_line_and_does_not_cover_the_switch() {
        let (seen, v, _) = page(436., &addrs(3), None);
        let long = "marco.mescalchin@mecom.work";
        assert!(seen.iter().any(|s| s.contains('@') && !s.contains('\n')), "{seen:?}");
        let rows = switches(&v);
        assert_eq!(rows.len(), 3);
        let rect = |n: &serde_json::Value, k: &str| n["rect"][k].as_f64().unwrap();
        for n in &rows {
            assert!(rect(n, "x") + rect(n, "w") <= 436. + 0.5, "switch inside the drawer: {n}");
        }
        assert_eq!(tracks(&v).len(), 3);
        assert!(tracks(&v).iter().all(|(x, w)| *w == super::TOGGLE.x && x + w <= 416.5), "the switch keeps its width: {:?}", tracks(&v));
        let (_, short, _) = page(436., &addrs(3)[1..].to_vec(), None);
        assert_eq!(tracks(&v)[1].0, tracks(&short)[0].0);
        assert!(rows.iter().any(|n| n["label"] == long));
        // One text line per address: none of the drawn texts wraps.
        assert!(seen.iter().all(|s| !s.contains('\n')), "{seen:?}");
    }

    /// Each switch is named by its full address and flips only its own address.
    #[test]
    fn each_switch_is_named_by_its_address_and_flips_only_itself() {
        let list = addrs(3);
        let (_, v, _) = page(436., &list, None);
        let rows = switches(&v);
        assert_eq!(rows.len(), 3);
        for (a, _) in &list {
            assert_eq!(rows.iter().filter(|n| n["label"] == a.as_str()).count(), 1, "{a}");
        }
        let n = rows.iter().find(|n| n["label"] == "marco@example.org").unwrap();
        let (x, y, w, h) = ["x", "y", "w", "h"].map(|k| n["rect"][k].as_f64().unwrap() as f32).into();
        let (_, _, flipped) = page(436., &list, Some(egui::pos2(x + w / 2., y + h / 2.)));
        assert_eq!(flipped, Some(("marco@example.org".to_string(), true)));
    }

    /// At 100/120/125/150 % zoom (436 px phone): one line per address, switch inside the drawer with its 36 pt target, same row height.
    #[test]
    fn zoom_keeps_one_line_and_the_switch_visible() {
        for zoom in [1., 1.2, 1.25, 1.5] {
            let (seen, v, _) = page_zoom(436., zoom, &addrs(3), None);
            let rows = switches(&v);
            assert_eq!(rows.len(), 3, "zoom {zoom}");
            assert!(seen.iter().all(|s| !s.contains('\n')), "zoom {zoom}: {seen:?}");
            let f = |n: &serde_json::Value, k: &str| n["rect"][k].as_f64().unwrap() as f32;
            for n in &rows {
                assert!(f(n, "x") + f(n, "w") <= 436. / zoom + 0.5, "zoom {zoom}: switch inside the drawer: {n}");
                assert!(f(n, "w") >= 36., "zoom {zoom}: the target is the row: {n}");
            }
            let mut y: Vec<f32> = rows.iter().map(|n| f(n, "y")).collect();
            y.sort_by(f32::total_cmp); // the tree is not in screen order
            assert!(y.windows(2).all(|w| w[1] > w[0] + 16.), "zoom {zoom}: rows do not overlap: {y:?}");
            let at = tracks(&v);
            assert!(at.len() == 3 && at.iter().all(|(x, w)| *w == super::TOGGLE.x && *x == at[0].0), "zoom {zoom}: the switches line up {at:?}");
        }
    }

    /// An address far too long for the drawer is cut on one line and the switch stays at the same x as a short address's.
    #[test]
    fn overlong_address_is_cut_and_the_switch_stays() {
        let long = format!("{}@example.org", "a".repeat(100));
        let list = vec![(long.clone(), false), ("m@x.it".to_string(), false)];
        for zoom in [1., 1.5] {
            let (seen, v, _) = page_zoom(436., zoom, &list, None);
            assert!(seen.iter().all(|s| !s.contains('\n')), "{seen:?}");
            assert!(seen.contains(&format!("{long}…")), "the long address is drawn cut: {seen:?}");
            let rows = switches(&v);
            let x: Vec<f64> = rows.iter().map(|n| n["rect"]["x"].as_f64().unwrap()).collect();
            assert_eq!(rows.len(), 2);
            assert!((x[0] - x[1]).abs() < 0.5 && x[0] + 36. <= 436. / zoom as f64 + 0.5, "zoom {zoom}: {x:?}");
        }
    }
}
