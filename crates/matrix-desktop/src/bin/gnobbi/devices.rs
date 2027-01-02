//! «Dispositivi» drawer, and its dialogs, driven by the toolkit-free `DeviceVerification`.
use crate::list::rgb;
use matrix_desktop::i18n;
use eframe::egui::{self, RichText};
use matrix_engine::signin::RecoveryState;
use matrix_desktop::{DesignTokens, DeviceVerification, device_detail, device_title};

/// Text the user is typing in the dialogs of this window; the secrets are wiped as soon as they are handed over.
#[derive(Default)]
pub struct Fields {
    password: String,
    rename: String,
    key: String,
    export_pass: String,
    export_path: Option<std::path::PathBuf>,
}

/// Platform of a device, guessed from its name; `Other` when the name says nothing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Desktop,
    Phone,
    Web,
    Other,
}

pub fn kind_of(name: &str) -> Kind {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["ios", "iphone", "ipad", "android"]) {
        Kind::Phone
    } else if has(&["web", "firefox", "chrome", "safari", "edge", "browser"]) {
        Kind::Web
    } else if has(&["mac", "linux", "windows", "desktop", "gnobbi", "element"]) {
        Kind::Desktop
    } else {
        Kind::Other
    }
}

/// Icon of the platform, centred in `r`.
pub fn icon(p: &egui::Painter, r: egui::Rect, kind: Kind, ink: egui::Color32) {
    use crate::icons::Icon;
    let icon = match kind {
        Kind::Desktop => Icon::Desktop,
        Kind::Phone => Icon::DeviceMobile,
        Kind::Web => Icon::Globe,
        Kind::Other => Icon::Question,
    };
    crate::icons::paint(p, r.center(), icon, false, crate::metrics::get().icon + 4., ink);
}

/// One device: icon, name (and «Non verificato» badge), «Verificato · Ultima attività · IP», the id in monospace; `actions` on the right.
fn row(ui: &mut egui::Ui, d: &matrix_engine::verification::VerificationDevice, t: &DesignTokens, actions: impl FnOnce(&mut egui::Ui)) {
    let secondary = rgb(t.secondary);
    let mut meta = vec![if d.verified { i18n::t("Verified").to_owned() } else { String::new() }];
    meta.extend(d.last_seen_ts.map(|ms| i18n::t("Last active {when}").replace("{when}", &matrix_desktop::time_fmt::day_or_time(ms))));
    let meta = meta.into_iter().filter(|m| !m.is_empty()).collect::<Vec<_>>().join(" · ");
    let m = crate::metrics::get();
    let mut lines = vec![crate::rows::Line { tag: (!d.verified).then_some((i18n::t("Not verified"), rgb(t.error), rgb(t.on_accent))), ..crate::rows::Line::new(device_title(d), m.body + 1., rgb(t.text)) }];
    if !meta.is_empty() {
        lines.push(crate::rows::Line::new(&meta, m.secondary, secondary));
    }
    if let Some(ip) = &d.last_seen_ip {
        lines.push(crate::rows::Line::new(ip, m.secondary, secondary));
    }
    if d.display_name.is_some() {
        lines.push(crate::rows::Line { mono: true, ..crate::rows::Line::new(&d.device_id, m.secondary - 1., secondary) });
    }
    crate::rows::lines_row(
        ui,
        |ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(28., 28.), egui::Sense::hover());
            icon(ui.painter(), r, kind_of(device_title(d)), secondary);
        },
        &lines,
        actions,
    );
}

/// Whether a dialog of this page is open (Esc belongs to it, not to the drawer).
pub fn modal_open(v: &DeviceVerification) -> bool {
    v.delete_dialog().is_some() || v.rename_dialog().is_some() || v.popup_view().is_some() || v.keys.as_ref().is_some_and(|p| p.secret.is_some()) || v.identity.is_some()
}

