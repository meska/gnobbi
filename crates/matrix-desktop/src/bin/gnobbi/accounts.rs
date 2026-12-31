//! «Account» drawer: the card of the account on screen (name and picture, editable where the server allows)
//! and the other accounts of the catalog, all running in this app; the switch icon brings one on screen and leaves the drawer as it is.
use matrix_desktop::i18n;
use crate::list::rgb;
use crate::avatar_editor::Editor;
use crate::session::Session;
use eframe::egui::{self, RichText};
use matrix_desktop::{AccountCatalog, AppDirs, DesignTokens};
use matrix_engine::verification::ProfileAvatar;
use std::path::PathBuf;

/// The picture the next «Salva» writes.
#[derive(Default)]
enum Photo {
    #[default]
    Keep,
    Remove,
    Set(PathBuf, egui::TextureHandle),
}

/// What the user is editing on the card; nothing is written before «Salva».
#[derive(Default)]
pub struct Form {
    name: String,
    /// The status phrase field, and the server value it was last filled from.
    status: String,
    status_seed: Option<Option<String>>,
    /// The phrase field takes the keyboard as soon as it is drawn.
    focus_status: bool,
    /// The profile the name field was filled from: a new one (saved, other account) refills it.
    seeded: Option<(String, Option<String>)>,
    photo: Photo,
    /// The retouch window; kept (closed) after «Applica» so the same picture can be adjusted again.
    editor: Option<Editor>,
    /// «Genera gnomo» / «Genera gnoma»: how many gnomes were asked of each gender [male, female] (the first is the account's own, each next one is another).
    gnomes: [u32; 2],
    /// A «Salva» is on its way: a good answer drops the chosen picture (the server's one is shown again).
    sent: bool,
    /// Test hook state (see `card`).
    hooked: bool,
    hook_save: bool,
    /// The profile folder of the card on screen: where the draft picture lives, so a discard can delete it.
    profile: PathBuf,
}

impl Form {
    /// The counter for the next gnome of this gender: each gender counts on its own, so the other one's first (the account's own) stays reachable.
    fn next_gnome(&mut self, female: bool) -> u32 {
        let n = &mut self.gnomes[usize::from(female)];
        *n += 1;
        *n - 1
    }

    /// Drops everything not saved (name, chosen picture, gnome, removal) and the draft file: the card shows the server's profile again.
    pub fn discard(&mut self) {
        if self.editor.is_some() || !matches!(self.photo, Photo::Keep) {
            let _ = std::fs::remove_file(draft(&self.profile));
        }
        *self = Form { hooked: self.hooked, focus_status: self.focus_status, profile: std::mem::take(&mut self.profile), ..Default::default() };
    }

    /// Fills the field from the server unless it holds an edit, which stays.
    fn follow_status(&mut self, server: &Option<String>) {
        if self.status_seed.as_ref() == Some(server) {
            return;
        }
        let clean = matrix_engine::presence::clean_status;
        let seeded = self.status_seed.take().flatten();
        if clean(&self.status) == seeded {
            self.status = server.clone().unwrap_or_default();
        }
        self.status_seed = Some(server.clone());
    }

    /// The card is now on `profile`'s folder: what was edited on another account is dropped first, so it never lands on this one.
    fn follow(&mut self, profile: &std::path::Path) {
        if !self.profile.as_os_str().is_empty() && self.profile != profile {
            self.discard();
        }
        profile.clone_into(&mut self.profile);
    }

    /// A file from the picker or dropped on the window opens the retouch window; `profile` is the account's private folder.
    pub fn pick(&mut self, path: PathBuf, profile: &std::path::Path, ctx: &egui::Context) {
        profile.clone_into(&mut self.profile);
        self.editor = Some(Editor::from_file(path, draft(profile), ctx));
    }

    /// Test hook, debug builds only: the retouch window alone on GNOBBI_EGUI_PHOTO, with no account (GNOBBI_EGUI_VIEW=avatar-editor).
    #[cfg(debug_assertions)]
    pub fn demo(&mut self, ctx: &egui::Context, t: &DesignTokens) {
        if let (None, Ok(path)) = (&self.editor, matrix_desktop::hooks::var("GNOBBI_EGUI_PHOTO")) {
            // GNOBBI_EGUI_PHOTO=gnome:<seed> | gnome-f:<seed> shows that gnome's real render in the retouch window.
            let path = match path.split_once(':') {
                Some((kind @ ("gnome" | "gnome-f"), seed)) => {
                    let png = std::env::temp_dir().join("gnobbi-demo-gnome.png");
                    let _ = matrix_desktop::gnome::render_gnome(seed, kind == "gnome-f", 512).map(|i| i.save(&png));
                    png.to_string_lossy().into_owned()
                }
                _ => path,
            };
            self.pick(path.into(), &std::env::temp_dir(), ctx);
        }
        if let Some(e) = &mut self.editor {
            e.show(ctx, t);
        }
    }

    /// The retouch window is on screen (Esc belongs to it).
    pub fn editing(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.open)
    }
}

/// Where «Applica» writes the picture «Salva» uploads: one file in the account's private folder, gone with the account.
fn draft(profile: &std::path::Path) -> PathBuf {
    profile.join("avatar-draft.png")
}

/// «Salva» is offered only with something to write and no picture on its way: a save would drop a busy editor and rewrite its draft file mid-upload.
fn save_offered(f: &Form, dirty: bool) -> bool {
    dirty && !f.editor.as_ref().is_some_and(Editor::busy)
}

/// «Salva» and «Ripristina», both off while a picture is on its way. «Salva» wants something it can write (`dirty`), «Ripristina» any unsaved edit (`edited`, also an emptied name). «Ripristina» drops the edits on the spot; returns whether «Salva» was pressed.
fn save_buttons(ui: &mut egui::Ui, f: &mut Form, dirty: bool, edited: bool) -> bool {
    let save = ui.add_enabled(save_offered(f, dirty), egui::Button::new(i18n::t("Save"))).clicked();
    if ui.add_enabled(save_offered(f, edited), egui::Button::new(i18n::t("Restore"))).clicked() {
        f.discard();
    }
    save
}

/// The card's buttons: the photo row («Scegli foto…», «Rimuovi foto»), then «Salva» / «Ripristina» on a row of their own, so no catalog can push one over another.
/// Returns (choose pressed, save pressed).
fn profile_buttons(ui: &mut egui::Ui, f: &mut Form, can_photo: bool, on_server: bool, busy: bool, dirty: bool, edited: bool) -> (bool, bool) {
    let (mut choose, mut save) = (false, false);
    if can_photo {
        let has_photo = match f.photo {
            Photo::Keep => on_server,
            Photo::Set(..) => true,
            Photo::Remove => false,
        };
        let labels = [i18n::t("Choose photo…"), i18n::t("Remove photo")];
        let pressed = button_row(ui, "photo-buttons", &labels[..if has_photo { 2 } else { 1 }]);
        choose = pressed == Some(0);
        if pressed == Some(1) {
            // Nothing to remove on the server: dropping the choice is enough.
            f.photo = if on_server { Photo::Remove } else { Photo::Keep };
            f.editor = None;
        }
    }
    ui.horizontal(|ui| {
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
            if busy {
                ui.spinner();
            } else {
                save = save_buttons(ui, f, dirty, edited);
            }
        });
    });
    (choose, save)
}

/// Buttons side by side; on touch they share the row equally when they fit and each takes a whole one when not. The pressed one.
fn button_row(ui: &mut egui::Ui, id: &str, labels: &[&str]) -> Option<usize> {
    let mut pressed = None;
    if !crate::mobile::touch() {
        ui.horizontal_wrapped(|ui| {
            for (i, label) in labels.iter().enumerate() {
                if ui.button(*label).clicked() {
                    pressed = Some(i);
                }
            }
        });
        return pressed;
    }
    let font = egui::TextStyle::Button.resolve(ui.style());
    let widest = labels.iter().map(|l| ui.painter().layout_no_wrap((*l).to_owned(), font.clone(), egui::Color32::PLACEHOLDER).size().x).fold(0., f32::max);
    let basis = (widest + 2. * ui.spacing().button_padding.x).min(ui.available_width());
    crate::metrics::adaptive_row(ui, id, crate::metrics::get().gap, |row| {
        for (i, label) in labels.iter().enumerate() {
            row.elastic(basis, |ui| {
                if ui.add_sized([ui.available_width(), crate::metrics::button()], egui::Button::new(*label)).clicked() {
                    pressed = Some(i);
                }
            });
        }
    });
    pressed
}

