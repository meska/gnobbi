//! Settings drawer: the saved preferences the GPUI app offers for look and behaviour. Every change is written at once.
use crate::accounts::Launch;
use crate::list::rgb;
use crate::rail::Category;
use crate::session::Session;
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
    value_row(ui, label, icon, "", t)
}

/// [`nav_row`] with the current value before the «›».
fn value_row(ui: &mut egui::Ui, label: &str, icon: crate::icons::Icon, value: &str, t: &DesignTokens) -> egui::Response {
    row(ui, label, icon, value, true, t.text, t)
}

/// A row that does something at once: icon and label in `ink`, no «›».
pub fn action_row(ui: &mut egui::Ui, label: &str, icon: crate::icons::Icon, ink: u32, t: &DesignTokens) -> egui::Response {
    row(ui, label, icon, "", false, ink, t)
}

fn row(ui: &mut egui::Ui, label: &str, icon: crate::icons::Icon, value: &str, caret: bool, ink: u32, t: &DesignTokens) -> egui::Response {
    let width = ui.available_width();
    let text = ui.painter().layout(label.to_owned(), egui::FontId::proportional(14.), rgb(ink), (width - 68.).max(40.));
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, (crate::metrics::button() + 8.).max(text.size().y + 12.)), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect, 8., rgb(t.input));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8., egui::Stroke::new(1.5, rgb(t.accent)), egui::StrokeKind::Inside);
    }
    let flip = |p| crate::dir::flip_pos(rect, p);
    let glyph = if ink == t.text { t.secondary } else { ink };
    crate::icons::paint(ui.painter(), flip(rect.left_center() + Vec2::new(20., 0.)), icon, false, crate::metrics::get().icon + 4., rgb(glyph));
    let end = rect.right() - if caret { 32. } else { 8. };
    // The value gets what the label leaves, and goes when that is nothing.
    let room = end - (rect.left() + 44. + text.size().x) - 12.;
    if !value.is_empty() && room > 24. {
        let value = crate::list::one_line(ui, value, crate::metrics::get().secondary, rgb(t.secondary), room);
        let at = egui::pos2(end - value.size().x, rect.center().y - value.size().y / 2.);
        ui.painter().galley(crate::dir::place(rect, at, value.size().x), value, rgb(t.secondary));
    }
    let at = egui::pos2(rect.left() + 44., rect.center().y - text.size().y / 2.);
    ui.painter().galley(crate::dir::place(rect, at, text.size().x), text, rgb(ink));
    if caret {
        crate::icons::paint(ui.painter(), flip(rect.right_center() - Vec2::new(16., 0.)), crate::icons::Icon::CaretRight, false, crate::metrics::get().icon - 2., rgb(t.secondary));
    }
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

/// What the root shows of the accounts, and what the user asked about them.
pub struct Root<'a> {
    pub dirs: Option<&'a AppDirs>,
    /// The profile folder of the account on screen.
    pub current: &'a std::path::Path,
    pub session: Option<&'a mut Session>,
    pub running: &'a [crate::accounts::Running],
    pub launch: Option<Launch>,
}

/// The size of the media cache, read again each time the row comes on screen.
fn cache_used(ui: &egui::Ui, seen: &str) -> Option<u64> {
    let (seen, pass) = (egui::Id::new(seen), ui.ctx().cumulative_pass_nr());
    if ui.ctx().data(|d| d.get_temp::<u64>(seen)).is_none_or(|last| last + 1 < pass) {
        matrix_engine::media_cache::refresh();
    }
    ui.ctx().data_mut(|d| d.insert_temp(seen, pass));
    matrix_engine::media_cache::used()
}

/// The updater engine exists on Linux, Windows, the macOS Developer ID app and the Android `direct` build (store builds have no updater).
fn updates() -> bool {
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos"))]
    return (cfg!(not(any(target_os = "android", target_os = "macos"))) && !matrix_desktop::update::store_managed()) || matrix_desktop::update::self_updates();
    #[allow(unreachable_code)]
    false
}

/// A phone has no tray: «System» is there only when something is under it.
fn has_system() -> bool {
    !Preferences::phone_os(os()) || updates()
}