/// The «Dispositivi» drawer, opened from «Impostazioni»; «‹» goes back there.
pub fn show(ctx: &egui::Context, v: &mut DeviceVerification, picture: &crate::avatar::Avatar, rail: &mut crate::rail::State, t: &DesignTokens) {
    let (mut back, mut begin, mut delete) = (false, None, None);
    let closed = crate::rail::drawer_back(ctx, rail.panel, "devices-drawer", i18n::t("Devices"), rail.devices, t, Some(&mut back), |ui, rect| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.;
                    account_header(ui, v.profile(), picture, t);
                    if let Some(own) = v.own().cloned() {
                        crate::settings::section(ui, i18n::t("This device"), t);
                        row(ui, &own, t, |ui| {
                            let rename = matrix_desktop::i18n::t("Rename");
                            if crate::icons::button(ui, crate::icons::Icon::PencilSimple, false, rename).on_hover_text(rename).clicked() {
                                v.open_rename();
                            }
                        });
                    }
                    crate::settings::section(ui, i18n::t("Other devices"), t);
                    let others = v.devices().to_vec();
                    // Only while the list has not arrived: an account with a single session has no other devices.
                    if others.is_empty() && v.own().is_none() {
                        ui.spinner();
                    }
                    for (i, d) in others.iter().enumerate() {
                        ui.push_id(&d.device_id, |ui| row(ui, d, t, |ui| {
                            use crate::icons::{self, Icon};
                            let disconnect = matrix_desktop::i18n::t("Disconnect");
                            if icons::button(ui, Icon::SignOut, false, disconnect).on_hover_text(disconnect).clicked() {
                                delete = Some(i);
                            }
                            if !d.verified {
                                let verify = matrix_desktop::i18n::t("Verify");
                                ui.scope(|ui| {
                                    ui.visuals_mut().widgets.inactive.fg_stroke.color = rgb(t.accent);
                                    if icons::button(ui, Icon::ShieldCheck, false, verify).on_hover_text(verify).clicked() {
                                        begin = Some(i);
                                    }
                                });
                            }
                        }));
                    }
                });
            });
        });
    });
    if let Some(i) = begin {
        v.begin(i);
    }
    if let Some(i) = delete {
        v.open_delete(i);
    }
    if back {
        if rail.devices_from_privacy { rail.set_category(crate::rail::Category::Privacy) } else { rail.set_settings(true) }
    } else if closed {
        rail.devices = false;
    }
}

/// The keys of the account, on «Privacy and security»: export, regenerate the recovery key and, without it, recover.
pub fn keys_section(ui: &mut egui::Ui, v: &mut DeviceVerification, f: &mut Fields, t: &DesignTokens) {
    crate::settings::section(ui, i18n::t("Keys"), t);
    mxid_line(ui, v.profile().map(|p| p.0.as_str()));
    if secret_row(ui, "export-row", &mut f.export_pass, i18n::t("Export password"), i18n::t("Export keys")) && !f.export_pass.is_empty() {
        // The password is judged before the dialog: a refused one must not leave an empty document behind.
        let pass = zeroize::Zeroizing::new(f.export_pass.clone());
        if matrix_desktop::key_export::check_password(&pass, &pass).is_ok() {
            crate::pick::save_start(ui.ctx(), i18n::t("Export keys"), i18n::t("gnobbi-keys.txt"));
        } else {
            start_export(v, std::path::PathBuf::new(), &pass);
        }
    }
    export_picked(v, f, crate::pick::done(i18n::t("Export keys")), start_export);
    if let Some(page) = &mut v.keys {
        // iOS: the temporary file leaves through the share sheet, once; its path means nothing to the user.
        if cfg!(target_os = "ios") {
            share_once_exported(matches!(page.line, Some((_, false))), f, |p| crate::pick::share(p, "other"));
        }
        // The refill copy is for the GPUI fields; here nothing refills, so nothing is kept.
        page.held = None;
        if let Some((text, error)) = &page.line {
            match (error, &f.export_path) {
                // Android: the path is a descriptor, the document's name is the user's business.
                (false, Some(p)) if !cfg!(target_os = "android") => ui.label(i18n::t("{text} in {path}").replace("{text}", text).replace("{path}", &p.display().to_string())),
                (true, _) => ui.colored_label(ui.visuals().error_fg_color, text.as_str()),
                _ => ui.label(text.as_str()),
            };
        }
    }
    if ui.button(i18n::t("Regenerate recovery key")).clicked() {
        v.keys = Some(matrix_desktop::key_export::KeysPage::new(matrix_desktop::key_export::KeysKind::Reset));
        v.reset_recovery(None);
    }
    if v.offers_recover_keys(true) {
        crate::settings::section(ui, i18n::t("Recover keys"), t);
        if secret_row(ui, "recover-row", &mut f.key, i18n::t("Recovery key"), i18n::t("Recover")) && !f.key.trim().is_empty() {
            v.recover_keys(zeroize::Zeroizing::new(std::mem::take(&mut f.key)));
        }
        if let Some(message) = v.key_recovery_message() {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
    }
}

/// A secret field and its button: one row when both fit, the button under the field when not. True on a click.
fn secret_row(ui: &mut egui::Ui, id: &str, text: &mut String, hint: &str, button: &str) -> bool {
    let mut clicked = false;
    crate::metrics::adaptive_row(ui, id, crate::metrics::get().gap, |row| {
        row.elastic(160., |ui| {
            ui.add(crate::metrics::line(text).password(true).desired_width(ui.available_width()).hint_text(hint));
        });
        row.end(|ui| clicked = ui.button(button).clicked());
    });
    clicked
}

/// «Disconnetti» (needs the account password) and «Rinomina» dialogs.
pub fn dialogs(ctx: &egui::Context, v: &mut DeviceVerification, f: &mut Fields, t: &DesignTokens) {
    if let Some(dialog) = v.delete_dialog() {
        let (counter, note, error, enabled) = (dialog.counter(), dialog.unknown_note(), dialog.error, dialog.confirm_enabled());
        let (mut go, mut cancelled) = (false, false);
        let mut cancel = crate::dialog::show(ctx, "device-sign-out", i18n::t("Sign out"), egui::Order::Tooltip, true, |ui| {
            ui.label(counter);
            if let Some(n) = note {
                ui.label(n);
            }
            let r = ui.add(crate::metrics::line(&mut f.password).password(true).hint_text(i18n::t("Password")));
            if let Some(e) = error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            ui.add_space(8.);
            let ready = enabled && !f.password.is_empty();
            let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), i18n::t("Sign out"), (true, ready), false, crate::dialog::Tone::Danger);
            go = yes.clicked() || (r.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) && ready);
            cancelled = no;
        });
        cancel |= cancelled;
        if go {
            v.submit_delete(zeroize::Zeroizing::new(std::mem::take(&mut f.password)));
        }
        if cancel {
            v.cancel_delete();
            zeroize::Zeroize::zeroize(&mut f.password);
        }
    }
    if let Some(dialog) = v.rename_dialog() {
        let (busy, error) = (dialog.busy, dialog.error);
        let (mut go, mut cancelled) = (false, false);
        let mut cancel = crate::dialog::show(ctx, "device-rename", i18n::t("Rename"), egui::Order::Tooltip, true, |ui| {
            ui.add(crate::metrics::line(&mut f.rename).hint_text(i18n::t("Device name")));
            if let Some(e) = error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            ui.add_space(8.);
            let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), i18n::t("Save"), (true, !busy && !f.rename.trim().is_empty()), busy, crate::dialog::Tone::Primary(t));
            (go, cancelled) = (yes.clicked(), no);
        });
        cancel |= cancelled;
        if go {
            v.submit_rename(f.rename.trim());
        }
        if cancel {
            v.cancel_rename();
        }
    }
}