/// «Genera gnomo» / «Genera gnoma»: both off while a picture is on its way. Returns the pressed gender (true = female).
fn gnome_buttons(ui: &mut egui::Ui, f: &Form) -> Option<bool> {
    let mut asked = None;
    ui.add_enabled_ui(!f.editor.as_ref().is_some_and(Editor::busy), |ui| {
        asked = button_row(ui, "gnome-buttons", &[i18n::t("Generate gnome"), i18n::t("Generate female gnome")]).map(|i| i == 1);
    });
    asked
}

/// A gnome of this gender was asked: it takes that gender's next counter.
fn ask_gnome(f: &mut Form, female: bool, make: impl FnOnce(u32) -> Editor) {
    f.editor = Some(make(f.next_gnome(female)));
}

/// The card of the account on screen. False until the profile has arrived (the plain row is drawn instead).
fn card(ui: &mut egui::Ui, s: &mut Session, f: &mut Form, profile: &std::path::Path, logout: &mut bool, t: &DesignTokens) -> bool {
    let Some(shown) = s.verification.as_ref().and_then(|v| v.profile().cloned()) else { return false };
    f.follow(profile);
    // Our phrase: only on a server with presence, and only once read, so an unread one is never saved as empty.
    if s.read_own_status(std::time::Instant::now()) {
        ui.ctx().request_repaint();
    }
    let status = s.own_status.clone().filter(|_| s.presence_supported);
    if let Some(server) = &status {
        f.follow_status(server);
    }
    // For the next read, or the next «is there presence?».
    ui.ctx().request_repaint_after(std::time::Duration::from_secs(15));
    let status_changed = status.as_ref().is_some_and(|server| matrix_engine::presence::clean_status(&f.status) != *server);
    let Some(v) = &mut s.verification else { return false };
    // Until the server's answer arrives nothing is editable, so no control appears and then vanishes.
    let (can_name, can_photo) = s.profile_caps.unwrap_or((false, false));
    if f.seeded.as_ref() != Some(&shown) {
        f.name = shown.1.clone().unwrap_or_default();
        f.seeded = Some(shown.clone());
    }
    let mut gnome: Option<bool> = None;
    // Test hook: GNOBBI_EGUI_NAME=<text> and GNOBBI_EGUI_PHOTO=<file>|remove fill the card once; GNOBBI_EGUI_CONFIRM presses «Salva».
    if !f.hooked && s.profile_caps.is_some() {
        f.hooked = true;
        if let Ok(name) = matrix_desktop::hooks::var("GNOBBI_EGUI_NAME") {
            f.name = name;
        }
        match matrix_desktop::hooks::var("GNOBBI_EGUI_PHOTO") {
            Ok(p) if p == "remove" => f.photo = Photo::Remove,
            Ok(p) => f.pick(p.into(), profile, ui.ctx()),
            Err(_) => {}
        }
        // GNOBBI_EGUI_GNOME presses «Genera gnomo» once; the value `f` presses «Genera gnoma».
        gnome = matrix_desktop::hooks::var("GNOBBI_EGUI_GNOME").ok().map(|v| v == "f");
        f.hook_save = matrix_desktop::hooks::var_os("GNOBBI_EGUI_CONFIRM").is_some();
        // With the confirm hook the retouch window applies the picture as it is.
        if let Some(e) = f.editor.as_mut().filter(|_| f.hook_save) {
            e.auto_apply = true;
        }
    }
    if let Some(e) = &mut f.editor {
        if let Some((path, preview)) = e.show(ui.ctx(), t) {
            f.photo = Photo::Set(path, preview);
        }
        if e.unused() {
            f.editor = None;
        }
    }
    if f.sent && !s.profile_busy {
        f.sent = false;
        if s.profile_saved == Some(Ok(())) {
            f.photo = Photo::Keep;
            f.editor = None;
        }
    }
    let (id, name) = shown;
    let current = v.profile_avatar().map(str::to_owned);
    let own = crate::avatar::lookup(&s.avatars, current.as_deref());
    let busy = s.profile_busy;
    let name_changed = can_name && f.name.trim() != name.as_deref().unwrap_or("") && !f.name.trim().is_empty();
    let profile_dirty = name_changed || !matches!(f.photo, Photo::Keep);
    let dirty = profile_dirty || status_changed;
    let edited = (can_name && f.name.trim() != name.as_deref().unwrap_or("")) || !matches!(f.photo, Photo::Keep) || status_changed;
    let (mut save, mut choose, mut retouch) = (false, false, false);
    ui.add_enabled_ui(!busy, |ui| {
        // Avatar and the name/id block share one axis: the block has a known height, so the row centres both.
        let block = crate::metrics::button() + 2. + ui.painter().layout_no_wrap(id.clone(), egui::FontId::proportional(12.), egui::Color32::WHITE).size().y;
        let main = |ui: &mut egui::Ui| {
            let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(64.), if can_photo { egui::Sense::click() } else { egui::Sense::hover() });
            let resp = crate::metrics::clickable(resp);
            let shown_name = name.as_deref().unwrap_or(&id);
            let picture = match &f.photo {
                Photo::Set(_, tex) => crate::avatar::Avatar::Ready(tex.clone()),
                Photo::Keep => own.clone(),
                Photo::Remove => crate::avatar::Avatar::Missing,
            };
            crate::avatar::paint(ui, rect.center(), 64., rgb(crate::AVATAR), &picture, &matrix_desktop::initials(shown_name), 24., rgb(t.on_accent));
            if can_photo {
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, matrix_desktop::i18n::t("Edit photo")));
                if resp.has_focus() || resp.hovered() {
                    ui.painter().circle_stroke(rect.center(), 32., egui::Stroke::new(2., rgb(t.accent)));
                }
                retouch |= resp.clicked();
            }
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), block), crate::dir::col(), |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                if can_name {
                    let field = ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(&mut f.name).hint_text(i18n::t("Name")).char_limit(matrix_engine::profile::MAX_NAME_CHARS));
                    save |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                } else {
                    ui.label(shown_name);
                }
                ui.label(RichText::new(&id).size(12.).color(rgb(t.secondary)));
            });
        };
        // `Sides` names its halves left and right: in RTL picture and name go to the right one.
        let sides = egui::containers::Sides::new().height(72.);
        if crate::dir::rtl() { sides.shrink_right().show(ui, |ui| *logout = sign_out_button(ui), main); } else { sides.shrink_left().show(ui, main, |ui| *logout = sign_out_button(ui)); }
        if status.is_some() {
            let label = ui.label(RichText::new(i18n::t("Status phrase")).size(crate::metrics::get().secondary).color(rgb(t.secondary)));
            let field = ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(&mut f.status)).labelled_by(label.id);
            if std::mem::take(&mut f.focus_status) {
                field.request_focus();
            }
            f.status.truncate(matrix_engine::presence::fit_status(&f.status));
            save |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        }
        if can_photo {
            gnome = gnome_buttons(ui, f).or(gnome);
        }
        if can_name || can_photo || status.is_some() {
            // On touch the stacked buttons keep one gap all the way down.
            if !crate::mobile::touch() {
                ui.add_space(4.);
            }
            let (c, sv) = profile_buttons(ui, f, can_photo, current.is_some(), busy, dirty, edited);
            (choose, save) = (choose | c, save | sv);
        }
    });
    if let Some(female) = gnome {
        ask_gnome(f, female, |n| Editor::from_gnome(&id, n, female, draft(profile), ui.ctx()));
    }
    if f.hook_save && !f.editing() && !f.editor.as_ref().is_some_and(Editor::busy) {
        f.hook_save = false;
        save = true;
    }
    if choose {
        crate::pick::start(ui.ctx(), i18n::t("Profile photo"), true);
    }
    if let Some(path) = crate::pick::done(i18n::t("Profile photo")) {
        f.pick(path, profile, ui.ctx());
    }
    if s.status_failed {
        ui.add(egui::Label::new(RichText::new(i18n::t("Failed")).color(ui.visuals().error_fg_color)).wrap());
    }
    // One line: the answer to the last «Salva».
    match (s.profile_saved, dirty) {
        (Some(Err(line)), _) => {
            ui.add(egui::Label::new(RichText::new(line).color(ui.visuals().error_fg_color)).wrap());
        }
        (Some(Ok(())), false) => {
            ui.label(RichText::new(i18n::t("Saved")).color(rgb(t.secondary)));
        }
        _ => {}
    }
    if save && save_offered(f, dirty) && !busy && !f.editing() {
        let avatar = match &f.photo {
            Photo::Keep => ProfileAvatar::Keep,
            Photo::Remove => ProfileAvatar::Remove,
            Photo::Set(path, _) => ProfileAvatar::Set(path.clone()),
        };
        s.profile_saved = None;
        if profile_dirty && v.save_profile(name_changed.then(|| f.name.trim().to_owned()), avatar) {
            s.profile_busy = true;
            f.sent = true;
        }
        if status_changed {
            s.set_status(f.status.clone());
            ui.ctx().request_repaint();
        }
    }
    // The picture in the circle is the one to retouch: the applied one, else the account's; with none, a file is asked for first.
    if retouch {
        if let Some(e) = &mut f.editor {
            e.open = true;
        } else if let Photo::Set(path, _) = &f.photo {
            f.pick(path.clone(), profile, ui.ctx());
        } else if let (Photo::Keep, Some(mxc)) = (&f.photo, &current) {
            f.editor = Some(Editor::from_server(s.avatar_original(mxc), draft(profile), ui.ctx()));
        } else {
            crate::pick::start(ui.ctx(), i18n::t("Profile photo"), true);
        }
    }
    true
}