/// The account on screen at the top of the root: picture, name, status phrase and id. A tap opens «Profile».
fn head(ui: &mut egui::Ui, root: Option<&mut Root>, t: &DesignTokens) -> egui::Response {
    let (mut name, mut id, mut status, mut picture) = (String::new(), String::new(), None, crate::avatar::Avatar::Missing);
    if let Some(root) = root {
        if let Some(s) = root.session.as_deref_mut() {
            if s.read_own_status(std::time::Instant::now()) {
                ui.ctx().request_repaint();
            }
            status = s.own_status.clone().flatten().filter(|_| s.presence_supported);
            picture = s.own_avatar();
            if let Some((user, shown)) = s.verification.as_ref().and_then(|v| v.profile()) {
                (name, id) = (shown.clone().unwrap_or_else(|| user.clone()), user.clone());
            }
        }
        // Until the server answers: what the catalog remembers.
        if id.is_empty() && let Some(dirs) = root.dirs {
            let catalog = matrix_desktop::AccountCatalog::load(dirs);
            if let Some(e) = catalog.id_for_root(dirs, root.current).and_then(|i| catalog.get(i)) {
                (name, id) = (e.label.clone(), e.user_id.clone().unwrap_or_default());
            }
        }
    }
    if name.is_empty() {
        name = tr("Profile").to_owned();
    }
    let m = crate::metrics::get();
    let mut lines = vec![crate::rows::Line::new(&name, m.title, rgb(t.text))];
    if let Some(status) = &status {
        lines.push(crate::rows::Line::new(status, m.secondary, rgb(t.secondary)));
    }
    if !id.is_empty() && id != name {
        lines.push(crate::rows::Line::new(&id, m.secondary, rgb(t.secondary)));
    }
    let resp = clickable_row(ui, |ui| {
        crate::rows::lines_row(
            ui,
            |ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(56.), Sense::hover());
                crate::avatar::paint(ui, r.center(), 56., rgb(crate::AVATAR), &picture, &matrix_desktop::initials(&name), 20., rgb(t.on_accent));
            },
            &lines,
            |ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(20.), Sense::hover());
                crate::icons::paint(ui.painter(), r.center(), crate::icons::Icon::CaretRight, false, m.icon - 2., rgb(t.secondary));
            },
        );
    })
    .response
    .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.has_focus() {
        ui.painter().rect_stroke(resp.rect, 8., egui::Stroke::new(1.5, rgb(t.accent)), egui::StrokeKind::Inside);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{}: {name}", tr("Profile"))));
    resp
}

