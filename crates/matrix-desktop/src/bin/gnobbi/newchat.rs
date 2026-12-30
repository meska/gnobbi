//! «Nuova chat» window: direct chat by user search, new room, new space, join by address.
use matrix_desktop::i18n;
use crate::session::Session;
use eframe::egui::{self, RichText};
use matrix_engine::operations::{SearchState, SpaceAvatar};

#[derive(Default)]
pub struct Form {
    tab: u8,
    name: String,
    topic: String,
    public: bool,
    target: String,
    /// Optional text that goes with a request to enter.
    reason: String,
    /// «Spazio»: its own name and switch (private unless turned on), the picked picture with its preview.
    space: String,
    space_public: bool,
    avatar: Option<(SpaceAvatar, egui::TextureHandle)>,
    sent: bool,
    /// «Unisciti» was pressed for `target`: the field empties once that join is done.
    joining: bool,
}

#[cfg(test)]
mod creation_tests {
    use super::*;

    #[test]
    fn organizer_opens_the_requested_creation_tab() {
        let mut form = Form::default();
        form.open_creation(false);
        assert_eq!(form.tab, 1);
        form.open_creation(true);
        assert_eq!(form.tab, 2);
    }
}

impl Form {
    pub fn open_creation(&mut self, space: bool) {
        self.tab = if space { 2 } else { 1 };
    }

    /// A `matrix:` link to a room we are not in: the «Unisciti» tab with its address; nothing is joined until the user clicks.
    // shortcut: the link's `via` servers are not passed on, so the join goes through the user's own server only.
    pub fn prefill_join(&mut self, target: &str) {
        self.tab = 3;
        self.target = target.to_owned();
    }

    /// Test hook: the «Spazio» tab, with «Pubblica» on when asked.
    pub fn open_space(&mut self, public: bool) {
        self.tab = 2;
        self.space_public = public;
    }
}