/// What the user asked for: open a profile folder in a new window.
pub enum Launch {
    Open(PathBuf),
    Add,
    /// «Esci» on the account whose profile folder this is.
    SignOut(PathBuf),
}

/// What the running accounts (the ones not on screen) add to their row.
pub struct Running {
    pub dir: PathBuf,
    pub picture: crate::avatar::Avatar,
    pub unread: u64,
}

/// One account: round picture, name, id and server in grey, then «Attivo» or the unread badge and the «Passa a questo account» icon.
fn row(ui: &mut egui::Ui, name: &str, line: &str, picture: &crate::avatar::Avatar, active: bool, unread: u64, t: &DesignTokens) -> (bool, bool) {
    let (mut open, mut logout) = (false, false);
    let m = crate::metrics::get();
    crate::rows::lines_row(
        ui,
        |ui| {
            let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(32.), egui::Sense::hover());
            crate::avatar::paint(ui, r.center(), 32., rgb(crate::AVATAR), picture, &matrix_desktop::initials(name), 13., rgb(t.on_accent));
        },
        &[crate::rows::Line::new(name, m.body, rgb(t.text)), crate::rows::Line::new(line, m.secondary, rgb(t.secondary))],
        |ui| {
            logout = sign_out_button(ui);
            if active {
                ui.label(RichText::new(i18n::t("Active")).size(m.secondary).color(rgb(t.accent)));
            } else {
                // Accent, as the one action of the row that is not «Esci»; the slot is the standard button side (44 on touch).
                let label = i18n::t("Switch to this account");
                let (slot, _) = ui.allocate_exact_size(egui::Vec2::splat(crate::metrics::button()), egui::Sense::hover());
                open = crate::icons::button_at(ui, slot, ui.scope_id().with(label), crate::icons::Icon::UserSwitch, false, m.icon, label, Some(rgb(t.accent)), true, 1.).on_hover_text(label).clicked();
                if unread > 0 {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(24., 20.), egui::Sense::hover());
                    crate::list::badge(ui, r.center(), unread, t);
                }
            }
        },
    );
    (open, logout)
}

/// The icon-only «Esci» of a row or of the card.
fn sign_out_button(ui: &mut egui::Ui) -> bool {
    let label = i18n::t("Log out");
    crate::icons::button(ui, crate::icons::Icon::SignOut, false, label).on_hover_text(label).clicked()
}

/// The «Account» drawer, opened from «Impostazioni»; «‹» goes back there.
pub fn show(ctx: &egui::Context, rail: &mut crate::rail::State, dirs: &AppDirs, current: &std::path::Path, session: Option<&mut Session>, running: &[Running], form: &mut Form, email_row: bool, t: &DesignTokens) -> Option<Launch> {
    if std::mem::take(&mut rail.edit_status) {
        form.focus_status = true;
    }
    let mut out = None;
    let mut back = false;
    let (mut pw, mut reset, mut em) = (false, false, false);
    // One column: the password page slides over this one, which stays under it.
    let under = crate::layout::compact(ctx) && (rail.password || rail.email);
    let own = session.as_ref().map_or(crate::avatar::Avatar::Missing, |s| s.own_avatar());
    let closed = crate::rail::drawer_back(ctx, rail.panel, "accounts-drawer", i18n::t("Account"), rail.accounts || under, t, Some(&mut back), |ui, rect| {
        let size = crate::metrics::button() + 4.;
        let action = crate::dir::flip(rect, egui::Rect::from_center_size(egui::pos2(rect.right() - 30. - size, rect.top() - 28.), egui::Vec2::splat(size)));
        let label = matrix_desktop::i18n::t("Add account");
        if crate::icons::button_at(ui, action, egui::Id::new("add-account"), crate::icons::Icon::Plus, false, crate::metrics::get().icon, label, Some(rgb(t.accent)), true, 1.).on_hover_text(label).clicked() {
            out = Some(Launch::Add);
        }
        let catalog = AccountCatalog::load(dirs);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.;
                    let mut logout = false;
                    let carded = session.is_some_and(|s| {
                        let will = s.verification.as_ref().is_some_and(|v| v.profile().is_some());
                        if will {
                            crate::settings::section(ui, i18n::t("Active account"), t);
                        }
                        let shown = card(ui, s, form, current, &mut logout, t);
                        if shown {
                            pw |= crate::settings::nav_row(ui, i18n::t("Change password"), crate::icons::Icon::Key, t).clicked();
                            // Same account as before: the flow opens on the active session's verification.
                            reset = crate::settings::nav_row(ui, i18n::t("Reset identity"), crate::icons::Icon::ArrowCounterClockwise, t).clicked();
                            if email_row {
                                em = crate::settings::nav_row(ui, i18n::t("Email"), crate::icons::Icon::PaperPlaneRight, t).clicked();
                            }
                            // The addresses of the account this page shows (the active one), as the switches have always been.
                            if let Some(v) = s.verification.as_mut() {
                                let rows = v.email_push().rows.clone();
                                if let Some((address, on)) = crate::settings::email_notifications(ui, &rows, t) {
                                    v.set_email_push(address, on);
                                }
                            }
                        }
                        shown
                    });
                    if logout {
                        out = Some(Launch::SignOut(current.to_owned()));
                    }
                    if carded {
                        crate::settings::section(ui, i18n::t("Other accounts"), t);
                    }
                    for entry in catalog.accounts() {
                        let dir = catalog.data_dir(dirs, entry.id);
                        let active = dir.as_deref() == Some(current);
                        if active && carded {
                            continue;
                        }
                        // The id tells apart accounts with the same name; the server follows unless the id already says it.
                        let host = entry.homeserver.as_deref().map(|h| h.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/'));
                        let line = match (entry.user_id.as_deref(), host) {
                            (Some(id), Some(h)) if !id.ends_with(h) => format!("{id} · {h}"),
                            (Some(id), _) => id.to_owned(),
                            (None, h) => h.unwrap_or_default().to_owned(),
                        };
                        let other = running.iter().find(|r| Some(&r.dir) == dir.as_ref());
                        let picture = if active { &own } else { other.map_or(&crate::avatar::Avatar::Missing, |r| &r.picture) };
                        // A scope per row: the row's Sides child has no salt, so the buttons' ids would be the same in every row.
                        let (open, logout) = ui.push_id(entry.id, |ui| row(ui, &entry.label, &line, picture, active, other.map_or(0, |r| r.unread), t)).inner;
                        if let Some(dir) = dir {
                            if logout {
                                out = Some(Launch::SignOut(dir));
                            } else if open {
                                out = Some(Launch::Open(dir));
                            }
                        }
                    }
                    // Debug builds only (screenshots): three accounts with the same name.
                    #[cfg(debug_assertions)]
                    if matrix_desktop::hooks::var_os("GNOBBI_EGUI_FAKE_ACCOUNTS").is_some() {
                        for (id, unread) in [("@marco:example.com · example.com", 0), ("@marco:gnobbi.chat · gnobbi.chat", 3), ("@marco:matrix.org", 120)] {
                            row(ui, "Marco", id, &crate::avatar::Avatar::Missing, id.contains("example") && !carded, unread, t);
                        }
                    }
                });
            });
        });
    });
    // Closed (Settings, the drawer) or another account on screen, without «Salva»: the next opening shows the saved profile.
    // Not while a «Salva» is on its way: the worker has yet to read the draft file.
    if (!rail.accounts || (!form.profile.as_os_str().is_empty() && form.profile != current)) && !form.sent {
        form.discard();
    }
    rail.reset_identity |= reset;
    if pw {
        rail.set_password(true);
    }
    if em {
        rail.set_email(true);
    }
    if back {
        rail.set_settings(true);
    } else if closed {
        rail.accounts = false;
    }
    out
}

