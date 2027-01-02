//! «Profile» drawer: the card of the account on screen (name and picture, editable where the server allows),
//! and the rows of the other accounts of the catalog, which «Settings» lists.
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
    /// As of the last frame of the card: something «Salva» can write, anything edited at all, a save in progress.
    dirty: bool,
    unsaved: bool,
    busy: bool,
    /// «Salva» was pressed in the title bar: the card writes on its next frame.
    save_asked: bool,
    /// The phrase sent and not yet read back, so it does not count as a change meanwhile.
    status_sent: Option<Option<String>>,
    /// Where the user was going with unsaved edits: the question is on screen.
    leaving: Option<Leave>,
    /// Test hook state (see `card`).
    hooked: bool,
    hook_save: bool,
    /// The profile folder of the card on screen: where the draft picture lives, so a discard can delete it.
    profile: PathBuf,
}

/// A way out of «Profile».
enum Leave {
    Page(crate::rail::Place),
    Account(PathBuf),
}

impl Form {
    /// Another account was asked to come on screen while «Profile» is `open`: true when unsaved edits must be asked about first.
    pub fn hold_switch(&mut self, to: &std::path::Path, open: bool) -> bool {
        let held = open && self.unsaved && !self.sent && to != self.profile;
        if held {
            self.leaving = Some(Leave::Account(to.to_owned()));
        }
        held
    }

    #[cfg(test)]
    pub fn pretend_unsaved(&mut self) {
        self.unsaved = true;
    }

    /// «Profile» of `current` was left, by whatever way, with unsaved edits: it comes back and asks.
    fn hold(&mut self, rail: &mut crate::rail::State, current: &std::path::Path) {
        if !rail.accounts && self.unsaved && !self.sent && self.profile == current {
            self.leaving = Some(Leave::Page(rail.place()));
            rail.set_accounts(true);
        }
    }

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
        self.status_sent = None;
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