/// Draws the root of «Settings» beside the rail: the profile, the other accounts and one row per category.
pub fn show(ctx: &egui::Context, rail: &mut crate::rail::State, prefs: &Preferences, mut root: Option<&mut Root>, t: &DesignTokens) {
    use crate::icons::Icon;
    // One column: the pages that return here («‹») slide over this one, which stays under them.
    let under = crate::layout::compact(ctx) && (rail.accounts || rail.devices || rail.customize || rail.call_audio || rail.call_test_open || rail.about || rail.password || rail.email || rail.speech_page || rail.ignored || rail.category.is_some());
    let mut open = None;
    let closed = crate::rail::drawer(ctx, rail.panel, "settings-drawer", tr("Settings"), rail.settings || under, t, |ui, rect| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.;
                    if head(ui, root.as_deref_mut(), t).clicked() {
                        open = Some(Open::Profile);
                    }
                    if let Some(root) = root.as_deref_mut()
                        && let Some(dirs) = root.dirs
                    {
                        if let Some(launch) = crate::accounts::others(ui, dirs, root.current, root.running, t) {
                            root.launch = Some(launch);
                        }
                        if action_row(ui, tr("Add account"), Icon::Plus, t.accent, t).clicked() {
                            root.launch = Some(Launch::Add);
                        }
                    }
                    ui.separator();
                    let mut category = |ui: &mut egui::Ui, label: &str, icon: Icon, value: &str, category: Category| {
                        if value_row(ui, label, icon, value, t).clicked() {
                            open = Some(Open::Category(category));
                        }
                    };
                    category(ui, tr("Notifications"), Icon::Bell, "", Category::Notifications);
                    category(ui, tr("Privacy and security"), Icon::ShieldCheck, "", Category::Privacy);
                    category(ui, tr("Chat"), Icon::ChatCircleDots, "", Category::Chat);
                    let used = cache_used(ui, "media-cache-root").map_or_else(String::new, size_label);
                    category(ui, tr("Data and storage"), Icon::DownloadSimple, &used, Category::Data);
                    // Known once the list has been read.
                    let devices = root.as_deref().and_then(|r| r.session.as_ref()?.verification.as_ref()).filter(|v| v.own().is_some()).map_or_else(String::new, |v| (v.devices().len() + 1).to_string());
                    if value_row(ui, tr("Devices"), Icon::Desktop, &devices, t).clicked() {
                        open = Some(Open::Devices);
                    }
                    ui.separator();
                    if value_row(ui, tr("Appearance"), Icon::Palette, prefs.theme.map_or(tr("System"), matrix_desktop::Theme::label), t).clicked() {
                        open = Some(Open::Appearance);
                    }
                    if value_row(ui, tr("Language"), Icon::Globe, prefs.language.name(), t).clicked() {
                        open = Some(Open::Category(Category::Language));
                    }
                    #[cfg(feature = "calls")]
                    if nav_row(ui, tr("Calls"), Icon::Phone, t).clicked() {
                        open = Some(Open::Calls);
                    }
                    #[cfg(feature = "stt-whisper")]
                    if crate::transcription::support() != matrix_engine::transcribe::Availability::Unsupported && nav_row(ui, crate::transcription::title(), Icon::Microphone, t).clicked() {
                        open = Some(Open::Transcription);
                    }
                    ui.separator();
                    if has_system() && nav_row(ui, tr("System"), Icon::GearSix, t).clicked() {
                        open = Some(Open::Category(Category::System));
                    }
                    if action_row(ui, tr("Send feedback"), Icon::ChatCircleDots, t.text, t).clicked() {
                        open = Some(Open::Feedback);
                    }
                    if value_row(ui, i18n::t_ctx("menu", "About Gnobbi"), Icon::Info, env!("CARGO_PKG_VERSION"), t).clicked() {
                        open = Some(Open::About);
                    }
                });
            });
        });
    });
    if closed {
        rail.settings = false;
    }
    match open {
        None => {}
        Some(Open::Profile) => rail.set_accounts(true),
        Some(Open::Category(c)) => rail.set_category(c),
        Some(Open::Devices) => rail.set_devices(true),
        Some(Open::Appearance) => rail.set_customize(true),
        #[cfg(feature = "calls")]
        Some(Open::Calls) => rail.set_call_audio(true),
        #[cfg(feature = "stt-whisper")]
        Some(Open::Transcription) => rail.set_speech_page(true),
        Some(Open::Feedback) => rail.feedback = true,
        Some(Open::About) => rail.set_about(true),
    }
}

/// The row of the root that was tapped.
enum Open {
    Profile,
    Category(Category),
    Devices,
    Appearance,
    #[cfg(feature = "calls")]
    Calls,
    #[cfg(feature = "stt-whisper")]
    Transcription,
    Feedback,
    About,
}