/// One row of the account switcher in the rail: small round picture, name, the account id in grey under it, a check on the shown one, the unread badge on the others.
pub fn switch_row(ui: &mut egui::Ui, name: &str, id: &str, picture: &crate::avatar::Avatar, shown: bool, unread: u64, t: &DesignTokens) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::new(264., 44.), egui::Sense::click());
    let resp = crate::metrics::clickable(resp);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{name} {id}")));
    let p = ui.painter();
    if resp.hovered() || resp.has_focus() {
        p.rect_filled(rect, 8., rgb(t.input));
    }
    // LTR maths; `flip`/`place` put each piece on its side.
    let (flip, place) = (|p: egui::Pos2| crate::dir::flip_pos(rect, p), |p: egui::Pos2, g: &egui::Galley| crate::dir::place(rect, p, g.size().x));
    let c = egui::Pos2::new(rect.left() + 8. + 12., rect.center().y);
    crate::avatar::paint(ui, flip(c), 24., rgb(crate::AVATAR), picture, &matrix_desktop::initials(name), 11., rgb(t.on_accent));
    let p = ui.painter();
    let x = c.x + 20.;
    let right = rect.right() - 12.;
    let (name_pos, id_pos) = if id.trim().is_empty() || id.trim() == name.trim() { (egui::Pos2::new(x, rect.center().y - 8.), None) } else { (egui::Pos2::new(x, rect.top() + 6.), Some(egui::Pos2::new(x, rect.top() + 24.))) };
    let g = crate::list::one_line(ui, name, 13., rgb(t.text), right - x - 32.);
    ui.painter().galley(place(name_pos, &g), g, rgb(t.text));
    if let Some(pos) = id_pos {
        let g = crate::list::one_line(ui, id, 11., rgb(t.secondary), right - x - 32.);
        ui.painter().galley(place(pos, &g), g, rgb(t.secondary));
    }
    if shown {
        crate::icons::paint(ui.painter(), flip(egui::Pos2::new(right - 8., rect.center().y)), crate::icons::Icon::Check, true, crate::metrics::get().icon - 2., rgb(t.accent));
    } else if unread > 0 {
        let count = if unread > 99 { "99+".to_owned() } else { unread.to_string() };
        let g = p.layout_no_wrap(count, egui::FontId::proportional(9.), rgb(t.on_accent));
        let badge = egui::Rect::from_center_size(flip(egui::Pos2::new(right - 7., rect.center().y)), egui::Vec2::new((g.size().x + 6.).max(14.), 14.));
        p.rect_filled(badge, 7., rgb(t.accent));
        p.galley(badge.center() - g.size() / 2., g, rgb(t.on_accent));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The account being signed out: asked, waiting for the server, or refused by it.
pub struct SignOut {
    pub dir: PathBuf,
    name: String,
    user_id: String,
    phase: Phase,
}

enum Phase {
    Ask,
    Waiting(matrix_engine::WorkerControl),
    /// The server did not take the logout (offline): remove here anyway, or keep the account.
    Failed,
}

/// What the user did in the window, or what the worker finished with.
pub enum SignOutStep {
    /// «Esci» pressed: end this account's worker with the server logout.
    Start,
    /// Gone from the server, or the user chose to remove it here anyway.
    Remove,
    /// «Annulla» after a failed logout: the stopped account must be started again.
    Restart,
    Close,
}

impl SignOut {
    /// `name` and `user_id` come from the catalog entry of `dir`.
    pub fn new(dir: PathBuf, name: &str, user_id: &str) -> Self {
        SignOut { dir, name: name.to_owned(), user_id: user_id.to_owned(), phase: Phase::Ask }
    }

    /// No worker could open the profile: keep the existing explicit local-removal confirmation.
    pub fn local_only(&mut self) {
        self.phase = Phase::Failed;
    }

    pub fn wait_for(&mut self, control: matrix_engine::WorkerControl) {
        self.phase = Phase::Waiting(control);
    }

    /// The confirmation window (small, name and id, destructive «Esci»); drawn every frame while it is open.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<SignOutStep> {
        if let Phase::Waiting(c) = &self.phase
            && c.is_done()
        {
            if c.revoked() {
                return Some(SignOutStep::Remove);
            }
            self.phase = Phase::Failed;
        }
        let mut step = None;
        let modal = egui::Modal::new(egui::Id::new("sign-out-account")).show(ctx, |ui| crate::dir::scope(ui, |ui| {
            ui.set_max_width(crate::dir::fit(ui, 320.));
            ui.heading(i18n::t("Log out"));
            ui.label(&self.name);
            ui.label(RichText::new(&self.user_id).size(12.).color(ui.visuals().weak_text_color()));
            let line = match &self.phase {
                Phase::Ask => i18n::t("Encryption keys on this device not backed up are lost."),
                Phase::Waiting(_) => "",
                Phase::Failed => i18n::t("The server did not answer. Remove it from this device anyway?"),
            };
            if !line.is_empty() {
                ui.label(line);
            }
            match &self.phase {
                Phase::Waiting(_) => {
                    ui.spinner();
                }
                phase => {
                    let failed = matches!(phase, Phase::Failed);
                    let go = i18n::t(if failed { "Remove from this device" } else { "Log out" });
                    let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), go, (true, true), false, crate::dialog::Tone::Danger);
                    if no {
                        step = Some(if failed { SignOutStep::Restart } else { SignOutStep::Close });
                    }
                    if yes.clicked() {
                        step = Some(if failed { SignOutStep::Remove } else { SignOutStep::Start });
                    }
                }
            }
        }));
        if step.is_none() && modal.should_close() && !matches!(self.phase, Phase::Waiting(_)) {
            step = Some(if matches!(self.phase, Phase::Failed) { SignOutStep::Restart } else { SignOutStep::Close });
        }
        step
    }
}

/// Deletes everything one account left on this device: vault items, profile folder (the `-video` sibling and the media cache too).
/// Blocking. Vault and file errors are ignored: nothing here may stop the removal of the others' data being untouched.
pub fn wipe(dir: &std::path::Path, cache: Option<PathBuf>) {
    crate::tiles::clear();
    wipe_with(dir, cache, |id, stores| {
        // iOS forget_secrets preserves legacy worker-ID items and deletes only these profile stores.
        let _ = matrix_engine::signin::forget_secrets(id, stores);
    });
}