pub fn show(ctx: &egui::Context, s: &mut Session, form: &mut Form, t: &matrix_desktop::DesignTokens) {
    // The space was created (the window closed on its own): the next one starts empty. After an error the fields stay.
    if form.sent && !s.new_busy {
        form.sent = false;
        if !s.new_failed {
            (form.space, form.space_public, form.avatar) = Default::default();
        }
    }
    // Joined (its entry is gone): the next one starts empty. After an error the address stays for «Unisciti» again.
    if form.joining {
        match s.joins.get(form.target.trim()) {
            None => (form.joining, form.target) = Default::default(),
            Some(j) => form.joining = j.is_running(),
        }
    }
    let who = crate::list::AccountMark::of(s);
    let closed = crate::dialog::show_for(ctx, "new-chat", i18n::t("New chat"), (&who, t), egui::Order::Foreground, true, |ui| {
        tabs(ui, &mut form.tab);
        ui.separator();
        match form.tab {
            0 => {
                if let Some(user) = people(ui, s, t) {
                    s.start_dm(user);
                }
            }
            1 => {
                ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(&mut form.name).hint_text(i18n::t("Name")));
                ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(&mut form.topic).hint_text(i18n::t("Topic")));
                ui.add_space(4.);
                crate::settings::switch(ui, i18n::t("Public"), &mut form.public, t);
                ui.add_space(8.);
                if ui.add_enabled(!form.name.trim().is_empty(), egui::Button::new(i18n::t("Create"))).clicked() {
                    s.create_room(std::mem::take(&mut form.name), std::mem::take(&mut form.topic), form.public);
                }
            }
            2 => {
                ui.add_enabled_ui(!s.new_busy, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(48.), egui::Sense::click());
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, i18n::t("Image")));
                        match &form.avatar {
                            Some((_, tex)) => {
                                crate::avatar::paint(ui, rect.center(), 48., crate::list::rgb(crate::AVATAR), &crate::avatar::Avatar::Ready(tex.clone()), "", 0., egui::Color32::TRANSPARENT);
                            }
                            None => {
                                ui.painter().circle_filled(rect.center(), 24., crate::list::rgb(t.input));
                                crate::icons::paint(ui.painter(), rect.center(), crate::icons::Icon::Plus, false, crate::metrics::get().icon + 6., crate::list::rgb(t.secondary));
                            }
                        }
                        if resp.has_focus() || resp.hovered() {
                            ui.painter().circle_stroke(rect.center(), 24., egui::Stroke::new(2., crate::list::rgb(t.accent)));
                        }
                        if resp.clicked() {
                            crate::pick::start(ui.ctx(), i18n::t("Image"), true);
                        }
                        if let Some(path) = crate::pick::done(i18n::t("Image")) {
                            form.avatar = read_avatar(ui.ctx(), &path);
                            s.new_failed = form.avatar.is_none();
                        }
                        ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(&mut form.space).hint_text(i18n::t("Name")));
                    });
                    ui.add_space(4.);
                    crate::settings::switch(ui, i18n::t("Public"), &mut form.space_public, t);
                });
                ui.add_space(8.);
                if s.new_busy {
                    ui.spinner();
                } else if ui.add_enabled(!form.space.trim().is_empty(), egui::Button::new(i18n::t("Create"))).clicked() {
                    form.sent = true;
                    s.create_space(&form.space, form.space_public, form.avatar.as_ref().map(|(a, _)| a.clone()));
                }
            }
            _ => {
                let join = s.joins.get(form.target.trim());
                let knock = s.knock_rooms.get(form.target.trim()) == Some(&true);
                let (running, line, failed) = (join.is_some_and(|j| j.is_running()), join.and_then(|j| j.line()), join.is_some_and(|j| j.error().is_some()));
                ui.add_enabled_ui(!running, |ui| ui.add_sized([ui.available_width(), crate::metrics::button()], crate::metrics::line(&mut form.target).raw_input(true).hint_text(i18n::t("#room:server or !id:server"))));
                if knock {
                    ui.add_space(4.);
                    ui.add_enabled(!running, crate::metrics::line(&mut form.reason).hint_text(i18n::t("Reason")).desired_width(ui.available_width()));
                }
                ui.add_space(8.);
                // One row: the spinner takes the button's place for as long as the server is joining, then the outcome.
                ui.horizontal_wrapped(|ui| {
                    if running {
                        ui.spinner();
                    } else if ui.add_enabled(!form.target.trim().is_empty(), egui::Button::new(if knock { i18n::t("Ask to enter") } else { i18n::t("Join a room") })).clicked() {
                        form.joining = true;
                        s.join(&form.target, &form.reason);
                    }
                    if let Some(line) = line {
                        ui.colored_label(if failed { ui.visuals().error_fg_color } else { ui.visuals().weak_text_color() }, line);
                    }
                });
            }
        }
        if s.new_failed {
            ui.add_space(6.);
            ui.colored_label(ui.visuals().error_fg_color, i18n::t(if s.new_error.is_empty() { "Failed" } else { s.new_error }));
        }
    });
    if closed {
        s.new_open = false;
    }
}

/// The tab row wraps: at a large text size it is wider than a phone, and a row that does not wrap widens the window past the screen.
fn tabs(ui: &mut egui::Ui, tab: &mut u8) {
    ui.horizontal_wrapped(|ui| {
        // Tight on a phone, so that the four stay on one row at a large text size.
        if crate::mobile::touch() {
            ui.spacing_mut().button_padding.x = 6.;
            ui.spacing_mut().item_spacing.x = 2.;
        }
        for (i, label) in [i18n::t_ctx("tab", "Direct"), i18n::t("Room"), i18n::t("Space"), i18n::t_ctx("tab", "Join")].into_iter().enumerate() {
            ui.selectable_value(tab, i as u8, label);
        }
    });
}

enum Notice { None, Spinner, NoResults, Error }

/// The line under the field when there is no row to show for the state (a search in progress still shows the typed ID's row).
fn notice(state: &SearchState, has_rows: bool) -> Notice {
    match state {
        SearchState::Searching => Notice::Spinner,
        SearchState::NoResults if !has_rows => Notice::NoResults,
        SearchState::Error => Notice::Error,
        _ => Notice::None,
    }
}

/// (user ID, name) rows: a full typed user ID first, even when the server's user directory does not
/// list it (new users, no room in common), then the directory hits without a duplicate of it.
// shortcut: the typed ID's row has no profile name or picture, only the ID; add a profile fetch if wanted.
fn person_rows(term: &str, state: &SearchState) -> Vec<(String, Option<String>, Option<String>)> {
    let typed = matrix_engine::sdk::ruma::UserId::parse(term.trim()).ok().map(|u| u.to_string());
    let hits = match state {
        SearchState::Results { hits, .. } => hits.as_slice(),
        _ => &[],
    };
    let mut rows: Vec<_> = hits.iter().map(|h| (h.user_id.clone(), h.display_name.clone(), h.avatar_url.clone())).collect();
    if let Some(id) = typed {
        match rows.iter().position(|(i, ..)| *i == id) {
            Some(at) => { let hit = rows.remove(at); rows.insert(0, hit); }
            None => rows.insert(0, (id, None, None)),
        }
    }
    rows
}