/// The save dialog answered: export to the chosen path. No path (cancelled, or still open) leaves everything as is,
/// the typed password included. `start` is injected so tests need no engine.
fn export_picked(v: &mut DeviceVerification, f: &mut Fields, picked: Option<std::path::PathBuf>, start: impl FnOnce(&mut DeviceVerification, std::path::PathBuf, &zeroize::Zeroizing<String>)) {
    let Some(path) = picked else { return };
    f.export_path = Some(path.clone());
    let pass = zeroize::Zeroizing::new(std::mem::take(&mut f.export_pass));
    // The engine reauthenticates legacy profiles by phrase; this page has no phrase field, so it answers «Frase di sblocco errata» there.
    start(v, path, &pass);
}

/// A finished export is handed to `share` once: the path is taken, so the next frame finds nothing to share.
fn share_once_exported(done: bool, f: &mut Fields, share: impl FnOnce(&std::path::Path)) {
    if let Some(path) = f.export_path.take_if(|_| done) {
        share(&path);
    }
}

/// Opens the export page and queues the export, or leaves the password error on the page.
pub fn start_export(v: &mut DeviceVerification, path: std::path::PathBuf, pass: &zeroize::Zeroizing<String>) {
    use matrix_desktop::key_export::{KeysKind, KeysPage, check_password};
    let mut page = KeysPage::new(KeysKind::Export);
    let check = check_password(pass, pass);
    if let Err(error) = check {
        page.line = Some((error.text().into(), true));
    }
    v.keys = Some(page);
    if check.is_err() || !v.export_keys(path.clone(), pass, None) {
        drop(matrix_engine::key_export::save_fd(&path)); // nothing will write: close the document's descriptor
    }
}

pub enum Offer {
    Create,
    Recover(zeroize::Zeroizing<String>),
    NotNow,
    Never,
}

/// The first-sign-in question: no recovery key → «Crea chiave di recupero» (nothing is written until then);
/// a key exists but this device lacks it → «Inserisci chiave di recupero» (never Create: it would replace the key).
pub fn offer(ctx: &egui::Context, v: &DeviceVerification, suppressed: bool, f: &mut Fields, t: &DesignTokens) -> Option<Offer> {
    use matrix_desktop::key_export::OfferKind;
    let kind = v.recovery_offer(suppressed)?;
    offer_window(ctx, kind == OfferKind::Enter, v.profile().map(|p| p.0.as_str()), v.key_recovery(), v.key_recovery_message(), v.recovery_done(), f, t)
}