/// Drops the directory servers the removed account had saved in `settings.json`; the others keep theirs.
pub fn forget_servers(dirs: &matrix_desktop::AppDirs, id: matrix_domain::AccountId) {
    let mut saved = matrix_desktop::directory_servers::SavedServers::load(dirs);
    saved.remove_account(id.as_u64());
    let _ = saved.save(dirs);
}

fn wipe_with(dir: &std::path::Path, cache: Option<PathBuf>, mut forget: impl FnMut(matrix_domain::AccountId, &[PathBuf])) {
    // The store folders are `account-<n>`; their vault items are keyed by that path and number.
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(n) = name.strip_prefix("account-").and_then(|n| n.parse::<u64>().ok()) {
            forget(matrix_domain::AccountId::new(n), &[entry.path()]);
        }
    }
    let mut video = dir.file_name().unwrap_or_default().to_owned();
    video.push("-video");
    for d in [Some(dir.to_owned()), Some(dir.with_file_name(video)), cache].into_iter().flatten() {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui;

    #[test]
    fn each_gender_counts_its_gnomes_on_its_own() {
        let mut f = super::Form::default();
        assert_eq!((f.next_gnome(false), f.next_gnome(false), f.next_gnome(false)), (0, 1, 2));
        // The female gnome with counter 0 is still the account's own, whatever was asked of the male ones.
        assert_eq!(f.next_gnome(true), 0);
        assert_eq!(f.next_gnome(false), 3);
        assert_eq!(f.next_gnome(true), 1);
    }

    /// One frame of the two gnome buttons in a wide window: (pressed gender, enabled [male, female], x-span of each button, x-span of every spinner).
    type Seen = (Option<bool>, [bool; 2], Vec<(f32, f32)>, Vec<(f32, f32)>);

    fn frame(ctx: &egui::Context, f: &super::Form, events: Vec<egui::Event>) -> Seen {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600., 100.))), events, ..Default::default() };
        let mut asked = None;
        let mut out = ctx.run_ui(raw, |ui| asked = super::gnome_buttons(ui, f));
        out.textures_delta.clear();
        let nodes: Vec<_> = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).map(|(_, n)| n).collect();
        let span = |label: &str| nodes.iter().find(|n| n.label() == Some(label)).map(|n| (n.is_disabled(), n.bounds().map(|b| (b.x0 as f32, b.x1 as f32)).unwrap())).unwrap_or_else(|| panic!("no button «{label}»"));
        let (male, female) = (span("Generate gnome"), span("Generate female gnome"));
        let spinners = out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Path(_) => Some(s.shape.visual_bounding_rect()), _ => None }).map(|r| (r.min.x, r.max.x)).collect();
        (asked, [!male.0, !female.0], vec![male.1, female.1], spinners)
    }

    fn click(ctx: &egui::Context, f: &super::Form, label_x: f32) -> Option<bool> {
        let pos = egui::pos2(label_x, 10.);
        let btn = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(ctx, f, vec![egui::Event::PointerMoved(pos)]);
        frame(ctx, f, vec![btn(true)]);
        frame(ctx, f, vec![btn(false)]).0
    }

    #[test]
    fn each_gnome_button_asks_its_own_gender_and_counter() {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let mut f = super::Form::default();
        frame(&ctx, &f, vec![]);
        let (_, enabled, spans, spinners) = frame(&ctx, &f, vec![]);
        assert!(enabled == [true, true] && spinners.is_empty() && spans[0].1 <= spans[1].0, "idle: both on, no spinner, male first: {enabled:?} {spans:?} {spinners:?}");
        let mid = |s: (f32, f32)| (s.0 + s.1) / 2.;
        // Each button reports its own gender (swapped array order fails here).
        assert_eq!(click(&ctx, &f, mid(spans[0])), Some(false));
        assert_eq!(click(&ctx, &f, mid(spans[1])), Some(true));
        // The request takes that gender's counter: male 0, male 1, then the female one is still at 0.
        let dir = std::env::temp_dir().join(format!("gnobbi-gnome-buttons-{}", std::process::id()));
        let mut seen = Vec::new();
        for female in [false, false, true] {
            super::ask_gnome(&mut f, female, |n| { seen.push((female, n)); crate::avatar_editor::Editor::from_file(dir.join("none.png"), dir.join("draft.png"), &ctx) });
        }
        assert_eq!(seen, [(false, 0), (false, 1), (true, 0)]);
    }

    #[test]
    fn busy_gnome_keeps_layout_stable_without_spinner_and_rejects_clicks() {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let dir = std::env::temp_dir().join(format!("gnobbi-gnome-busy-{}", std::process::id()));
        let idle = super::Form::default();
        frame(&ctx, &idle, vec![]);
        let (_, _, idle_spans, _) = frame(&ctx, &idle, vec![]);
        for female in [false, true] {
            let mut f = super::Form::default();
            super::ask_gnome(&mut f, female, |_| crate::avatar_editor::Editor::from_file(dir.join("none.png"), dir.join("draft.png"), &ctx));
            assert!(f.editor.as_ref().is_some_and(crate::avatar_editor::Editor::busy));
            frame(&ctx, &f, vec![]);
            let (asked, enabled, spans, spinners) = frame(&ctx, &f, vec![]);
            assert_eq!((asked, enabled), (None, [false, false]), "both buttons off while busy (female={female})");
            assert!(spinners.is_empty(), "no spinner while busy (female={female}): {spinners:?}");
            assert_eq!(spans, idle_spans, "button positions stay fixed (female={female})");
            let (m, w) = (spans[0], spans[1]);
            // A click on the off buttons asks nothing.
            assert_eq!(click(&ctx, &f, (m.0 + m.1) / 2.), None);
            assert_eq!(click(&ctx, &f, (w.0 + w.1) / 2.), None);
        }
    }

    /// A card edited and not saved: a chosen-then-removed photo, a typed name, a counted gnome, and the draft file on disk.
    fn edited(tag: &str) -> (super::Form, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("gnobbi-restore-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(super::draft(&dir), b"png").unwrap();
        let mut f = super::Form { profile: dir.clone(), photo: super::Photo::Remove, name: "typed".into(), seeded: Some(("@a:b".into(), Some("saved".into()))), ..Default::default() };
        f.next_gnome(true);
        (f, dir)
    }

    fn saved_state(f: &super::Form) -> bool {
        matches!(f.photo, super::Photo::Keep) && f.editor.is_none() && f.name.is_empty() && f.seeded.is_none() && f.gnomes == [0, 0]
    }

    #[test]
    fn restore_returns_the_card_to_the_saved_state_and_deletes_the_draft() {
        let (mut f, dir) = edited("restore");
        assert!(!saved_state(&f));
        f.discard();
        assert!(saved_state(&f), "the next frame refills the name from the server's profile");
        assert!(!super::draft(&dir).exists());
        assert_eq!(f.profile, dir, "the folder is kept for the next draft");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One frame of «Salva» / «Ripristina»: (save pressed, enabled [save, restore], x of each).
    fn buttons(ctx: &egui::Context, f: &mut super::Form, dirty: bool, edited: bool, events: Vec<egui::Event>) -> (bool, [bool; 2], [f32; 2]) {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600., 100.))), events, ..Default::default() };
        let mut save = false;
        let mut out = ctx.run_ui(raw, |ui| { ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| save = super::save_buttons(ui, f, dirty, edited)); });
        out.textures_delta.clear();
        let nodes: Vec<_> = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).map(|(_, n)| n).collect();
        let node = |label: &str| nodes.iter().find(|n| n.label() == Some(label)).map(|n| (!n.is_disabled(), n.bounds().map_or(0., |b| (b.x0 + b.x1) as f32 / 2.))).unwrap_or_else(|| panic!("no button «{label}»"));
        let (s, r) = (node("Save"), node("Restore"));
        (save, [s.0, r.0], [s.1, r.1])
    }

    /// A real click (move, press, release) at `x`; returns the last frame.
    fn press(ctx: &egui::Context, f: &mut super::Form, dirty: bool, edited: bool, x: f32) -> (bool, [bool; 2], [f32; 2]) {
        let pos = egui::pos2(x, 10.);
        let btn = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        buttons(ctx, f, dirty, edited, vec![egui::Event::PointerMoved(pos)]);
        buttons(ctx, f, dirty, edited, vec![btn(true)]);
        buttons(ctx, f, dirty, edited, vec![btn(false)])
    }

    #[test]
    fn restore_button_follows_unsaved_edits_and_drops_them_on_click() {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let (mut f, dir) = edited("button");
        let mut enabled = |f: &mut super::Form, dirty, edited| { buttons(&ctx, f, dirty, edited, vec![]); buttons(&ctx, f, dirty, edited, vec![]) };
        let (_, _, xs) = enabled(&mut f, true, true);
        assert_eq!(enabled(&mut f, false, false).1, [false, false], "nothing edited: both off");
        assert_eq!(enabled(&mut f, true, true).1, [true, true], "an edit: both on");
        // The name emptied: nothing to save, but the field differs from the saved name.
        assert_eq!(enabled(&mut f, false, true).1, [false, true], "emptied name: only «Ripristina»");
        // Off «Ripristina» ignores the click.
        press(&ctx, &mut f, false, false, xs[1]);
        assert!(!saved_state(&f) && super::draft(&dir).exists());
        // «Salva» reports itself and keeps the edits.
        assert!(press(&ctx, &mut f, true, true, xs[0]).0);
        assert!(!saved_state(&f));
        // «Ripristina» drops the edits and the draft file, and does not save.
        assert!(!press(&ctx, &mut f, false, true, xs[1]).0);
        assert!(saved_state(&f) && !super::draft(&dir).exists());
        // A gnome being drawn: both off.
        let mut busy = super::Form { editor: Some(crate::avatar_editor::Editor::from_file(std::env::temp_dir().join("none.png"), std::env::temp_dir().join("d.png"), &ctx)), ..Default::default() };
        assert_eq!(enabled(&mut busy, true, true).1, [false, false]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One frame of the account drawer with no session, `current` being the folder on screen.
    fn drawer(ctx: &egui::Context, open: bool, current: &std::path::Path, f: &mut super::Form) {
        let dirs = matrix_desktop::AppDirs { config: "/nonexistent".into(), data: "/nonexistent".into(), cache: "/nonexistent".into() };
        let t = matrix_desktop::Theme::Dark.tokens_with(matrix_desktop::Accent::Blue);
        let mut rail = crate::rail::State { accounts: open, ..Default::default() };
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600., 600.))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |_| { super::show(ctx, &mut rail, &dirs, current, None, &[], f, true, &t); });
        out.textures_delta.clear();
    }

    #[test]
    fn closing_the_drawer_without_saving_drops_the_draft_and_reopening_shows_the_saved_card() {
        let ctx = crate::icons::test_context();
        let (mut f, dir) = edited("close");
        assert!(!saved_state(&f));
        drawer(&ctx, false, &dir, &mut f);
        assert!(saved_state(&f) && !super::draft(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_account_drops_the_draft_even_with_the_drawer_open() {
        let ctx = crate::icons::test_context();
        let (mut f, dir) = edited("switch");
        let other = std::env::temp_dir().join(format!("gnobbi-restore-switch-other-{}", std::process::id()));
        drawer(&ctx, true, &dir, &mut f);
        assert!(!saved_state(&f) && super::draft(&dir).exists(), "same account: the draft stays");
        drawer(&ctx, true, &other, &mut f);
        assert!(saved_state(&f) && !super::draft(&dir).exists(), "the old account's draft is gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_card_moving_to_another_account_drops_what_was_edited_on_the_old_one() {
        let (mut f, dir) = edited("follow");
        let other = std::env::temp_dir().join(format!("gnobbi-restore-follow-other-{}", std::process::id()));
        f.follow(&dir);
        assert!(!saved_state(&f) && super::draft(&dir).exists(), "same account: kept");
        f.follow(&other);
        assert!(saved_state(&f) && !super::draft(&dir).exists() && f.profile == other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_while_a_save_is_on_its_way_keeps_the_draft_the_worker_reads() {
        let ctx = crate::icons::test_context();
        let (mut f, dir) = edited("sent");
        f.sent = true;
        drawer(&ctx, false, &dir, &mut f);
        assert!(super::draft(&dir).exists() && !saved_state(&f));
        f.sent = false;
        drawer(&ctx, false, &dir, &mut f);
        assert!(!super::draft(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_waits_while_a_picture_is_on_its_way() {
        let ctx = crate::icons::test_context();
        let dir = std::env::temp_dir().join(format!("gnobbi-save-busy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut f = super::Form::default();
        assert!(super::save_offered(&f, true) && !super::save_offered(&f, false));
        // A picture on its way (here a file being read, as for a downloading gnome) keeps «Salva» off; `busy` holds until the editor is shown.
        f.editor = Some(crate::avatar_editor::Editor::from_file(dir.join("photo.png"), dir.join("draft.png"), &ctx));
        assert!(f.editor.as_ref().is_some_and(crate::avatar_editor::Editor::busy));
        assert!(!super::save_offered(&f, true), "«Salva» stays off while the editor is busy");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real clicks all over the rows of the drawer, on a phone and on a desktop: the switch icon hands out the other account and
    /// leaves the drawer as it was (the shell then keeps it so); on touch the icon takes at least 44 pt each way.
    /// «Notifiche via email» is in the Account page, once, for the addresses of the active account (and under «Active account»).
    #[test]
    fn account_page_has_the_email_switches_once() {
        use matrix_desktop::DeviceVerification;
        use matrix_domain::AccountId;
        use matrix_engine::verification::VerificationEvent;
        let base = std::env::temp_dir().join(format!("gnobbi-account-email-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: base.join("c"), data: base.join("d"), cache: base.join("k") };
        let mut session = crate::session::Session::start(&dirs, base.join("root"), None).expect("session");
        let mut v = DeviceVerification::new(AccountId::new(1));
        v.apply(VerificationEvent::Profile { account_id: AccountId::new(1), user_id: "@a:x".into(), display_name: Some("A".into()), device_id: None, avatar: None });
        v.apply(VerificationEvent::EmailPush { account_id: AccountId::new(1), view: matrix_engine::email_push::EmailPushView { rows: ["a@x.it", "b@x.it", "c@x.it"].map(|a| (a.to_owned(), false)).into() } });
        session.verification = Some(v);
        let heading = matrix_desktop::i18n::t("Notifications via email");
        for width in [436., 1280.] {
            let ctx = crate::icons::test_context();
            let mut rail = crate::rail::State { accounts: true, panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 1200.))), ..Default::default() };
            let mut form = super::Form::default();
            let mut seen = vec![];
            for _ in 0..40 {
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.))), ..Default::default() }, |ui| {
                    crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
                    super::show(ui.ctx(), &mut rail, &dirs, std::path::Path::new("/x"), Some(&mut session), &[], &mut form, true, &matrix_desktop::DARK);
                });
                out.textures_delta.clear();
                seen = out.shapes.iter().flat_map(|c| match &c.shape { egui::Shape::Text(t) => vec![t.galley.text().to_owned()], egui::Shape::Vec(v) => v.iter().filter_map(|s| if let egui::Shape::Text(t) = s { Some(t.galley.text().to_owned()) } else { None }).collect(), _ => vec![] }).collect();
            }
            assert_eq!(seen.iter().filter(|s| s.contains(heading)).count(), 1, "{width}: {seen:?}");
            for a in ["a@x.it", "b@x.it", "c@x.it"] {
                assert!(seen.iter().any(|s| s == a), "{width}: {a} in {seen:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The phrase field: only on a server with presence and once read; an unchanged field sends nothing, so a phrase set
    /// elsewhere is never overwritten with empty; an edit is kept over a remote change and «Salva» sends it, empty to remove.
    #[test]
    fn account_page_sets_and_removes_the_status_phrase() {
        use matrix_desktop::DeviceVerification;
        use matrix_domain::AccountId;
        use matrix_engine::verification::VerificationEvent;
        let base = std::env::temp_dir().join(format!("gnobbi-account-status-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: base.join("c"), data: base.join("d"), cache: base.join("k") };
        let mut session = crate::session::Session::start(&dirs, base.join("root"), None).expect("session");
        let mut v = DeviceVerification::new(AccountId::new(1));
        v.apply(VerificationEvent::Profile { account_id: AccountId::new(1), user_id: "@a:x".into(), display_name: Some("A".into()), device_id: None, avatar: None });
        session.verification = Some(v);
        session.user = "@a:x".into();
        session.watching = true;
        let ctx = crate::icons::test_context();
        let mut rail = crate::rail::State { accounts: true, panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 1200.))), ..Default::default() };
        let mut form = super::Form::default();
        let mut draw = |session: &mut crate::session::Session, form: &mut super::Form| {
            let mut painted = String::new();
            for _ in 0..3 {
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 1200.))), ..Default::default() }, |ui| {
                    super::show(ui.ctx(), &mut rail, &dirs, std::path::Path::new("/x"), Some(session), &[], form, false, &matrix_desktop::DARK);
                });
                out.textures_delta.clear();
                painted = out.shapes.iter().filter_map(|c| match &c.shape { egui::Shape::Text(t) => Some(t.galley.text().to_owned()), _ => None }).collect::<Vec<_>>().join("|");
            }
            painted
        };
        let save = |form: &mut super::Form| (form.hooked, form.hook_save) = (true, true);
        let hint = matrix_desktop::i18n::t("Status phrase");
        assert!(!draw(&mut session, &mut form).contains(hint), "server without presence");
        session.presence_supported = true;
        assert!(!draw(&mut session, &mut form).contains(hint), "not read yet");
        save(&mut form);
        draw(&mut session, &mut form);
        assert!(session.sent_statuses().is_empty());
        session.own_status = Some(None);
        assert!(draw(&mut session, &mut form).contains(hint));
        session.own_status = Some(Some("in ferie".into()));
        let painted = draw(&mut session, &mut form);
        assert!(painted.contains("in ferie"), "set on another device");
        assert!(painted.contains(hint), "the label stays over a filled field");
        save(&mut form);
        draw(&mut session, &mut form);
        assert!(session.sent_statuses().is_empty(), "unchanged");
        form.status = "ciao".into();
        session.own_status = Some(Some("altro".into()));
        draw(&mut session, &mut form);
        assert_eq!(form.status, "ciao", "an edit survives a remote change");
        save(&mut form);
        draw(&mut session, &mut form);
        assert_eq!(session.sent_statuses(), ["ciao"]);
        form.status.clear();
        save(&mut form);
        draw(&mut session, &mut form);
        assert_eq!(session.sent_statuses(), ["ciao", ""]);
        form.status = "a".repeat(500);
        draw(&mut session, &mut form);
        assert_eq!(form.status.len(), matrix_engine::presence::STATUS_MAX);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// «Reimposta identità» is a row of Account → Active account (not of the settings list); a tap asks for the same confirmation as before.
    #[test]
    fn account_page_has_reset_identity_row_that_opens_the_confirmation() {
        use eframe::egui::{Event, Modifiers, PointerButton};
        use matrix_desktop::DeviceVerification;
        use matrix_domain::AccountId;
        use matrix_engine::verification::VerificationEvent;
        let base = std::env::temp_dir().join(format!("gnobbi-account-reset-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: base.join("c"), data: base.join("d"), cache: base.join("k") };
        let mut session = crate::session::Session::start(&dirs, base.join("root"), None).expect("session");
        let mut v = DeviceVerification::new(AccountId::new(1));
        v.apply(VerificationEvent::Profile { account_id: AccountId::new(1), user_id: "@a:x".into(), display_name: Some("A".into()), device_id: None, avatar: None });
        session.verification = Some(v);
        let label = matrix_desktop::i18n::t("Reset identity");
        for width in [436., 1280.] {
            let ctx = crate::icons::test_context();
            let mut rail = crate::rail::State { accounts: true, panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 1200.))), ..Default::default() };
            let mut form = super::Form::default();
            let mut at = None;
            for frame in 0..44 {
                let mut events = vec![];
                if let (Some(p), 40..) = (at, frame) {
                    events.push(Event::PointerMoved(p));
                    events.push(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: frame == 40, modifiers: Modifiers::NONE });
                }
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.))), events, ..Default::default() }, |ui| {
                    crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
                    super::show(ui.ctx(), &mut rail, &dirs, std::path::Path::new("/x"), Some(&mut session), &[], &mut form, true, &matrix_desktop::DARK);
                });
                out.textures_delta.clear();
                if frame == 39 {
                    let found: Vec<egui::Pos2> = out.shapes.iter().filter_map(|c| match &c.shape { egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos + egui::vec2(8., 4.)), _ => None }).collect();
                    assert_eq!(found.len(), 1, "{width}: one «Reset identity» row in Account");
                    at = found.first().copied();
                    assert!(!rail.reset_identity);
                }
            }
            assert!(rail.reset_identity, "{width}: the tap asks the shell to open the flow");
            // The shell does exactly this with the flag: the first screen is the confirmation.
            let v = session.verification.as_mut().unwrap();
            v.open_identity_reset();
            assert!(matches!(v.identity, Some(matrix_desktop::identity_reset::Step::Confirm)));
            v.cancel_identity_reset();
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// «Email» is a row of Account → Active account, present only when the email feature is (`email_row`); a tap opens the email page and «‹» there returns to Account.
    #[test]
    fn account_page_has_the_email_row_that_opens_the_email_page() {
        use eframe::egui::{Event, Modifiers, PointerButton};
        use matrix_desktop::DeviceVerification;
        use matrix_domain::AccountId;
        use matrix_engine::verification::VerificationEvent;
        let base = std::env::temp_dir().join(format!("gnobbi-account-email-row-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: base.join("c"), data: base.join("d"), cache: base.join("k") };
        let mut session = crate::session::Session::start(&dirs, base.join("root"), None).expect("session");
        let mut v = DeviceVerification::new(AccountId::new(1));
        v.apply(VerificationEvent::Profile { account_id: AccountId::new(1), user_id: "@a:x".into(), display_name: Some("A".into()), device_id: None, avatar: None });
        session.verification = Some(v);
        let label = matrix_desktop::i18n::t("Email");
        for width in [436., 1280.] {
            for email_row in [false, true] {
                let ctx = crate::icons::test_context();
                let mut rail = crate::rail::State { accounts: true, panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 1200.))), ..Default::default() };
                let mut form = super::Form::default();
                let mut at = None;
                for frame in 0..44 {
                    let mut events = vec![];
                    if let (Some(p), 40..) = (at, frame) {
                        events.push(Event::PointerMoved(p));
                        events.push(Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: frame == 40, modifiers: Modifiers::NONE });
                    }
                    let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.))), events, ..Default::default() }, |ui| {
                        crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
                        super::show(ui.ctx(), &mut rail, &dirs, std::path::Path::new("/x"), Some(&mut session), &[], &mut form, email_row, &matrix_desktop::DARK);
                    });
                    out.textures_delta.clear();
                    if frame == 39 {
                        let found: Vec<egui::Pos2> = out.shapes.iter().filter_map(|c| match &c.shape { egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos + egui::vec2(8., 4.)), _ => None }).collect();
                        assert_eq!(found.len(), usize::from(email_row), "{width} email_row={email_row}: «Email» once in Account, or not at all");
                        at = found.first().copied();
                    }
                }
                assert_eq!(rail.email, email_row, "{width} email_row={email_row}: the tap opens the email page");
                assert!(!email_row || !rail.accounts, "the email page replaces the account drawer");
                // «‹» of the email page (the shell calls this) lands on Account, not on the settings.
                rail.set_accounts(true);
                assert!(rail.accounts && !rail.email && !rail.settings);
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn switch_icon_hands_out_the_account_and_leaves_the_drawer_open() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let base = std::env::temp_dir().join(format!("gnobbi-switch-icon-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: base.join("c"), data: base.join("d"), cache: base.join("k") };
        for d in [&dirs.config, &dirs.data, &dirs.cache] {
            std::fs::create_dir_all(d).unwrap();
        }
        let mut catalog = matrix_desktop::AccountCatalog::load(&dirs);
        let ids = [catalog.add("@a:example.org", "https://example.org", "A"), catalog.add("@b:example.org", "https://example.org", "B"), catalog.add("@c:example.org", "https://example.org", "C")];
        catalog.save(&dirs).unwrap();
        let [a, b, c] = ids.map(|id| catalog.data_dir(&dirs, id).unwrap());
        for (width, touch) in [(436., true), (1280., false)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let ctx = crate::icons::test_context();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.));
            let mut rail = crate::rail::State { accounts: true, panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 800.))), ..Default::default() };
            let mut form = super::Form::default();
            let mut frame = |rail: &mut crate::rail::State, events: Vec<Event>| {
                let mut launch = None;
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                    crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
                    launch = super::show(ui.ctx(), rail, &dirs, &a, None, &[], &mut form, true, &matrix_desktop::DARK);
                });
                out.textures_delta.clear(); // egui panics if a pass drops with textures unfreed
                launch
            };
            for _ in 0..40 {
                frame(&mut rail, vec![]); // the drawer slides out
            }
            let mut click = |pos: egui::Pos2| {
                frame(&mut rail, vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }]);
                let launch = frame(&mut rail, vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }]);
                assert!(!matches!(launch, Some(super::Launch::Open(_))) || (rail.accounts && !rail.settings), "the drawer stays as it was after the switch is asked");
                launch
            };
            // Below the title bar (56 pt) and inside the drawer (on a desktop it ends 380 pt after the rail): the rows only, so no click here closes the drawer by itself.
            let grid: Vec<_> = (64..300).step_by(6).flat_map(|y| (0..width.min(450.) as i32).step_by(6).map(move |x| egui::pos2(x as f32, y as f32))).collect();
            // Every row answers for itself: «Passa a questo account» for B and C (not A, the active one), «Esci» for all three.
            let (mut opened, mut signed_out, mut hit) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new(), None);
            for p in &grid {
                match click(*p) {
                    Some(super::Launch::Open(d)) => {
                        hit = hit.or((d == b).then_some(*p));
                        opened.insert(d);
                    }
                    Some(super::Launch::SignOut(d)) => {
                        signed_out.insert(d);
                    }
                    _ => {}
                }
            }
            assert_eq!(opened, [b.clone(), c.clone()].into(), "{width}: the switch icon must reach each of the other accounts");
            assert_eq!(signed_out, [a.clone(), b.clone(), c.clone()].into(), "{width}: «Esci» must reach each row");
            let hit = hit.unwrap();
            // The target, point by point from that hit.
            let mut reach = |d: egui::Vec2| (1..80).take_while(|k| matches!(click(hit + d * *k as f32), Some(super::Launch::Open(ref x)) if *x == b)).count() as f32;
            let (wide, tall) = (reach(egui::vec2(-1., 0.)) + reach(egui::vec2(1., 0.)) + 1., reach(egui::vec2(0., -1.)) + reach(egui::vec2(0., 1.)) + 1.);
            eprintln!("switch icon target at {width}: {wide}x{tall}");
            assert!(!touch || (wide >= 44. && tall >= 44.), "touch target {wide}x{tall}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn wipe_only_forgets_stores_under_the_selected_catalog_profile() {
        let base = std::env::temp_dir().join(format!("gnobbi-wipe-stores-{}", std::process::id()));
        let (a, b) = (base.join("accounts/2"), base.join("accounts/3"));
        for path in [a.join("account-1"), b.join("account-1"), a.join("unrelated")] {
            std::fs::create_dir_all(path).unwrap();
        }
        let mut forgotten = Vec::new();
        super::wipe_with(&a, None, |id, paths| forgotten.push((id.as_u64(), paths.to_vec())));
        assert_eq!(forgotten, vec![(1, vec![a.join("account-1")])]);
        assert!(b.join("account-1").is_dir());
        assert!(!a.exists());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn removing_an_account_drops_its_saved_servers_from_settings() {
        use matrix_desktop::directory_servers::SavedServers;
        let base = std::env::temp_dir().join(format!("gnobbi-forget-servers-{}", std::process::id()));
        let dirs = matrix_desktop::AppDirs { config: base.join("c"), data: base.join("d"), cache: base.join("k") };
        std::fs::create_dir_all(&dirs.config).unwrap();
        let mut saved = SavedServers::default();
        saved.add(1, "one.example");
        saved.add(2, "two.example");
        saved.save(&dirs).unwrap();
        super::forget_servers(&dirs, matrix_domain::AccountId::new(1));
        let saved = SavedServers::load(&dirs);
        assert!(saved.for_account(1).is_empty());
        assert_eq!(saved.for_account(2), ["two.example"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn wipe_removes_the_profile_its_video_folder_and_cache_only() {
        let base = std::env::temp_dir().join(format!("gnobbi-wipe-{}", std::process::id()));
        let (a, b, cache) = (base.join("accounts/1"), base.join("accounts/2"), base.join("cache1"));
        for d in [&a, &b, &cache, &base.join("accounts/1-video")] {
            std::fs::create_dir_all(d).unwrap();
        }
        super::wipe(&a, Some(cache.clone()));
        assert!(!a.exists() && !cache.exists() && !base.join("accounts/1-video").exists());
        assert!(b.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn card_buttons_neither_overlap_nor_leave_the_row_in_any_catalog() {
        use matrix_desktop::i18n::Preference;
        // The language is process-wide and the other tests read English: the catalogs are walked in a child process.
        const ME: &str = "accounts::tests::card_buttons_neither_overlap_nor_leave_the_row_in_any_catalog";
        if std::env::var_os("GNOBBI_BUTTONS_CHILD").is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap()).args([ME, "--exact", "--test-threads=1"]).env("GNOBBI_BUTTONS_CHILD", "1").output().unwrap();
            assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            return;
        }
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        // The phone layout, where the buttons fill the row.
        crate::mobile::FORCE_TOUCH.set(true);
        for pref in Preference::choices().into_iter().filter(|p| *p != Preference::Auto) {
            matrix_desktop::i18n::apply(pref, Some(&ctx));
            // Desktop drawer, iPhone 393, phone 436; «it» also at 291.
            for w in [340., 353., 396., 251.].into_iter().filter(|w| *w != 251. || pref == Preference::Fixed("it")) {
                let mut f = super::Form::default();
                let raw = |w| egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, 300.))), ..Default::default() };
                let mut nodes = Vec::new();
                // The row was wider for a while, and «Rimuovi foto» arrives with the profile: no button may keep the old width.
                for (step, width) in [w + 40., w + 40., w, w, w].into_iter().enumerate() {
                    let mut out = ctx.run_ui(raw(width), |ui| { super::profile_buttons(ui, &mut f, true, step >= 2, false, true, true); });
                    out.textures_delta.clear();
                    nodes = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).map(|(_, n)| n).collect();
                }
                let rects: Vec<_> = nodes.iter().filter(|n| n.role() == egui::accesskit::Role::Button).filter_map(|n| n.bounds().map(|b| (n.label().unwrap_or("").to_owned(), b))).collect();
                assert_eq!(rects.len(), 4, "{pref:?} {w}: choose, remove, save, restore: {rects:?}");
                for (i, (name, b)) in rects.iter().enumerate() {
                    assert!(b.x0 >= -0.5 && b.x1 <= w as f64 + 0.5, "{pref:?} at {w}: «{name}» leaves the row: {b:?}");
                    for (other, c) in &rects[i + 1..] {
                        assert!(b.x1 <= c.x0 + 0.5 || c.x1 <= b.x0 + 0.5 || b.y1 <= c.y0 + 0.5 || c.y1 <= b.y0 + 0.5, "{pref:?} at {w}: «{name}» {b:?} overlaps «{other}» {c:?}");
                    }
                }
            }
        }
    }
}