/// The user search («Cerca persone» and its results); returns the user that was clicked.
pub fn people(ui: &mut egui::Ui, s: &mut Session, t: &matrix_desktop::DesignTokens) -> Option<String> {
    let mut picked = None;
    crate::metrics::search(ui, [ui.available_width(), crate::metrics::button()], &mut s.new_term, i18n::t("Search people"));
    ui.add_space(6.);
    let rows = person_rows(&s.new_term, &s.users);
    match notice(&s.users, !rows.is_empty()) {
        Notice::Spinner => {
            ui.spinner();
        }
        Notice::NoResults => {
            ui.label(RichText::new(i18n::t("No results")).color(crate::list::rgb(t.secondary)));
        }
        Notice::Error => {
            ui.colored_label(ui.visuals().error_fg_color, i18n::t("Operation failed, try again"));
        }
        Notice::None => {}
    }
    if s.new_busy {
        ui.spinner();
    }
    if !rows.is_empty() {
        egui::ScrollArea::vertical().show(ui, |ui| ui.add_enabled_ui(!s.new_busy, |ui| {
            let duplicates = crate::rows::duplicate_names(rows.iter().map(|(id, name, _)| name.as_deref().unwrap_or(id)));
            for ((id, name, picture), duplicate) in rows.iter().zip(duplicates) {
                let name = name.as_deref().unwrap_or(id);
                if ui.push_id(id, |ui| crate::rows::person_row(ui, name, id, duplicate, false, &crate::avatar::lookup(&s.avatars, picture.as_deref()), t)).inner.clicked() {
                    picked = Some(id.clone());
                }
            }
        }));
    }
    picked
}

/// The picked file as the engine wants it (bytes + MIME from the content) and its preview; None when it is not a picture.
// The jpeg/webp/gif decoders come from matrix-engine's `image` features (same crate version, unified by cargo).
fn read_avatar(ctx: &egui::Context, path: &std::path::Path) -> Option<(SpaceAvatar, egui::TextureHandle)> {
    let data = std::fs::read(path).ok()?;
    let mime = image::guess_format(&data).ok()?.to_mime_type().to_owned();
    let small = image::load_from_memory(&data).ok()?.thumbnail(96, 96).to_rgba8();
    let pixels = egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], &small);
    Some((SpaceAvatar { data, mime }, ctx.load_texture("new-space-avatar", pixels, Default::default())))
}