/// The open category page; returns the new preferences when something was changed (already saved).
pub fn category_page(ctx: &egui::Context, rail: &mut crate::rail::State, prefs: &Preferences, several_accounts: bool, mut session: Option<&mut Session>, keys: &mut crate::devices::Fields, dirs: Option<&AppDirs>, t: &DesignTokens) -> Option<Preferences> {
    let mut p = prefs.clone();
    let mut changed = false;
    for category in Category::ALL {
        let title = match category {
            Category::Notifications => tr("Notifications"),
            Category::Privacy => tr("Privacy and security"),
            Category::Chat => tr("Chat"),
            Category::Data => tr("Data and storage"),
            Category::Language => tr("Language"),
            Category::System => tr("System"),
        };
        // One column: «Privacy and security» stays under the pages that come out of it.
        let under = category == Category::Privacy && crate::layout::compact(ctx) && (rail.password || rail.ignored || (rail.devices && rail.devices_from_privacy));
        let shown = rail.category == Some(category) || under;
        let id = match category {
            Category::Notifications => "notifications-drawer",
            Category::Privacy => "privacy-drawer",
            Category::Chat => "chat-drawer",
            Category::Data => "data-drawer",
            Category::Language => "language-drawer",
            Category::System => "system-drawer",
        };
        let (mut back, mut next) = (false, None);
        let closed = crate::rail::drawer_back(ctx, rail.panel, id, title, shown, t, Some(&mut back), |ui, rect| {
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.;
                        match category {
                            Category::Notifications => changed |= notifications(ui, &mut p, session.as_deref_mut(), t),
                            Category::Privacy => (changed, next) = privacy(ui, &mut p, session.as_deref_mut(), keys, t),
                            Category::Chat => changed |= chat(ui, &mut p, several_accounts, t),
                            Category::Data => changed |= data(ui, &mut p, t),
                            Category::Language => {
                                for l in i18n::Preference::choices() {
                                    if crate::choice_sheet::item(ui, p.language == l, l.name()).clicked() && p.language != l {
                                        (p.language, changed) = (l, true);
                                    }
                                }
                            }
                            Category::System => changed |= system(ui, &mut p, dirs, t),
                        }
                    });
                });
            });
        });
        match next {
            None => {}
            Some(Next::Ignored) => rail.set_ignored(true),
            Some(Next::Password) => rail.set_password(true),
            Some(Next::Devices) => {
                rail.set_devices(true);
                rail.devices_from_privacy = true;
            }
            Some(Next::Reset) => rail.reset_identity = true,
        }
        if back {
            rail.set_settings(true);
        } else if closed && rail.category == Some(category) {
            rail.category = None;
        }
    }
    if !changed {
        return None;
    }
    persist(dirs, &p);
    Some(p)
}

fn notifications(ui: &mut egui::Ui, p: &mut Preferences, session: Option<&mut Session>, t: &DesignTokens) -> bool {
    let mut changed = switch(ui, tr("Notifications"), &mut p.notifications, t);
    changed |= switch(ui, tr("Message preview"), &mut p.message_preview, t);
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
    // The addresses of the account on screen.
    if let Some(v) = session.and_then(|s| s.verification.as_mut()) {
        let rows = v.email_push().rows.clone();
        if let Some((address, on)) = email_notifications(ui, &rows, t) {
            v.set_email_push(address, on);
        }
    }
    changed
}

/// Where a row of «Privacy and security» leads.
enum Next {
    Ignored,
    Password,
    Devices,
    Reset,
}

fn privacy(ui: &mut egui::Ui, p: &mut Preferences, session: Option<&mut Session>, keys: &mut crate::devices::Fields, t: &DesignTokens) -> (bool, Option<Next>) {
    use crate::icons::Icon;
    let mut next = None;
    section(ui, tr("Privacy"), t);
    let changed = switch(ui, tr("Read receipts"), &mut p.read_receipts, t);
    if nav_row(ui, tr("Ignored users"), Icon::Users, t).clicked() {
        next = Some(Next::Ignored);
    }
    section(ui, tr("Security"), t);
    let v = session.and_then(|s| s.verification.as_mut());
    let profile = v.as_ref().is_some_and(|v| v.profile().is_some());
    if profile && nav_row(ui, tr("Change password"), Icon::Key, t).clicked() {
        next = Some(Next::Password);
    }
    if nav_row(ui, tr("Devices"), Icon::Desktop, t).clicked() {
        next = Some(Next::Devices);
    }
    if let Some(v) = v {
        crate::devices::keys_section(ui, v, keys, t);
    }
    if profile {
        ui.separator();
        // Cannot be undone: last, apart and in the error colour.
        if action_row(ui, tr("Reset identity"), Icon::ArrowCounterClockwise, t.error, t).clicked() {
            next = Some(Next::Reset);
        }
    }
    (changed, next)
}