/// The dialog itself, from plain state (also driven by the screenshot hook). «Recupera» is the one primary action;
/// «Annulla» is secondary, «Non chiedere più» a quiet link. The body scrolls when the keyboard leaves little room.
fn offer_window(ctx: &egui::Context, enter: bool, mxid: Option<&str>, state: Option<RecoveryState>, failure: Option<&str>, done: bool, f: &mut Fields, t: &DesignTokens) -> Option<Offer> {
    let mut answer = None;
    let busy = state == Some(RecoveryState::Pending);
    let closed = crate::dialog::show(ctx, "recovery-offer", i18n::t("Recovery key"), egui::Order::Tooltip, !busy, |ui| {
            mxid_line(ui, mxid);
            if done {
                ui.label(i18n::t("Keys recovered"));
                ui.add_space(8.);
                if primary(ui, true, i18n::t("Done"), t) {
                    answer = Some(Offer::NotNow);
                }
                return;
            }
            // What the dialog is about, for a screen reader only: nothing explains itself on screen.
            let about = if enter { i18n::t("This device does not have the account's recovery keys: enter the key to read old encrypted messages") } else { i18n::t("This account has no recovery key: without one, encrypted messages are lost with the devices") };
            ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, about));
            let mut submit = false;
            if enter {
                let eye = egui::Id::new("offer-key-eye");
                let shown = ui.data(|d| d.get_temp::<bool>(eye)).unwrap_or(false);
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - crate::metrics::button() - 8.).max(80.);
                    let r = ui.add_enabled(!busy, crate::metrics::line(&mut f.key).password(!shown).ime_purpose(egui::IMEPurpose::Password).desired_width(width).hint_text(i18n::t("Recovery key")));
                    submit = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let (icon, name) = if shown { (crate::icons::Icon::EyeSlash, i18n::t("Hide password")) } else { (crate::icons::Icon::Eye, i18n::t("Show password")) };
                    if crate::icons::button(ui, icon, false, name).on_hover_text(name).clicked() {
                        ui.data_mut(|d| d.insert_temp(eye, !shown));
                    }
                });
                if busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(i18n::t("Restoring…"));
                    });
                } else if let Some(message) = failure {
                    ui.colored_label(ui.visuals().error_fg_color, message);
                }
                ui.add_space(4.);
            }
            let ready = !busy && !f.key.trim().is_empty();
            // Not while restoring: «Annulla»/«Non ora» would hide the progress and the outcome.
            let (go, no) = if enter { (i18n::t("Recover"), i18n::t("Cancel")) } else { (i18n::t("Create recovery key"), i18n::t("Not now")) };
            let (cancel, yes) = crate::dialog::actions(ui, no, go, (!busy, !enter || ready), false, crate::dialog::Tone::Primary(t));
            let yes = yes.clicked();
            if enter && (yes || submit) && ready {
                answer = Some(Offer::Recover(zeroize::Zeroizing::new(std::mem::take(&mut f.key))));
            } else if !enter && yes {
                answer = Some(Offer::Create);
            }
            if cancel {
                answer = Some(Offer::NotNow);
            }
            ui.add_space(8.);
            let never = egui::RichText::new(i18n::t("Don't ask again for this account")).size(crate::metrics::get().secondary).color(rgb(t.secondary));
            if ui.add_enabled(!busy, egui::Button::new(never).frame(false).wrap().min_size(egui::vec2(ui.available_width(), crate::metrics::button()))).clicked() {
                answer = Some(Offer::Never);
            }
    });
    if closed {
        answer = Some(Offer::NotNow);
    }
    if matches!(answer, Some(Offer::NotNow | Offer::Never)) {
        f.key.clear();
    }
    answer
}

/// The account this page works on, from the same `DeviceVerification` that runs its commands: picture, name, mxid.
fn account_header(ui: &mut egui::Ui, profile: Option<&(String, Option<String>)>, picture: &crate::avatar::Avatar, t: &DesignTokens) {
    let Some((id, name)) = profile else { return };
    let name = name.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or(id);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(32.), egui::Sense::hover());
        crate::avatar::paint(ui, rect.center(), 32., rgb(crate::AVATAR), picture, &matrix_desktop::initials(name), 14., rgb(t.on_accent));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.add(egui::Label::new(RichText::new(name).color(rgb(t.text))).truncate());
            if name != id { ui.add(egui::Label::new(RichText::new(id).size(crate::metrics::get().secondary).color(rgb(t.secondary))).truncate()); }
        });
    });
}

/// The account the keys on this page belong to: the mxid, as plain data.
fn mxid_line(ui: &mut egui::Ui, mxid: Option<&str>) {
    if let Some(id) = mxid {
        ui.add(egui::Label::new(RichText::new(id).monospace()).selectable(true));
    }
}

/// Full row on touch (equal, easy targets), natural width on desktop.
fn full_width(ui: &egui::Ui) -> f32 { if crate::mobile::touch() { ui.available_width() } else { 0. } }

fn primary(ui: &mut egui::Ui, enabled: bool, label: &str, t: &DesignTokens) -> bool {
    let button = egui::Button::new(egui::RichText::new(label).color(rgb(t.on_accent))).fill(rgb(t.accent));
    ui.add_enabled_ui(enabled, |ui| ui.add(button.min_size(egui::vec2(full_width(ui), crate::metrics::button())))).inner.clicked()
}