#[cfg(test)]
mod tests {
    /// A phone at zoom 150 (291 pt, 16 pt margins): the four tabs share one row in the long languages too.
    #[test]
    fn the_tabs_stay_on_one_row_on_a_phone() {
        use matrix_desktop::i18n;
        let mut failures = Vec::new();
        crate::mobile::FORCE_TOUCH.set(true);
        for lang in ["en", "it", "de", "fr", "es"] {
            i18n::apply(i18n::Preference::Fixed(lang), None);
            let ctx = crate::icons::test_context();
            crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
            let mut height = 0.;
            let input = eframe::egui::RawInput { screen_rect: Some(eframe::egui::Rect::from_min_size(eframe::egui::Pos2::ZERO, eframe::egui::vec2(291., 600.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                ui.set_width(291. - 32.);
                let top = ui.cursor().top();
                super::tabs(ui, &mut 0);
                height = ui.min_rect().bottom() - top;
            });
            out.textures_delta.clear();
            if height > 1.5 * crate::metrics::button() {
                failures.push(format!("{lang}: {height} high"));
            }
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(failures.is_empty(), "{failures:?}");
    }

    use eframe::egui;
    use matrix_engine::operations::{SearchState, UserHit};

    fn found(ids: &[&str]) -> SearchState {
        SearchState::Results { hits: ids.iter().map(|i| UserHit { user_id: (*i).into(), display_name: None, avatar_url: None }).collect(), direct: None }
    }

    #[test]
    fn a_full_user_id_missing_from_the_directory_is_still_a_row() {
        for state in [SearchState::NoResults, SearchState::Searching, SearchState::Error, SearchState::Idle, found(&["@other:s.org"])] {
            assert_eq!(super::person_rows(" @new:s.org ", &state)[0].0, "@new:s.org");
        }
        assert!(!matches!(super::notice(&SearchState::NoResults, true), super::Notice::NoResults));
    }

    #[test]
    fn a_listed_user_id_is_not_duplicated_and_partial_text_adds_nothing() {
        let rows = super::person_rows("@a:s.org", &found(&["@b:s.org", "@a:s.org"]));
        assert_eq!(rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["@a:s.org", "@b:s.org"]);
        for term in ["@a", "@a:", "a:s.org", "abc"] {
            assert_eq!(super::person_rows(term, &found(&["@b:s.org"])).len(), 1, "{term}");
            assert!(super::person_rows(term, &SearchState::Error).is_empty());
        }
    }

    #[test]
    fn the_rows_keep_the_result_picture_and_the_typed_id_outside_the_directory_has_none() {
        let hit = |id: &str, mxc: &str| UserHit { user_id: id.into(), display_name: Some("Mary P".into()), avatar_url: Some(mxc.into()) };
        let state = SearchState::Results { hits: vec![hit("@b:s.org", "mxc://x/b"), hit("@a:s.org", "mxc://x/a")], direct: None };
        // listed ID typed: moved first, still with its own picture
        let rows = super::person_rows("@a:s.org", &state);
        assert_eq!((rows[0].0.as_str(), rows[0].2.as_deref()), ("@a:s.org", Some("mxc://x/a")));
        assert_eq!(rows[1].2.as_deref(), Some("mxc://x/b"));
        // ID not in the directory: no picture
        let rows = super::person_rows("@new:s.org", &state);
        assert_eq!((rows[0].0.as_str(), rows[0].2.as_deref()), ("@new:s.org", None));
    }

    #[test]
    fn a_failed_search_shows_an_error_line() {
        assert!(matches!(super::notice(&SearchState::Error, false), super::Notice::Error));
        assert!(matches!(super::notice(&SearchState::NoResults, false), super::Notice::NoResults));
    }

    #[test]
    fn the_tab_row_stays_inside_a_phone_at_large_text() {
        for (screen, scale) in [(290., 1.5), (262., 1.5), (402., 1.0)] {
            let ctx = crate::icons::test_context();
            ctx.set_zoom_factor(1.0);
            ctx.all_styles_mut(|st| st.text_styles.values_mut().for_each(|f| f.size *= scale));
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(screen, 600.))), ..Default::default() };
            let mut tab = 0u8;
            for _ in 0..3 {
                let mut out = ctx.run_ui(input.clone(), |ui| {
                    egui::Window::new("d").id(egui::Id::new("dlg")).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0., 0.]).show(ui.ctx(), |ui| {
                        ui.set_min_width(crate::dir::fit(ui, 340.));
                        super::tabs(ui, &mut tab);
                    });
                });
                out.textures_delta.clear();
            }
            let r = ctx.read_response(egui::Id::new("dlg")).map(|r| r.rect).unwrap();
            let safe = ctx.content_rect();
            assert!(r.left() >= safe.left() && r.right() <= safe.right(), "screen={screen} dialog={r:?}");
        }
    }

    #[test]
    fn a_jpeg_becomes_the_space_avatar_and_other_files_do_not() {
        let dir = std::env::temp_dir();
        let (jpg, txt) = (dir.join(format!("gnobbi-space-avatar-test-{}.jpg", std::process::id())), dir.join(format!("gnobbi-space-avatar-test-{}.txt", std::process::id())));
        image::RgbImage::from_pixel(200, 100, image::Rgb([200, 100, 50])).save_with_format(&jpg, image::ImageFormat::Jpeg).unwrap();
        std::fs::write(&txt, "ciao").unwrap();
        let ctx = crate::icons::test_context();
        let (avatar, preview) = super::read_avatar(&ctx, &jpg).unwrap();
        assert_eq!(avatar.mime, "image/jpeg");
        assert_eq!(preview.size(), [96, 48]);
        assert!(super::read_avatar(&ctx, &txt).is_none());
        let _ = (std::fs::remove_file(jpg), std::fs::remove_file(txt));
    }
}