fn chat(ui: &mut egui::Ui, p: &mut Preferences, several_accounts: bool, t: &DesignTokens) -> bool {
    let mut changed = switch(ui, tr("Hide deleted messages"), &mut p.hide_redacted, t);
    changed |= switch(ui, tr("Show status messages"), &mut p.show_status, t);
    changed |= switch(ui, tr("Link previews"), &mut p.link_previews, t);
    if several_accounts {
        changed |= switch(ui, tr("One list for all accounts"), &mut p.unified_list, t);
        // Only meaningful with the merged list: greyed out (not hidden) while it is off.
        ui.add_enabled_ui(p.unified_list, |ui| changed |= switch(ui, tr("Show rooms of all accounts"), &mut p.unified_all, t));
    }
    changed
}

fn data(ui: &mut egui::Ui, p: &mut Preferences, t: &DesignTokens) -> bool {
    section(ui, tr("Automatic download"), t);
    let mut changed = auto_download(ui, &mut p.auto_download);
    changed |= switch(ui, tr("Load maps automatically"), &mut p.auto_maps, t);
    section(ui, tr("Storage"), t);
    let used = cache_used(ui, "media-cache-seen");
    let (resized, clear) = media_cache(ui, &mut p.media_cache_mb, used);
    changed |= resized;
    if clear {
        matrix_engine::media_cache::clear();
    }
    if os() == "linux" {
        changed |= switch(ui, tr("System player"), &mut p.system_video, t);
    }
    changed
}