/// Debug builds, GNOBBI_EGUI_VIEW=recovery-key[-filled|-busy|-failed|-done]: the dialog alone, with made-up state.
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    use matrix_engine::signin::RecoveryFailure;
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(kind) = view.strip_prefix("recovery-key") else { return };
    let mut f = Fields::default();
    if !kind.is_empty() && kind != "-done" { f.key = "EsTu 4kqz 9x2m VWfa".into(); }
    let state = match kind { "-busy" => Some(RecoveryState::Pending), "-failed" => Some(RecoveryState::Failed(RecoveryFailure::InvalidKey)), _ => None };
    offer_window(ctx, true, Some("@demo:example.org"), state, (kind == "-failed").then(|| i18n::t("Wrong key. Check it and try again.")), kind == "-done", &mut f, t);
}

/// «Reimposta identità»: the question, the authentication, the wait, the new key (shown once). Returns the approval page to open.
pub fn identity_reset(ctx: &egui::Context, v: &mut DeviceVerification, f: &mut Fields, t: &DesignTokens) -> Option<matrix_desktop::SafeWebUrl> {
    use matrix_desktop::identity_reset::{Step, error_text};
    let title = i18n::t("Reset identity");
    let (mut start, mut cancel, mut done, mut open, mut password) = (false, false, false, false, None);
    // A password typed while the last command is still on its way would be taken and lost.
    let busy = v.identity_busy();
    let question = v.profile().map_or_else(|| title.to_owned(), |(user, _)| i18n::t("Reset identity of {user}?").replace("{user}", &crate::list::clean_single_line(user)));
    match &mut v.identity {
        None => return None,
        Some(Step::Confirm) => match crate::list::confirm_modal(ctx, egui::Id::new("identity-reset"), &question, title, |ui| {
            ui.label(i18n::t("Previous encrypted messages will no longer be readable"));
        }) {
            Some(true) => start = true,
            Some(false) => cancel = true,
            None => {}
        },
        Some(step) => {
            // The new key is shown once: only «Done» leaves it.
            let closable = !matches!(step, Step::Key { .. } | Step::Working { cancel: false });
            let closed = crate::dialog::show(ctx, "identity-reset-steps", title, egui::Order::Tooltip, closable, |ui| {
                match step {
                    Step::Starting => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(i18n::t("Resetting…"));
                            ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| cancel = ui.button(i18n::t("Cancel")).clicked());
                        });
                    }
                    Step::Working { cancel: can_cancel } => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(i18n::t("Resetting…"));
                            if *can_cancel {
                                ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| cancel = ui.button(i18n::t("Cancel")).clicked());
                            }
                        });
                    }
                    Step::Password { error } => {
                        let r = ui.add(crate::metrics::line(&mut f.password).password(true).hint_text(i18n::t("Password")));
                        if let Some(e) = error {
                            ui.colored_label(ui.visuals().error_fg_color, error_text(*e));
                        }
                        ui.add_space(8.);
                        let ready = !f.password.is_empty() && !busy;
                        let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), title, (true, ready), busy, crate::dialog::Tone::Danger);
                        cancel = no;
                        if yes.clicked() || (r.lost_focus() && ready && ctx.input(|i| i.key_pressed(egui::Key::Enter))) {
                            password = Some(zeroize::Zeroizing::new(std::mem::take(&mut f.password)));
                        }
                    }
                    Step::Link(_) => {
                        let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), i18n::t("Open link"), (true, true), false, crate::dialog::Tone::Primary(t));
                        (cancel, open) = (no, yes.clicked());
                    }
                    Step::Failed(e) => {
                        let line = egui::RichText::new(error_text(*e)).color(ui.visuals().error_fg_color);
                        let width = crate::metrics::button_width(ui, i18n::t("Close"));
                        cancel = crate::metrics::action_row(ui, line, width, |ui| ui.button(i18n::t("Close")).clicked());
                    }
                    Step::Key { secret, kept } => {
                        key_view(ui, secret.expose(), kept);
                        crate::settings::switch(ui, i18n::t("I kept it elsewhere"), kept, t);
                        done = primary(ui, *kept, i18n::t("Done"), t);
                    }
                    Step::Confirm => {}
                }
            });
            cancel |= closed;
        }
    }
    if cancel {
        zeroize::Zeroize::zeroize(&mut f.password);
        v.cancel_identity_reset();
    }
    if start {
        v.start_identity_reset();
    }
    if let Some(p) = password {
        v.submit_identity_password(p);
    }
    if done {
        v.confirm_identity_key_saved();
    }
    if open { v.open_identity_link() } else { None }
}