    /// The retouch window or the discard question is on screen (Esc belongs to it).
    pub fn editing(&self) -> bool {
        self.leaving.is_some() || self.editor.as_ref().is_some_and(|e| e.open)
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

/// The photo row («Scegli foto…», «Rimuovi foto»); returns whether «choose» was pressed.
fn photo_buttons(ui: &mut egui::Ui, f: &mut Form, on_server: bool) -> bool {
    let has_photo = match f.photo {
        Photo::Keep => on_server,
        Photo::Set(..) => true,
        Photo::Remove => false,
    };
    let labels = [i18n::t("Choose photo…"), i18n::t("Remove photo")];
    let pressed = button_row(ui, "photo-buttons", &labels[..if has_photo { 2 } else { 1 }]);
    if pressed == Some(1) {
        // Nothing to remove on the server: dropping the choice is enough.
        f.photo = if on_server { Photo::Remove } else { Photo::Keep };
        f.editor = None;
    }
    pressed == Some(0)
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
fn card(ui: &mut egui::Ui, s: &mut Session, f: &mut Form, profile: &std::path::Path, t: &DesignTokens) -> bool {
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
    if s.status_failed {
        f.status_sent = None;
    }
    let cleaned = matrix_engine::presence::clean_status(&f.status);
    let status_changed = status.as_ref().is_some_and(|server| cleaned != *server) && f.status_sent.as_ref() != Some(&cleaned);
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
    (f.dirty, f.unsaved, f.busy) = (dirty, edited, busy);
    let (mut save, mut choose, mut retouch) = (std::mem::take(&mut f.save_asked), false, false);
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
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 72.), crate::dir::row(egui::Align::Center), main);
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
        if can_photo {
            // On touch the stacked buttons keep one gap all the way down.
            if !crate::mobile::touch() {
                ui.add_space(4.);
            }
            choose |= photo_buttons(ui, f, current.is_some());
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
            f.status_sent = Some(matrix_engine::presence::clean_status(&f.status));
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

/// One other account: round picture, name, id and server in grey, then the unread badge.
fn row(ui: &mut egui::Ui, name: &str, line: &str, picture: &crate::avatar::Avatar, unread: u64, t: &DesignTokens) {
    let m = crate::metrics::get();
    crate::rows::lines_row(
        ui,
        |ui| {
            let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(32.), egui::Sense::hover());
            crate::avatar::paint(ui, r.center(), 32., rgb(crate::AVATAR), picture, &matrix_desktop::initials(name), 13., rgb(t.on_accent));
        },
        &[crate::rows::Line::new(name, m.body, rgb(t.text)), crate::rows::Line::new(line, m.secondary, rgb(t.secondary))],
        |ui| {
            if unread > 0 {
                let (r, _) = ui.allocate_exact_size(egui::vec2(24., 20.), egui::Sense::hover());
                crate::list::badge(ui, r.center(), unread, t);
            }
        },
    );
}

/// The other accounts of the catalog, as «Settings» lists them: a tap on a row brings that account on screen,
/// a right click or a long press offers «Log out».
pub fn others(ui: &mut egui::Ui, dirs: &AppDirs, current: &std::path::Path, running: &[Running], t: &DesignTokens) -> Option<Launch> {
    let mut out = None;
    let (press, swallow) = (crate::touch_menu::long_press(ui.ctx()), crate::list::released_after_press(ui.ctx()));
    let catalog = AccountCatalog::load(dirs);
    for entry in catalog.accounts() {
        let dir = catalog.data_dir(dirs, entry.id);
        if dir.as_deref() == Some(current) {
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
        let picture = other.map_or(&crate::avatar::Avatar::Missing, |r| &r.picture);
        // A scope per row: the row's Sides child has no salt, so the ids would be the same in every row.
        let resp = ui.push_id(entry.id, |ui| crate::settings::clickable_row(ui, |ui| row(ui, &entry.label, &line, picture, other.map_or(0, |r| r.unread), t)).response).inner;
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.has_focus() {
            ui.painter().rect_stroke(resp.rect, 8., egui::Stroke::new(1.5, rgb(t.accent)), egui::StrokeKind::Inside);
        }
        let spoken = format!("{}: {}, {line}", i18n::t("Switch to this account"), entry.label);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &spoken));
        let long = crate::list::pressed_here(ui, resp.rect, press);
        let mut sign_out = false;
        let menu = egui::Popup::menu(&resp).id(egui::Id::new(("account-menu", entry.id))).open_memory(crate::list::opens_menu(&resp, long).then_some(egui::SetOpenCommand::Bool(true))).at_pointer_fixed();
        menu.show(|ui| crate::dir::popup(ui, |ui| {
            crate::list::menu_style(ui);
            if crate::list::menu_item(ui, crate::icons::Icon::SignOut, i18n::t("Log out"), None, t).clicked() {
                sign_out = true;
                ui.close();
            }
        }));
        if let Some(dir) = dir {
            if sign_out {
                out = Some(Launch::SignOut(dir));
            } else if resp.clicked() && !swallow && !long {
                out = Some(Launch::Open(dir));
            }
        }
    }
    // Debug builds only (screenshots): three accounts with the same name.
    #[cfg(debug_assertions)]
    if matrix_desktop::hooks::var_os("GNOBBI_EGUI_FAKE_ACCOUNTS").is_some() {
        for (id, unread) in [("@marco:example.com · example.com", 0), ("@marco:gnobbi.chat · gnobbi.chat", 3), ("@marco:matrix.org", 120)] {
            ui.push_id(id, |ui| row(ui, "Marco", id, &crate::avatar::Avatar::Missing, unread, t));
        }
    }
    out
}

/// The «Profile» drawer, opened from the head of «Settings»; «‹» goes back there.
pub fn show(ctx: &egui::Context, rail: &mut crate::rail::State, current: &std::path::Path, session: Option<&mut Session>, form: &mut Form, email_row: bool, t: &DesignTokens) -> Option<Launch> {
    if std::mem::take(&mut rail.edit_status) {
        form.focus_status = true;
    }
    // A way out taken elsewhere since the last frame.
    form.hold(rail, current);
    let mut out = None;
    let mut back = false;
    let mut em = false;
    // One column: the email page slides over this one, which stays under it.
    let under = crate::layout::compact(ctx) && rail.email;
    let closed = crate::rail::drawer_back(ctx, rail.panel, "accounts-drawer", i18n::t("Profile"), rail.accounts || under, t, Some(&mut back), |ui, rect| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.;
                    if let Some(s) = session
                        && card(ui, s, form, current, t)
                        && email_row
                    {
                        em = crate::settings::nav_row(ui, i18n::t("Email"), crate::icons::Icon::PaperPlaneRight, t).clicked();
                    }
                    ui.separator();
                    // Also without a profile (the server has not answered): the account can always be left.
                    if crate::settings::action_row(ui, i18n::t("Log out"), crate::icons::Icon::SignOut, t.error, t).clicked() {
                        out = Some(Launch::SignOut(current.to_owned()));
                    }
                });
            });
            // «Salva» in the title bar, before the X, only while there is something to write.
            if form.dirty || form.busy {
                let label = i18n::t("Save");
                let head = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.top() - crate::rail::HEAD), rect.right_top());
                let end = if crate::layout::compact(ui.ctx()) { 12. } else { 30. + crate::metrics::button() / 2. + 2. + crate::metrics::get().gap };
                let size = egui::vec2(crate::metrics::button_width(ui, label), crate::metrics::button());
                let at = crate::dir::flip(head, egui::Rect::from_min_size(egui::pos2(head.right() - end - size.x, head.center().y - size.y / 2.), size));
                if form.busy {
                    ui.put(at, egui::Spinner::new());
                } else {
                    let offered = save_offered(form, true);
                    if ui.add_enabled_ui(offered, |ui| ui.put(at, egui::Button::new(label))).inner.clicked() {
                        form.save_asked = true;
                        ui.ctx().request_repaint();
                    }
                }
            }
        });
    });
    if em {
        rail.set_email(true);
    }
    if back {
        rail.set_settings(true);
    } else if closed {
        rail.accounts = false;
    }
    form.hold(rail, current);
    // Closed (Settings, the drawer) or another account on screen: the next opening shows the saved profile.
    // Not while a «Salva» is on its way: the worker has yet to read the draft file.
    if (!rail.accounts || (!form.profile.as_os_str().is_empty() && form.profile != current)) && !form.sent {
        form.discard();
    }
    if form.leaving.is_some() {
        let modal = egui::Modal::new(egui::Id::new("discard-profile")).show(ctx, |ui| crate::dir::scope(ui, |ui| {
            ui.set_max_width(crate::dir::fit(ui, 320.));
            ui.label(i18n::t("Discard changes?"));
            let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), i18n::t("Discard"), (true, true), false, crate::dialog::Tone::Danger);
            (no, yes.clicked())
        }));
        let (no, yes) = modal.inner;
        if yes {
            let leave = form.leaving.take();
            form.discard();
            match leave {
                Some(Leave::Page(place)) => rail.reopen(place),
                Some(Leave::Account(dir)) => out = Some(Launch::Open(dir)),
                None => {}
            }
        } else if no || modal.should_close() {
            form.leaving = None;
        }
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
    fn discard_returns_the_card_to_the_saved_state_and_deletes_the_draft() {
        let (mut f, dir) = edited("discard");
        assert!(!saved_state(&f));
        f.discard();
        assert!(saved_state(&f), "the next frame refills the name from the server's profile");
        assert!(!super::draft(&dir).exists());
        assert_eq!(f.profile, dir, "the folder is kept for the next draft");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One frame of the account drawer with no session, `current` being the folder on screen.
    fn drawer(ctx: &egui::Context, open: bool, current: &std::path::Path, f: &mut super::Form) {
        let dirs = matrix_desktop::AppDirs { config: "/nonexistent".into(), data: "/nonexistent".into(), cache: "/nonexistent".into() };
        let t = matrix_desktop::Theme::Dark.tokens_with(matrix_desktop::Accent::Blue);
        let mut rail = crate::rail::State { accounts: open, ..Default::default() };
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600., 600.))), ..Default::default() };
        let mut out = ctx.run_ui(raw, |_| { super::show(ctx, &mut rail, current, None, f, true, &t); });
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
                    super::show(ui.ctx(), &mut rail, std::path::Path::new("/x"), Some(session), form, false, &matrix_desktop::DARK);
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

    /// «Email» is a row of «Profile», present only when the email feature is (`email_row`); a tap opens the email page and «‹» there returns to «Profile».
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
                        super::show(ui.ctx(), &mut rail, std::path::Path::new("/x"), Some(&mut session), &mut form, email_row, &matrix_desktop::DARK);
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

    /// «Profile» on a session with a known profile, drawn as the shell draws it.
    struct Card { ctx: egui::Context, rail: crate::rail::State, session: crate::session::Session, form: super::Form, width: f32, time: f64, launch: Option<super::Launch>, _base: tempfile::TempDir }

    impl Card {
        fn new(width: f32) -> Self {
            use matrix_desktop::DeviceVerification;
            use matrix_domain::AccountId;
            use matrix_engine::verification::VerificationEvent;
            let base = tempfile::tempdir().unwrap();
            let dirs = matrix_desktop::AppDirs { config: base.path().join("c"), data: base.path().join("d"), cache: base.path().join("k") };
            let mut session = crate::session::Session::start(&dirs, base.path().join("root"), None).expect("session");
            let mut v = DeviceVerification::new(AccountId::new(1));
            v.apply(VerificationEvent::Profile { account_id: AccountId::new(1), user_id: "@a:x".into(), display_name: Some("Anna".into()), device_id: None, avatar: None });
            session.verification = Some(v);
            session.profile_caps = Some((true, false));
            let rail = crate::rail::State { accounts: true, panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 900.))), ..Default::default() };
            Card { ctx: crate::icons::test_context(), rail, session, form: Default::default(), width, time: 0., launch: None, _base: base }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
            fn placed(s: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
                match s {
                    egui::Shape::Vec(v) => v.iter().for_each(|s| placed(s, out)),
                    egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.pos + t.galley.rect.center().to_vec2())),
                    _ => {}
                }
            }
            self.time += 0.1;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(self.width, 900.))), time: Some(self.time), events, ..Default::default() };
            let Card { ctx, rail, session, form, launch, .. } = self;
            let mut out = ctx.run_ui(input, |ui| {
                crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
                if let Some(l) = super::show(ui.ctx(), rail, std::path::Path::new("/x"), Some(session), form, true, &matrix_desktop::DARK) {
                    *launch = Some(l);
                }
            });
            out.textures_delta.clear();
            let mut seen = vec![];
            out.shapes.iter().for_each(|c| placed(&c.shape, &mut seen));
            seen
        }

        fn settle(&mut self) -> Vec<(String, egui::Pos2)> {
            let mut seen = vec![];
            for _ in 0..12 { seen = self.frame(vec![]); }
            seen
        }

        fn shows(&mut self, text: &str) -> bool {
            self.settle().iter().any(|(s, _)| s == text)
        }

        fn click(&mut self, at: egui::Pos2) {
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]] { self.frame(events); }
        }

        fn tap(&mut self, name: &str) {
            let seen = self.settle();
            let at = seen.iter().rev().find(|(s, _)| s == name).unwrap_or_else(|| panic!("{}: no «{name}» to tap: {seen:?}", self.width)).1;
            self.click(at);
        }

        /// «‹» or, on a desktop, the X of the title bar.
        fn title_button(&mut self, close: bool) {
            self.settle();
            let left = if self.width > 600. { crate::rail::WIDTH } else { 0. };
            let (span, width) = crate::rail::drawer_span(left, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(self.width, 900.)), self.width <= 600.);
            self.click(egui::pos2(if close { span + width - 30. } else { span + 30. }, 28.));
        }
    }

    #[test]
    fn save_is_there_only_while_something_differs_from_the_profile() {
        let t = matrix_desktop::i18n::t;
        for width in [436., 1280.] {
            let mut c = Card::new(width);
            assert!(!c.shows(t("Save")), "{width}: nothing changed");
            assert!(!c.shows("Restore"), "{width}: «Restore» is gone");
            c.form.name = "Anna B".into();
            let seen = c.settle();
            let save = seen.iter().find(|(s, _)| s == t("Save")).unwrap_or_else(|| panic!("{width}: a changed name offers «Save»: {seen:?}")).1;
            assert!(save.y < crate::rail::HEAD, "{width}: «Save» is in the title bar: {save:?}");
            c.form.name = "Anna".into();
            assert!(!c.shows(t("Save")), "{width}: back to the saved name");
            c.form.name = "Anna B".into();
            c.tap(t("Save"));
            c.settle();
            assert!(c.form.sent, "{width}: «Save» writes the name");
        }
    }

    #[test]
    fn leaving_with_unsaved_changes_asks_first_by_every_way_out() {
        use crate::rail::State;
        let t = matrix_desktop::i18n::t;
        type Way = (&'static str, fn(&mut Card), fn(&State) -> bool);
        let ways: [Way; 7] = [
            ("back", |c| c.title_button(false), |r| r.settings),
            ("close", |c| c.title_button(true), |r| !r.any_drawer()),
            // As in the app: the shell closes the drawers while the key is still down.
            ("escape", |c| { c.rail.close_drawers(); c.frame(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]); }, |r| !r.any_drawer()),
            ("settings", |c| c.rail.set_settings(true), |r| r.settings),
            ("spaces", |c| c.rail.set_edit(true), |r| r.edit),
            ("category", |c| c.rail.set_category(crate::rail::Category::Chat), |r| r.category == Some(crate::rail::Category::Chat)),
            ("email row", |c| c.tap(matrix_desktop::i18n::t("Email")), |r| r.email),
        ];
        for width in [436., 1280.] {
            for (way, go, there) in &ways {
                // A phone has no X: «‹» is its only button.
                if *way == "close" && width < 600. { continue; }
                // Nothing changed: out at once.
                let mut c = Card::new(width);
                c.settle();
                go(&mut c);
                assert!(!c.shows(t("Discard changes?")) && there(&c.rail), "{width} {way}: nothing to ask");

                let mut c = Card::new(width);
                c.settle();
                c.form.name = "Anna B".into();
                c.settle();
                go(&mut c);
                assert!(c.shows(t("Discard changes?")), "{width} {way}: asks");
                assert!(c.rail.accounts && c.form.name == "Anna B", "{width} {way}: still on «Profile», edit kept");
                c.tap(t("Cancel"));
                assert!(!c.shows(t("Discard changes?")) && c.rail.accounts && c.form.name == "Anna B", "{width} {way}: «Cancel» stays");
                go(&mut c);
                c.tap(t("Discard"));
                c.settle();
                assert!(there(&c.rail) && !c.rail.accounts, "{width} {way}: «Discard» goes where asked");
                assert!(c.form.name != "Anna B", "{width} {way}: the edit is dropped");
            }
        }
    }

    #[test]
    fn another_account_waits_for_the_answer_on_unsaved_changes() {
        let t = matrix_desktop::i18n::t;
        let other = std::path::Path::new("/y");
        let mut c = Card::new(1280.);
        c.settle();
        assert!(!c.form.hold_switch(other, true), "nothing changed: switch at once");
        c.form.name = "Anna B".into();
        c.settle();
        assert!(!c.form.hold_switch(other, false), "«Profile» is not open");
        assert!(c.form.hold_switch(other, true));
        c.tap(t("Discard"));
        c.settle();
        assert!(matches!(c.launch.take(), Some(super::Launch::Open(d)) if d == other), "«Discard» switches");
        assert!(!c.form.hold_switch(other, true));
    }

    #[test]
    fn other_account_rows_hand_out_the_account_and_leave_the_drawer_open() {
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
            let mut rail = crate::rail::State { settings: true, panel: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(crate::rail::WIDTH, 800.))), ..Default::default() };
            let mut time = 0.;
            let mut frame = |rail: &mut crate::rail::State, dt: f64, events: Vec<Event>| {
                time += dt;
                let mut launch = None;
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() }, |ui| {
                    crate::metrics::apply(ui.ctx(), &matrix_desktop::Preferences::default(), 1.);
                    // The shell draws the room list first: it asks about the release before the settings do.
                    crate::list::released_after_press(ui.ctx());
                    let mut root = crate::settings::Root { dirs: Some(&dirs), current: &a, session: None, running: &[], launch: None };
                    crate::settings::show(ui.ctx(), rail, &matrix_desktop::Preferences::default(), Some(&mut root), &matrix_desktop::DARK);
                    launch = root.launch;
                });
                out.textures_delta.clear(); // egui panics if a pass drops with textures unfreed
                fn placed(s: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
                    match s {
                        egui::Shape::Vec(v) => v.iter().for_each(|s| placed(s, out)),
                        egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.pos + t.galley.rect.center().to_vec2())),
                        _ => {}
                    }
                }
                let mut texts = vec![];
                out.shapes.iter().for_each(|c| placed(&c.shape, &mut texts));
                (launch, texts)
            };
            for _ in 0..40 {
                frame(&mut rail, 0.1, vec![]); // the drawer slides out
            }
            let button = |pos, button, pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
            let mut click = |pos: egui::Pos2| {
                rail.set_settings(true);
                frame(&mut rail, 1., vec![Event::PointerMoved(pos), button(pos, PointerButton::Primary, true)]);
                let (launch, _) = frame(&mut rail, 0.05, vec![button(pos, PointerButton::Primary, false)]);
                assert!(!matches!(launch, Some(super::Launch::Open(_))) || rail.settings, "the drawer stays as it was after the switch is asked");
                launch
            };
            // Below the title bar (56 pt) and inside the drawer (on a desktop it ends 380 pt after the rail): the rows only, so no click here closes the drawer by itself.
            let grid: Vec<_> = (64..300).step_by(6).flat_map(|y| (0..width.min(450.) as i32).step_by(6).map(move |x| egui::pos2(x as f32, y as f32))).collect();
            let (mut opened, mut hit) = (std::collections::BTreeSet::new(), None);
            for p in &grid {
                match click(*p) {
                    Some(super::Launch::Open(d)) => {
                        hit = hit.or((d == b).then_some(*p));
                        opened.insert(d);
                    }
                    Some(super::Launch::SignOut(d)) => panic!("{width}: a tap signed out {d:?}"),
                    _ => {}
                }
            }
            assert_eq!(opened, [b.clone(), c.clone()].into(), "{width}: a tap on a row must reach each of the other accounts");
            let hit = hit.unwrap();
            // The target, point by point from that hit.
            let mut reach = |d: egui::Vec2| (1..80).take_while(|k| matches!(click(hit + d * *k as f32), Some(super::Launch::Open(ref x)) if *x == b)).count() as f32;
            let tall = reach(egui::vec2(0., -1.)) + reach(egui::vec2(0., 1.)) + 1.;
            assert!(!touch || tall >= 44., "touch target {tall} tall");
            // «Log out» is in the row's menu: a long press on a phone, a right click on a desktop.
            rail.set_settings(true);
            // Away from the left edge, which belongs to the back swipe.
            let (_, seen) = frame(&mut rail, 1., vec![]);
            let hit = seen.iter().find(|(t, _)| t == "@b:example.org").expect("the row of B").1;
            let mut asked = vec![];
            let mut texts = vec![];
            if touch {
                asked.extend(frame(&mut rail, 1., vec![Event::PointerMoved(hit), button(hit, PointerButton::Primary, true)]).0);
                // Past our long press and short of egui's 0.8 s, so that the release is still a click.
                for _ in 0..6 { asked.extend(frame(&mut rail, 0.1, vec![]).0); }
                asked.extend(frame(&mut rail, 0.05, vec![button(hit, PointerButton::Primary, false)]).0);
            } else {
                frame(&mut rail, 1., vec![Event::PointerMoved(hit), button(hit, PointerButton::Secondary, true)]);
                frame(&mut rail, 0.05, vec![button(hit, PointerButton::Secondary, false)]);
            }
            for _ in 0..3 { let (launch, seen) = frame(&mut rail, 0.1, vec![]); asked.extend(launch); texts = seen; }
            assert!(asked.is_empty(), "{width}: opening the menu asks nothing");
            let entry = texts.iter().find(|(t, _)| t.ends_with(matrix_desktop::i18n::t("Log out"))).unwrap_or_else(|| panic!("{width}: no «Log out» in the menu: {:?}", texts.iter().rev().take(6).collect::<Vec<_>>())).1;
            frame(&mut rail, 1., vec![Event::PointerMoved(entry), button(entry, PointerButton::Primary, true)]);
            let launch = frame(&mut rail, 0.05, vec![button(entry, PointerButton::Primary, false)]).0;
            assert!(matches!(launch, Some(super::Launch::SignOut(ref d)) if *d == b), "{width}: «Log out» of that row");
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
                    let mut out = ctx.run_ui(raw(width), |ui| { super::photo_buttons(ui, &mut f, step >= 2); });
                    out.textures_delta.clear();
                    nodes = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).map(|(_, n)| n).collect();
                }
                let rects: Vec<_> = nodes.iter().filter(|n| n.role() == egui::accesskit::Role::Button).filter_map(|n| n.bounds().map(|b| (n.label().unwrap_or("").to_owned(), b))).collect();
                assert_eq!(rects.len(), 2, "{pref:?} {w}: choose, remove: {rects:?}");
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