fn system(ui: &mut egui::Ui, p: &mut Preferences, dirs: Option<&AppDirs>, t: &DesignTokens) -> bool {
    let mut changed = false;
    if !Preferences::phone_os(os()) {
        changed |= switch(ui, tr("Close to tray"), &mut p.close_to_tray, t);
    }
    #[cfg(any(target_os = "linux", target_os = "windows", target_os = "android", target_os = "macos"))]
    if updates() {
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
    let _ = dirs;
    changed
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

    /// The root is an index: one row per category, no control of a category on it.
    #[test]
    fn the_root_is_an_index_of_categories() {
        let ctx = crate::icons::test_context();
        let panel = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 3000.)));
        let mut rail = crate::rail::State { settings: true, panel, ..Default::default() };
        let mut seen = vec![];
        for _ in 0..40 {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 3000.))), ..Default::default() }, |ui| {
                super::show(ui.ctx(), &mut rail, &matrix_desktop::Preferences::default(), None, &matrix_desktop::DARK);
            });
            out.textures_delta.clear();
            seen = texts(&out.shapes);
        }
        for row in ["Notifications", "Privacy and security", "Chat", "Data and storage", "Devices", "Appearance", "Language", "Send feedback"] {
            assert!(seen.iter().any(|s| s == row), "«{row}» missing: {seen:?}");
        }
        for control in ["Read receipts", "Link previews", "Media cache", "Account", "Customize"] {
            assert!(!seen.iter().any(|s| s == control), "«{control}» does not belong to the root: {seen:?}");
        }
    }

    /// In Arabic the caret of the head points the same way as those of the rows.
    #[test]
    fn in_rtl_the_head_and_the_rows_point_the_same_way() {
        use matrix_desktop::i18n;
        i18n::apply(i18n::Preference::Fixed("ar"), None);
        let ctx = crate::icons::test_context();
        let panel = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 3000.)));
        let mut rail = crate::rail::State { settings: true, panel, ..Default::default() };
        let mut carets = vec![];
        for n in 0..40 {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 3000.))), time: Some(f64::from(n) * 0.1), ..Default::default() }, |ui| {
                super::show(ui.ctx(), &mut rail, &matrix_desktop::Preferences::default(), None, &matrix_desktop::DARK);
            });
            out.textures_delta.clear();
            // Mirrored glyphs are meshes; the carets are the column at the trailing (left) edge, under the title bar.
            let meshes: Vec<_> = out.shapes.iter().filter_map(|c| match &c.shape {
                egui::Shape::Mesh(m) if m.calc_bounds().center().y > 56. => {
                    let uv = m.vertices.iter().fold(egui::Rect::NOTHING, |mut r, v| { r.extend_with(v.uv); r });
                    Some((m.calc_bounds().center(), uv))
                }
                _ => None,
            }).collect();
            let edge = meshes.iter().map(|(c, _)| c.x).fold(f32::INFINITY, f32::min);
            carets = meshes.into_iter().filter(|(c, _)| c.x < edge + 8.).collect();
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
        assert!(carets.len() >= 6, "the head and the rows: {carets:?}");
        assert!(carets.iter().all(|(_, uv)| *uv == carets[1].1), "one glyph, one direction: {carets:?}");
    }

    /// The settings as the shell draws them, on a session with a profile and two accounts.
    struct Shell { ctx: egui::Context, rail: crate::rail::State, session: crate::session::Session, dirs: matrix_desktop::AppDirs, current: std::path::PathBuf, form: crate::accounts::Form, keys: crate::devices::Fields, width: f32, launch: Option<crate::accounts::Launch>, _base: tempfile::TempDir }

    impl Shell {
        fn new(width: f32) -> Self {
            use matrix_engine::verification::VerificationEvent;
            let base = tempfile::tempdir().unwrap();
            let dirs = matrix_desktop::AppDirs { config: base.path().join("c"), data: base.path().join("d"), cache: base.path().join("k") };
            for d in [&dirs.config, &dirs.data, &dirs.cache] { std::fs::create_dir_all(d).unwrap(); }
            let mut catalog = matrix_desktop::AccountCatalog::load(&dirs);
            let me = catalog.add("@anna:x.org", "https://x.org", "Anna");
            catalog.add("@luca:x.org", "https://x.org", "Luca");
            catalog.save(&dirs).unwrap();
            let current = catalog.data_dir(&dirs, me).unwrap();
            let mut session = crate::session::Session::start(&dirs, base.path().join("root"), None).expect("session");
            let id = matrix_domain::AccountId::new(1);
            let mut v = matrix_desktop::DeviceVerification::new(id);
            v.apply(VerificationEvent::Profile { account_id: id, user_id: "@anna:x.org".into(), display_name: Some("Anna Rossi".into()), device_id: None, avatar: None });
            v.apply(VerificationEvent::EmailPush { account_id: id, view: matrix_engine::email_push::EmailPushView { rows: vec![("anna@x.org".to_owned(), false)] } });
            session.verification = Some(v);
            let rail = crate::rail::State { settings: true, panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 3000.))), ..Default::default() };
            let ctx = crate::icons::test_context();
            ctx.enable_accesskit();
            ctx.keep_accesskit_update();
            Shell { ctx, rail, session, dirs, current, form: Default::default(), keys: Default::default(), width, launch: None, _base: base }
        }

        /// One frame; every painted text with its centre.
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
            fn placed(s: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
                match s {
                    egui::Shape::Vec(v) => v.iter().for_each(|s| placed(s, out)),
                    egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.pos + t.galley.rect.center().to_vec2())),
                    _ => {}
                }
            }
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(self.width, 3000.))), events, ..Default::default() };
            let prefs = matrix_desktop::Preferences::default();
            let t = &matrix_desktop::DARK;
            let Shell { ctx, rail, session, dirs, current, form, keys, launch, .. } = self;
            let mut out = ctx.run_ui(input, |ui| {
                crate::metrics::apply(ui.ctx(), &prefs, 1.);
                let ctx = ui.ctx().clone();
                let mut root = super::Root { dirs: Some(dirs), current, session: Some(session), running: &[], launch: None };
                super::show(&ctx, rail, &prefs, Some(&mut root), t);
                let asked = root.launch.take();
                super::category_page(&ctx, rail, &prefs, true, Some(session), keys, None, t);
                let asked = crate::accounts::show(&ctx, rail, current, Some(session), form, true, t).or(asked);
                if asked.is_some() { *launch = asked; }
                crate::customize::show(&ctx, rail, &prefs, 1., None, t);
                #[cfg(feature = "calls")]
                {
                    crate::call_audio::page(&ctx, rail, &prefs, None, t);
                    crate::call_test::page(&ctx, rail, &prefs.call_audio, t);
                }
                crate::ignored::show(&ctx, rail, Some(session), t);
                if let Some(v) = &mut session.verification {
                    crate::devices::show(&ctx, v, &crate::avatar::Avatar::Missing, rail, t);
                }
            });
            out.textures_delta.clear();
            let mut seen = vec![];
            out.shapes.iter().for_each(|c| placed(&c.shape, &mut seen));
            seen
        }

        fn settle(&mut self) -> Vec<(String, egui::Pos2)> {
            let mut seen = vec![];
            for _ in 0..40 { seen = self.frame(vec![]); }
            seen
        }

        fn click(&mut self, at: egui::Pos2) {
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] { self.frame(events); }
        }

        /// A tap on the last painted «name»: the page on top is painted last.
        fn tap(&mut self, name: &str) {
            let seen = self.settle();
            let at = seen.iter().rev().find(|(s, _)| s == name).unwrap_or_else(|| panic!("no «{name}» to tap: {seen:?}")).1;
            self.click(at);
        }

        /// «‹» of the page on top: every page draws it at the start of its title bar, beside the rail.
        fn tap_back(&mut self) {
            self.settle();
            let left = if self.width > 600. { crate::rail::WIDTH } else { 0. };
            self.click(egui::pos2(left + 30., 28.));
        }

        fn expect(&mut self, page: &str, entries: &[&'static str]) {
            let seen = self.settle();
            for key in entries {
                assert!(seen.iter().any(|(s, _)| s == tr_(key)), "{} {page}: «{key}» missing: {seen:?}", self.width);
            }
        }
    }

    /// Every entry the settings had is on the page it moved to, and the page is reached by tapping.
    #[test]
    fn every_entry_is_reachable_from_the_root() {
        super::FORCE_OS.set(Some("linux"));
        for width in [436., 1280.] {
            let mut s = Shell::new(width);
            s.expect("root", &["Notifications", "Privacy and security", "Chat", "Data and storage", "Devices", "Appearance", "Language", "System", "Send feedback", "Add account"]);
            let seen = s.settle();
            assert!(seen.iter().any(|(t, _)| t == "Anna Rossi") && seen.iter().any(|(t, _)| t == "@anna:x.org"), "{width}: the head: {seen:?}");
            assert!(seen.iter().any(|(t, _)| t == "Luca"), "{width}: the other account: {seen:?}");
            let pages: [(&'static str, &[&'static str]); 6] = [
                ("Notifications", &["Notifications", "Message preview", "Notifications via email"]),
                ("Privacy and security", &["Read receipts", "Ignored users", "Change password", "Devices", "Keys", "Export keys", "Regenerate recovery key", "Reset identity"]),
                ("Chat", &["Hide deleted messages", "Show status messages", "Link previews", "One list for all accounts", "Show rooms of all accounts"]),
                ("Data and storage", &["Photo", "Video", "File", "Load maps automatically", "Media cache", "Clear", "System player"]),
                ("Appearance", &["Theme", "Automatic night", "Accent", "Chat background", "Icon", "Text size", "Buttons and icons size", "Media preview size", "Restore defaults"]),
                ("System", &["Close to tray"]),
            ];
            for (page, entries) in pages {
                s.rail.set_settings(true);
                s.tap(tr_(page));
                s.expect(page, entries);
            }
            s.rail.set_settings(true);
            s.tap(tr_("Language"));
            s.expect("Language", &["Auto"]);
            s.rail.set_settings(true);
            s.tap("Anna Rossi");
            assert!(s.rail.accounts, "{width}: the head opens «Profile»");
            s.expect("Profile", &["Profile", "Email", "Log out"]);
            s.tap(tr_("Log out"));
            assert!(matches!(s.launch.take(), Some(crate::accounts::Launch::SignOut(d)) if d == s.current), "{width}: «Log out» signs out the account on screen");
            s.rail.set_settings(true);
            s.tap(tr_("Add account"));
            assert!(matches!(s.launch.take(), Some(crate::accounts::Launch::Add)), "{width}");
            s.tap("Luca");
            assert!(matches!(s.launch.take(), Some(crate::accounts::Launch::Open(_))), "{width}: a tap on the row switches");
            #[cfg(feature = "calls")]
            {
                s.rail.set_settings(true);
                s.tap(tr_("Calls"));
                s.expect("Calls", &["Receive calls", "Microphone", "Audio quality", "Call test"]);
                s.tap(tr_("Call test"));
                s.expect("Call test", &["Call server"]);
                s.tap_back();
                assert!(s.rail.call_audio, "{width}: «‹» of the test returns to «Calls»");
            }
        }
        super::FORCE_OS.set(None);
    }

    /// The pages that moved under «Privacy and security» return there.
    #[test]
    fn the_security_pages_go_back_to_privacy_and_security() {
        use crate::rail::Category;
        for width in [436., 1280.] {
            let mut s = Shell::new(width);
            for row in ["Ignored users", "Devices"] {
                s.rail.set_category(Category::Privacy);
                s.tap(tr_(row));
                assert_eq!(s.rail.category, None, "{width}: «{row}» opens its page");
                s.tap_back();
                assert_eq!(s.rail.category, Some(Category::Privacy), "{width}: «‹» of «{row}»");
            }
            s.tap(tr_("Change password"));
            assert!(s.rail.password, "{width}");
            s.rail.set_category(Category::Privacy);
            s.tap(tr_("Reset identity"));
            assert!(s.rail.reset_identity, "{width}: the shell is asked to open the confirmation");
            // «Devices» from the root still returns to the root.
            s.rail.set_settings(true);
            s.tap(tr_("Devices"));
            s.tap_back();
            assert!(s.rail.settings && s.rail.category.is_none(), "{width}");
        }
    }

    /// Every text of the root, of its pages and of «Appearance», drawn as on `os` with every desktop choice saved on: [root, System, all].
    fn rows_on(os: &'static str) -> [Vec<String>; 3] {
        use crate::rail::Category;
        super::FORCE_OS.set(Some(os));
        let saved = matrix_desktop::Preferences { close_to_tray: true, system_video: true, ..Default::default() };
        let pages = [None, Some(Category::System), Some(Category::Notifications), Some(Category::Data), Some(Category::Privacy), None];
        let mut all: Vec<Vec<String>> = pages.iter().enumerate().map(|(i, category)| {
            let ctx = crate::icons::test_context();
            let panel = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 3000.)));
            let custom = i == pages.len() - 1;
            let mut rail = crate::rail::State { settings: i == 0, customize: custom, category: *category, panel, ..Default::default() };
            let (mut seen, mut keys) = (vec![], Default::default());
            for _ in 0..40 {
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 3000.))), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    crate::metrics::apply(ui.ctx(), &saved, 1.);
                    super::show(ui.ctx(), &mut rail, &saved, None, &matrix_desktop::DARK);
                    super::category_page(ui.ctx(), &mut rail, &saved, false, None, &mut keys, None, &matrix_desktop::DARK);
                    crate::customize::show(ui.ctx(), &mut rail, &saved, 1., None, &matrix_desktop::DARK);
                });
                out.textures_delta.clear();
                seen = texts(&out.shapes);
            }
            seen
        }).collect();
        super::FORCE_OS.set(None);
        let (root, system) = (all.remove(0), all.remove(0));
        let all = [root.clone(), system.clone(), all.concat()].concat();
        [root, system, all]
    }

    /// Desktop-only rows: none on a phone, each one still on the desktop systems that have it.
    #[test]
    fn desktop_only_rows_follow_the_platform() {
        let mut wrong = Vec::new();
        for os in ["linux", "macos", "windows", "android", "ios"] {
            let [root, system, seen] = rows_on(os);
            let desktop = !matches!(os, "android" | "ios");
            // The «System» row is there only with something under it.
            // («Automatic updates» follows the build the test runs as, not the forced system.)
            let under = system.iter().any(|s| s == tr_("Close to tray") || s == tr_("Automatic updates"));
            if root.iter().any(|s| s == tr_("System")) != under {
                wrong.push(format!("{os}: «System» row shown = {}", !under));
            }
            // The control rows: the pages were really drawn.
            for row in ["Read receipts", "Message preview", "Send feedback", "Theme", "Automatic night"] {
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