/// The one view of a freshly created recovery key (here and in the sign-in step): readable, selectable,
/// «Copia» (clipboard wiped after `CLIPBOARD_SECONDS`) and «Salva su file»; either one sets `kept`.
pub fn key_view(ui: &mut egui::Ui, key: &str, kept: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::Label::new(RichText::new(key).monospace().size(15.)).selectable(true));
        let copy = |ctx: &egui::Context| crate::secret_clip::copy(ctx, key);
        if crate::info::copy_button_with(ui, "recovery-key", i18n::t("Copy recovery key"), copy).on_hover_text(i18n::t("Copy recovery key")).clicked() {
            *kept = true;
        }
    });
    ui.label(i18n::t("Save it now: it will not be shown again"));
    let failed = save_failed_id(ui, key);
    if ui.add(egui::Button::new(i18n::t("Save to file")).min_size(egui::vec2(full_width(ui), crate::metrics::button()))).clicked() {
        ui.data_mut(|d| d.remove::<bool>(failed));
        crate::pick::save_start(ui.ctx(), i18n::t("Save to file"), i18n::t("gnobbi-recovery-key.txt"));
    }
    if let Some(path) = crate::pick::done(i18n::t("Save to file")) {
        let saved = save_key_file(&path, key, kept);
        ui.data_mut(|d| d.insert_temp(failed, !saved));
        if saved { crate::pick::share(&path, "other"); }
    }
    if ui.data(|d| d.get_temp::<bool>(failed)).unwrap_or(false) {
        ui.colored_label(ui.visuals().error_fg_color, i18n::t("Could not save the file"));
    }
}

/// The error line belongs to one key and one attempt: the flag is per key (the id hashes it, nothing is stored) and a new click clears it.
fn save_failed_id(ui: &egui::Ui, key: &str) -> egui::Id {
    ui.id().with(("save-failed", key))
}

/// Writes the key file; `kept` is set only when that worked.
fn save_key_file(path: &std::path::Path, key: &str, kept: &mut bool) -> bool {
    let written = matrix_desktop::key_export::write_key_file(path, key);
    *kept |= written.is_ok();
    written.is_ok()
}

/// The new recovery key, shown once: readable, selectable, with «Copia» and «Salva su file»; «Fatto» wipes it.
/// Also the progress and error of the creation while the Devices drawer may be closed.
pub fn new_key(ctx: &egui::Context, v: &mut DeviceVerification, t: &DesignTokens) {
    use matrix_desktop::key_export::*;
    let mxid = v.profile().map(|p| p.0.clone());
    let Some(page) = v.keys.as_mut().filter(|p| p.kind == KeysKind::Reset) else { return };
    let key = page.secret.as_ref().map(|s| s.expose().to_owned());
    if key.is_none() && !page.busy && page.line.is_none() {
        return;
    }
    let mut close = false;
    crate::dialog::show(ctx, "new-recovery-key", i18n::t("New recovery key"), egui::Order::Tooltip, false, |ui| {
        mxid_line(ui, mxid.as_deref());
        let Some(key) = &key else {
            if page.busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(i18n::t("Regenerating…"));
                });
            } else if let Some((text, _)) = &page.line {
                ui.colored_label(ui.visuals().error_fg_color, text.as_str());
                close = ui.add(egui::Button::new(i18n::t("Close")).min_size(egui::vec2(full_width(ui), crate::metrics::button()))).clicked();
            }
            return;
        };
        key_view(ui, key, &mut page.kept);
        crate::settings::switch(ui, i18n::t("I kept it elsewhere"), &mut page.kept, t);
        close = ui.add_enabled(page.kept, egui::Button::new(i18n::t("Done")).min_size(egui::vec2(full_width(ui), crate::metrics::button()))).clicked();
    });
    if close {
        v.confirm_key_saved();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_key_write_does_not_keep_the_key() {
        let mut kept = false;
        assert!(!save_key_file(std::path::Path::new("/nonexistent-dir/key.txt"), "EsTx abcd", &mut kept));
        assert!(!kept);
        let ok = std::env::temp_dir().join(format!("gnobbi-key-{}.txt", std::process::id()));
        assert!(save_key_file(&ok, "EsTx abcd", &mut kept) && kept);
        let _ = std::fs::remove_file(ok);
    }

    #[test]
    fn save_error_does_not_follow_the_next_key() {
        let ctx = crate::icons::test_context();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let first = save_failed_id(ui, "EsTx first");
            ui.data_mut(|d| d.insert_temp(first, true));
            assert_ne!(first, save_failed_id(ui, "EsTx second"));
            assert!(ui.data(|d| d.get_temp::<bool>(save_failed_id(ui, "EsTx second"))).is_none());
        });
        out.textures_delta.clear();
    }

    #[test]
    fn platform_comes_from_the_name() {
        assert_eq!(kind_of("Gnobbi (macOS)"), Kind::Desktop);
        assert_eq!(kind_of("Element iOS"), Kind::Phone);
        assert_eq!(kind_of("Firefox su Linux"), Kind::Web);
        assert_eq!(kind_of("ABCDEFGHIJ"), Kind::Other);
    }

    fn fields() -> Fields {
        Fields { export_pass: "segreta".into(), ..Fields::default() }
    }

    #[test]
    fn chosen_path_is_exported() {
        let mut v = DeviceVerification::new(matrix_domain::AccountId::new(7));
        let mut f = fields();
        let mut seen = None;
        export_picked(&mut v, &mut f, Some("/scelto/k.txt".into()), |_, p, pass| seen = Some((p, pass.to_string())));
        assert_eq!(seen, Some(("/scelto/k.txt".into(), "segreta".to_string())));
        assert!(f.export_pass.is_empty());
    }

    #[test]
    fn finished_export_is_shared_once() {
        let mut f = fields();
        f.export_path = Some("/tmp/gnobbi-keys.txt".into());
        let mut shared = Vec::new();
        share_once_exported(false, &mut f, |p| shared.push(p.to_owned()));
        assert!(shared.is_empty() && f.export_path.is_some());
        for _ in 0..2 {
            share_once_exported(true, &mut f, |p| shared.push(p.to_owned()));
        }
        assert_eq!(shared, vec![std::path::PathBuf::from("/tmp/gnobbi-keys.txt")]);
    }

    /// Recovery key (hidden and shown), export passphrase: always a secret for the keyboard, and pasted text is kept.
    #[test]
    fn recovery_key_and_passphrase_stay_secret_when_shown() {
        use crate::exact_fields_tests::{PASTED, context, purposes};
        use egui::IMEPurpose::Password;
        for shown in [false, true] {
            let (ctx, mut f) = (context(), fields());
            f.key.clear();
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("offer-key-eye"), shown));
            let mut draw = |ui: &mut egui::Ui| { offer_window(ui.ctx(), true, None, None, None, false, &mut f, &matrix_desktop::DARK); };
            assert_eq!(purposes(&ctx, &mut draw), [Password], "recovery key, shown {shown}");
        }
        let (ctx, mut text) = (context(), String::new());
        assert_eq!(purposes(&ctx, |ui| { secret_row(ui, "row", &mut text, "Password", "Go"); }), [Password]);
        let frame = |events, text: &mut String| {
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| { secret_row(ui, "row", text, "Password", "Go"); });
            out.textures_delta.clear();
        };
        text.clear();
        let tab = [true, false].map(|pressed| egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed, repeat: false, modifiers: Default::default() });
        for _ in 0..4 {
            if ctx.text_edit_focused() { break; }
            frame(tab.to_vec(), &mut text);
            frame(vec![], &mut text);
        }
        frame(vec![egui::Event::Paste(PASTED.into())], &mut text);
        assert!(text == PASTED, "pasted passphrase changed");
    }

    #[test]
    fn cancelled_dialog_keeps_the_password() {
        let mut v = DeviceVerification::new(matrix_domain::AccountId::new(7));
        let mut f = fields();
        export_picked(&mut v, &mut f, None, |_, _, _| panic!("no export"));
        assert_eq!(f.export_pass, "segreta");
        assert!(v.keys.is_none());
    }

    /// Window and button rectangles (accesskit) after the layout settled, at `width` points wide.
    fn rects(width: f32, touch: bool, mut run: impl FnMut(&egui::Context)) -> Vec<(String, String, egui::Rect)> {
        use egui::{Rect, pos2};
        crate::mobile::FORCE_TOUCH.set(touch);
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let mut found = Vec::new();
        for _ in 0..8 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 700.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| run(ui.ctx()));
            out.textures_delta.clear();
            found = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter_map(|(_, n)| Some((format!("{:?}", n.role()), n.label().or(n.value()).unwrap_or("").to_owned(), n.bounds().map(|b| Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))?))).collect();
        }
        crate::mobile::FORCE_TOUCH.set(false);
        found
    }

    /// The two buttons: equal width (±1), on one row or stacked, inside the screen.
    fn assert_pair(found: &[(String, String, egui::Rect)], first: &str, second: &str, width: f32, what: &str) {
        let find = |label: &str| found.iter().find(|(r, l, _)| r == "Button" && l == label).unwrap_or_else(|| panic!("{what}: no Button «{label}»")).2;
        let (a, b) = (find(first), find(second));
        // «Save to file» and «Done» sit one under the other, natural width on a desktop.
        if width <= 600. || !what.ends_with("new key") {
            assert!((a.width() - b.width()).abs() <= 1., "{what}: widths {} vs {}", a.width(), b.width());
        }
        assert!((a.top() - b.top()).abs() <= 1. || b.top() >= a.bottom() - 1. || a.top() >= b.bottom() - 1., "{what}: neither one row nor stacked {a:?} {b:?}");
        assert!(a.left() >= -0.5 && b.left() >= -0.5 && a.right() <= width + 0.5 && b.right() <= width + 0.5, "{what}: buttons outside the screen {a:?} {b:?}");
    }

    #[test]
    fn drawer_fields_and_buttons_stay_inside_the_drawer() {
        use matrix_engine::verification::VerificationEvent;
        let account_id = matrix_domain::AccountId::new(7);
        let mut langs: Vec<&'static str> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/locales")).unwrap().filter_map(|e| e.ok()?.path().file_stem()?.to_str().map(|l| &*l.to_owned().leak())).collect();
        langs.push("en");
        for lang in langs {
            i18n::apply(i18n::Preference::Fixed(lang), None);
            // 291 = a 436 phone at zoom 150; 853 = a 1280 window at zoom 150.
            for (width, touch) in [(291., true), (436., true), (853., false), (1280., false)] {
                let mut v = DeviceVerification::new(account_id);
                v.apply(VerificationEvent::KeysComplete { account_id, complete: false });
                let mut rail = crate::rail::State { panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(76., 700.))), ..Default::default() };
                if crate::dir::rtl() {
                    rail.panel = Some(egui::Rect::from_min_size(egui::pos2(width - 76., 0.), egui::vec2(76., 700.)));
                }
                let mut f = Fields::default();
                // The keys are on «Privacy and security»: its drawer, with that page's margins.
                let found = rects(width, touch, |ctx| {
                    let mut back = false;
                    crate::rail::drawer_back(ctx, rail.panel, "privacy-drawer", "", true, &matrix_desktop::DARK, Some(&mut back), |ui, rect| {
                        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                            egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| keys_section(ui, &mut v, &mut f, &matrix_desktop::DARK));
                        });
                    });
                });
                let what = format!("{lang} {width}");
                let of = |role: &str, label: &str| found.iter().find(|(r, l, _)| r == role && l == label).unwrap_or_else(|| panic!("{what}: no {role} «{label}» in {found:?}")).2;
                // A phone page closes with «‹» and is the whole screen. Wide, the drawer runs from the rail to 30 past the centre of
                // its X, mirrored in RTL.
                let (left, right) = if touch {
                    of("Button", i18n::t("Back"));
                    (0., width)
                } else {
                    let head = of("Button", i18n::t("Close")).center().x;
                    if crate::dir::rtl() { (head - 30., width) } else { (0., head + 30.) }
                };
                let mut fields: Vec<egui::Rect> = found.iter().filter(|(r, _, _)| r == "PasswordInput").map(|(_, _, b)| *b).collect();
                assert_eq!(fields.len(), 2, "{what}: {found:?}");
                // accesskit hands the nodes out in no particular order: export is the upper field.
                fields.sort_by(|a, b| a.top().total_cmp(&b.top()));
                let buttons = [i18n::t("Export keys"), i18n::t("Recover"), i18n::t("Regenerate recovery key")].map(|l| of("Button", l));
                for r in fields.iter().chain(&buttons) {
                    assert!(r.left() >= left - 0.5 && r.right() <= right + 0.5 && right <= width + 0.5, "{what}: {r:?} outside {left}..{right}");
                }
                for (field, button) in fields.iter().zip(&buttons) {
                    assert!(!field.shrink(0.5).intersects(button.shrink(0.5)), "{what}: overlap {field:?} {button:?}");
                    assert!(field.width() >= 150., "{what}: field too narrow {field:?}");
                    assert!(button.width() > button.height(), "{what}: button label broken into letters {button:?}");
                    if button.top() < field.bottom() {
                        assert_eq!(button.center().x < field.center().x, crate::dir::rtl(), "{what}: row not mirrored {field:?} {button:?}");
                    }
                }
            }
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
    }

    #[test]
    fn dialog_buttons_are_equal_and_inside_the_screen_in_every_catalog() {
        let mut langs: Vec<&'static str> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/locales")).unwrap().filter_map(|e| e.ok()?.path().file_stem()?.to_str().map(|l| &*l.to_owned().leak())).collect();
        langs.push("en");
        assert!(langs.len() >= 23, "catalogs found: {langs:?}");
        for &lang in &langs {
            i18n::apply(i18n::Preference::Fixed(lang), None);
            for (width, touch) in [(291., true), (436., true), (1280., false)] {
                for enter in [true, false] {
                    let mut f = Fields::default();
                    let found = rects(width, touch, |ctx| { offer_window(ctx, enter, Some("@demo:example.org"), None, None, false, &mut f, &matrix_desktop::DARK); });
                    let (go, no) = if enter { (i18n::t("Recover"), i18n::t("Cancel")) } else { (i18n::t("Create recovery key"), i18n::t("Not now")) };
                    assert_pair(&found, no, go, width, &format!("{lang} {width} enter={enter}"));
                }
                use matrix_desktop::key_export::{KeysKind, KeysPage};
                let mut v = DeviceVerification::new(matrix_domain::AccountId::new(7));
                let mut page = KeysPage::new(KeysKind::Reset);
                page.secret = Some(matrix_engine::recovery::RecoverySecret::fixture("EsTx abcd efgh ijkl mnop qrst uvwx yzAB CDEF GHJK LMNP QRST"));
                v.keys = Some(page);
                let found = rects(width, touch, |ctx| new_key(ctx, &mut v, &matrix_desktop::DARK));
                assert_pair(&found, i18n::t("Save to file"), i18n::t("Done"), width, &format!("{lang} {width} new key"));
                let (save, done) = (i18n::t("Save to file"), i18n::t("Done"));
                let h = |l: &str| found.iter().find(|(r, x, _)| r == "Button" && x == l).unwrap().2.height();
                assert!((h(save) - h(done)).abs() <= 1., "{lang} {width}: «Save to file» {} high, «Done» {}", h(save), h(done));
            }
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
    }
}
