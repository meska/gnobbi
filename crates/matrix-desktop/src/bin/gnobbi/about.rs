//! «About Gnobbi» page, opened from the settings: app icon, name, version, build line, copyright, site and GitHub links, licence.
//! Only the look: the caller gives the values and opens the link.
use crate::list::rgb;
use eframe::egui::{self, RichText, Vec2};
use matrix_desktop::{DesignTokens, IconChoice, i18n};

/// What the page shows, as it is; an empty value drops its line.
pub struct Info<'a> {
    pub icon: IconChoice,
    pub version: &'a str,
    pub sha: &'a str,
    pub date: &'a str,
    pub copyright: &'a str,
    /// The link as written on screen («gnobbi.chat»); the address is the caller's.
    pub site: &'a str,
    /// The GitHub link's address; it is written on screen as «GitHub».
    pub github: &'a str,
    pub license: &'a str,
    /// The diagnostic block, built when «Copy diagnostics» is clicked.
    pub diagnostics: &'a dyn Fn() -> String,
    /// The «Sync status» rows (label, value); empty drops the section.
    pub sync: &'a [(String, String)],
}

/// What the user did on the page in this frame.
#[derive(Default)]
pub struct Out {
    pub closed: bool,
    pub back: bool,
    pub open_site: bool,
    pub open_github: bool,
    /// The «Debug mode» switch was flipped in this frame.
    pub debug_changed: bool,
    /// The «Frame times» switch was flipped in this frame.
    pub frame_times_changed: bool,
    /// The «Layout boxes» switch was flipped in this frame.
    pub layout_boxes_changed: bool,
    /// The «Origin labels» switch was flipped in this frame.
    pub origin_labels_changed: bool,
}

/// The page as a drawer beside the rail (`panel`), with «‹» back to the settings.
pub fn show(ctx: &egui::Context, panel: Option<egui::Rect>, shown: bool, info: &Info, debug: &mut bool, frame_times: &mut bool, layout_boxes: &mut bool, origin_labels: &mut bool, t: &DesignTokens) -> Out {
    let (mut back, mut links, mut debug_changed, mut frame_times_changed, mut layout_boxes_changed, mut origin_labels_changed) = (false, [false; 2], false, false, false, false);
    let closed = crate::rail::drawer_back(ctx, panel, "about-drawer", i18n::t_ctx("menu", "About Gnobbi"), shown, t, Some(&mut back), |ui, rect| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| {
                    links = body(ui, info, t).map(|r| r.clicked());
                    debug_changed = crate::settings::switch(ui, i18n::t("Debug mode"), debug, t);
                    if *debug {
                        frame_times_changed = crate::settings::switch(ui, i18n::t("Frame times"), frame_times, t);
                        layout_boxes_changed = crate::settings::switch(ui, i18n::t("Layout boxes"), layout_boxes, t);
                        origin_labels_changed = crate::settings::switch(ui, i18n::t("Origin labels"), origin_labels, t);
                        crate::metrics::action_row(ui, RichText::new(i18n::t("Copy diagnostics")).color(rgb(t.text)), crate::metrics::button(), |ui| {
                            crate::info::copy_button_lazy(ui, "diagnostics", i18n::t("Copy diagnostics"), info.diagnostics);
                        });
                        crate::metrics::action_row(ui, RichText::new(i18n::t("Copy log")).color(rgb(t.text)), crate::metrics::button(), |ui| {
                            crate::info::copy_button_lazy(ui, "log", i18n::t("Copy log"), || matrix_desktop::error_log::read_log().unwrap_or_default());
                        });
                    }
                    // Not drawn at all with the debug mode off.
                    if *debug && !info.sync.is_empty() {
                        crate::settings::section(ui, i18n::t("Sync status"), t);
                        for (label, value) in info.sync {
                            ui.horizontal(|ui| {
                                ui.label(label);
                                ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| ui.add(egui::Label::new(value).wrap()));
                            });
                        }
                        crate::info::copy_button(ui, "sync-status", &crate::sync_state::text(info.sync));
                    }
                });
            });
        });
    });
    Out { closed, back, open_site: links[0], open_github: links[1], debug_changed, frame_times_changed, layout_boxes_changed, origin_labels_changed }
}

/// The content alone, centred in the width it gets; the responses are the site link's and the GitHub link's.
pub fn body(ui: &mut egui::Ui, info: &Info, t: &DesignTokens) -> [egui::Response; 2] {
    let m = crate::metrics::get();
    let small = m.body - 1.; // as the settings section titles
    let id = egui::Id::new(format!("about-icon-{:?}", info.icon));
    let texture = ui.data(|d| d.get_temp::<egui::TextureHandle>(id)).or_else(|| {
        let image = crate::app_icon(info.icon)?;
        let texture = ui.ctx().load_texture(format!("about-icon-{:?}", info.icon), egui::ColorImage::from_rgba_unmultiplied([image.width as usize, image.height as usize], &image.rgba), Default::default());
        ui.data_mut(|d| d.insert_temp(id, texture.clone()));
        Some(texture)
    });
    let build = [info.sha, info.date].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    ui.spacing_mut().item_spacing.y = 4.;
    ui.vertical_centered(|ui| {
        ui.add_space(20.);
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(96.), egui::Sense::hover());
        if let Some(texture) = &texture {
            egui::Image::new(texture).corner_radius(24).paint_at(ui, rect);
        }
        ui.add_space(12.);
        ui.label(RichText::new("Gnobbi").size(m.title * 1.5).strong().color(rgb(t.text)));
        for (text, size, color) in [(info.version, m.body, t.text), (build.as_str(), small, t.text), (info.copyright, small, t.secondary)] {
            if !text.is_empty() {
                ui.label(RichText::new(text).size(size).color(rgb(color)));
            }
        }
    });
    ui.add_space(8.);
    // The links: accent text in a target as tall as a settings row, lit the same way.
    let link = |ui: &mut egui::Ui, label: &str| {
        let text = ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(m.body), rgb(t.accent));
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(text.size().x + 32., crate::metrics::button() + 8.), egui::Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        crate::rail::lit(ui, &resp, rect, 8., t);
        ui.painter().galley(rect.center() - text.size() / 2., text, rgb(t.accent));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, label));
        resp
    };
    ui.vertical_centered(|ui| {
        let site = link(ui, info.site);
        let github = link(ui, "GitHub");
        ui.add_space(4.);
        ui.label(RichText::new(info.license).size(small).color(rgb(t.secondary)));
        [site, github]
    }).inner
}

/// Test hook, debug builds only: GNOBBI_EGUI_VIEW=about shows the page alone on the sign-in screen, with sample values.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    if matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").as_deref() != Ok("about") {
        return;
    }
    let content = ctx.content_rect();
    // No rail on the sign-in screen: an empty one at the window's start edge.
    let panel = crate::dir::flip(content, egui::Rect::from_min_size(content.min, Vec2::new(0., content.height())));
    show(ctx, Some(panel), true, &sample(), &mut false, &mut false, &mut false, &mut false, t);
}

#[cfg(any(debug_assertions, test))]
fn sample() -> Info<'static> {
    Info { icon: IconChoice::default(), version: "0.31.0", sha: "abc1234", date: "01/02/2026 03:04", copyright: "© 2026 Meskatech", site: "gnobbi.chat", github: matrix_desktop::build_info::GITHUB_URL, license: "MIT OR Apache-2.0", diagnostics: &String::new, sync: &[] }
}

#[cfg(test)]
mod tests {
    use super::{IconChoice, Info};
    use eframe::egui::{self, Event, Modifiers, PointerButton};

    /// Lays the page out in a `width` wide window, clicks the link; gives the link's rect and whether the click arrived.
    fn run(width: f32, touch: bool) -> (egui::Rect, bool, f32, egui::Rect) {
        crate::mobile::FORCE_TOUCH.set(touch);
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let (mut link, mut clicked, mut bottom, mut github) = (egui::Rect::NOTHING, false, 0., egui::Rect::NOTHING);
        for step in 0..4 {
            let pos = link.center();
            let events = match step {
                2 => vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
                3 => vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }],
                _ => vec![],
            };
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.))), events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                let [r, g] = super::body(ui, &super::sample(), &matrix_desktop::LIGHT);
                (link, bottom) = (r.rect, ui.min_rect().bottom());
                clicked |= r.clicked();
                github = g.rect;
            });
            output.textures_delta.clear();
        }
        crate::mobile::FORCE_TOUCH.set(false);
        (link, clicked, bottom, github)
    }

    #[test]
    fn the_link_is_a_44pt_target_on_a_phone_and_the_page_fits_both_widths() {
        let (link, clicked, bottom, github) = run(436., true);
        assert!(clicked);
        assert!(link.height() >= 44. && github.height() >= 44., "{link:?} {github:?}");
        assert!(github.top() >= link.bottom() && github.left() >= 0. && github.right() <= 436., "GitHub below gnobbi.chat: {link:?} {github:?}");
        assert!(link.left() >= 0. && link.right() <= 436., "{link:?}");
        assert!(bottom < 800., "{bottom}");
        let (link, clicked, _, _) = run(1280., false);
        assert!(clicked);
        assert!(link.right() <= 1280., "{link:?}");
    }

    /// Every text the frame painted, with where.
    fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Pos2)> {
        fn walk(s: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.text().to_owned(), t.pos)),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    /// The Settings → About → back flow on the real settings and about drawers, in a `width` wide window, dark theme.
    /// 2000 high: the settings list is long (Linux adds a row), and a click below the window would miss the About row at its end.
    /// Frames are 0.5 s apart so the slide animations finish. `click` is the next pointer click, made at the end of the frame before.
    struct Flow {
        ctx: egui::Context,
        rail: crate::rail::State,
        width: f32,
        frame: u32,
        click: Option<egui::Pos2>,
        debug: bool,
        pub seen: Vec<(String, egui::Pos2)>,
        /// What the page put on the clipboard so far.
        copied: Vec<String>,
    }

    impl Flow {
        fn new(width: f32, touch: bool, lang: &'static str) -> Self {
            crate::mobile::FORCE_TOUCH.set(touch);
            matrix_desktop::i18n::apply(matrix_desktop::i18n::Preference::Fixed(lang), None);
            let ctx = crate::icons::test_context();
            crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
            // No rail on a phone; a 72 wide one on desktop.
            let panel = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(if touch { 0. } else { 72. }, 2000.));
            let rail = crate::rail::State { panel: Some(panel), ..Default::default() };
            Flow { ctx, rail, width, frame: 0, click: None, debug: false, seen: vec![], copied: vec![] }
        }

        fn step(&mut self, info: &Info) {
            let pos = self.click.take();
            let button = |pressed| pos.map(|pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            let mut events: Vec<Event> = pos.map(Event::PointerMoved).into_iter().collect();
            events.extend(button(true));
            events.extend(button(false));
            self.frame += 1;
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(self.width, 2000.))), time: Some(self.frame as f64 * 0.5), events, ..Default::default() };
            let (rail, mut back, mut debug) = (&mut self.rail, false, self.debug);
            let mut out = self.ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                crate::settings::show(&ctx, rail, &matrix_desktop::Preferences::default(), false, None, &matrix_desktop::DARK);
                let o = super::show(&ctx, rail.panel, rail.about, info, &mut debug, &mut false, &mut false, &mut false, &matrix_desktop::DARK);
                back = o.back;
                if o.back { rail.set_settings(true); } else if o.closed { rail.about = false; }
            });
            let _ = back;
            out.textures_delta.clear();
            self.copied.extend(out.platform_output.commands.iter().filter_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None }));
            self.seen = texts(&out.shapes);
        }

        /// The phone's page slide runs on the wall clock, not on the frame time: wait it out.
        fn settle(&mut self, info: &Info) {
            for _ in 0..30 {
                self.step(info);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        fn has(&self, s: &str) -> bool { self.seen.iter().any(|(t, _)| t == s) }
        fn at(&self, s: &str) -> egui::Pos2 { self.seen.iter().find(|(t, _)| t == s).unwrap_or_else(|| panic!("{s:?} not drawn: {:?}", self.seen)).1 }
    }

    /// What `App::about_page` gives the page: the compiled-in build data.
    fn from_build() -> Info<'static> {
        let b = &matrix_desktop::build_info::BUILD_INFO;
        let date: &'static str = Box::leak(b.built().into_boxed_str()); // a test: the leak is a few bytes
        Info { icon: IconChoice::default(), version: b.version, sha: b.shown_sha(), date, copyright: matrix_desktop::build_info::COPYRIGHT, site: "gnobbi.chat", github: matrix_desktop::build_info::GITHUB_URL, license: "MIT OR Apache-2.0", diagnostics: &String::new, sync: &[] }
    }

    /// Settings has the row, a click opens the page with the build version and gnobbi.chat, «‹» returns to the Settings.
    fn flow(width: f32, touch: bool, lang: &'static str, label: &str, debug: &str) {
        let info = from_build();
        let mut f = Flow::new(width, touch, lang);
        f.rail.set_settings(true);
        f.settle(&info);
        assert!(f.has(label), "settings has no «{label}» row: {:?}", f.seen);
        assert!(!f.has("gnobbi.chat"), "the page is open before the click");
        assert!(!f.has(debug) && !f.has("Developer mode") && !f.has("Modalità sviluppatore"), "the debug switch is still in the settings: {:?}", f.seen);
        // The row is wide: a click on its label hits it.
        f.click = Some(f.at(label) + egui::vec2(10., 6.));
        f.settle(&info);
        assert!(f.rail.about, "the row did not open the page ({width}, {lang}); {:?}", f.seen);
        assert!(f.has(&info.version.to_owned()) && !info.version.is_empty(), "version {:?} not on the page: {:?}", info.version, f.seen);
        assert!(f.has("gnobbi.chat") && f.has("GitHub"), "links missing: {:?}", f.seen);
        assert!(f.seen.iter().all(|(t, _)| !t.contains("sconosciuto")), "a fallback value is on screen: {:?}", f.seen);
        assert!(f.at("GitHub").y > f.at("gnobbi.chat").y);
        assert!(f.has(matrix_desktop::build_info::COPYRIGHT));
        assert!(f.has(debug), "About has no «{debug}» switch: {:?}", f.seen);
        assert!(f.at(debug).y > f.at("GitHub").y, "the switch is the last row");
        assert!(!f.has("Frame times") && !f.has("Tempi per frame"), "the frame times switch shows with debug mode off: {:?}", f.seen);
        let build = [info.sha, info.date].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        assert!(build.is_empty() || f.has(&build), "build line {build:?} missing: {:?}", f.seen);
        // «‹»: 30 pt in from the page's start edge, in the 56 pt title band.
        let left = if touch { 0. } else { 72. };
        f.click = Some(egui::pos2(left + 30., 28.));
        f.settle(&info);
        assert!(f.rail.settings && !f.rail.about, "back did not return to the settings (settings {}, about {})", f.rail.settings, f.rail.about);
        assert!(!f.has("gnobbi.chat"), "the page is still drawn after back");
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// Puts English back whatever happens: the language is process-wide, the other tests of the binary read it.
    struct English;
    impl Drop for English {
        fn drop(&mut self) { matrix_desktop::i18n::apply(matrix_desktop::i18n::Preference::Fixed("en"), None); }
    }

    /// One test for the four runs: they switch the process-wide language, so they cannot run side by side.
    #[test]
    fn settings_row_opens_the_page_with_build_version_and_link_then_back_in_both_languages_and_widths() {
        let _en = English;
        flow(436., true, "en", "About Gnobbi", "Debug mode");
        flow(1280., false, "en", "About Gnobbi", "Debug mode");
        flow(436., true, "it", "Informazioni su Gnobbi", "Modalità debug");
        flow(1280., false, "it", "Informazioni su Gnobbi", "Modalità debug");
    }

    /// The «Frame times» switch is the row after «Debug mode», and only with debug mode on.
    #[test]
    fn frame_times_switch_follows_debug_mode() {
        let _en = English;
        let info = from_build();
        for (width, debug) in [(436., false), (436., true), (1280., false), (1280., true)] {
            let mut f = Flow::new(width, width < 600., "en");
            f.debug = debug;
            f.rail.about = true;
            f.settle(&info);
            assert!(f.has("Debug mode"), "{:?}", f.seen);
            assert_eq!(f.has("Frame times"), debug, "debug {debug}: {:?}", f.seen);
            assert_eq!(f.has("Layout boxes"), debug, "debug {debug}: {:?}", f.seen);
            assert_eq!(f.has("Origin labels"), debug, "debug {debug}: {:?}", f.seen);
            if debug { assert!(f.at("Frame times").y > f.at("Debug mode").y); }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// «Sync status» is drawn only with debug mode on, even when the caller hands over rows.
    #[test]
    fn sync_status_section_exists_only_with_debug_mode() {
        let _en = English;
        let rows = vec![("Rooms".to_owned(), "7".to_owned())];
        let info = Info { sync: &rows, ..from_build() };
        for debug in [false, true] {
            let mut f = Flow::new(436., true, "en");
            f.debug = debug;
            f.rail.about = true;
            f.settle(&info);
            assert_eq!(f.has("Sync status"), debug, "debug {debug}: {:?}", f.seen);
            assert_eq!(f.has("7"), debug, "debug {debug}: {:?}", f.seen);
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// The rows come from the engine's own events; «Copy» puts on the clipboard exactly the rows on screen, and only with debug mode on.
    #[test]
    fn sync_status_rows_come_from_the_engine_state_and_copy_gives_the_same_text() {
        use matrix_engine::{RoomSyncStatus, sending::{SendEvent, SendNotice}};
        let _en = English;
        let mut state = crate::sync_state::SyncState::default();
        state.status(RoomSyncStatus::Ready);
        state.status(RoomSyncStatus::SyncFailed);
        let scope = matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:x.invalid") };
        state.send(&SendEvent::Notice { scope, transaction_id: matrix_domain::TransactionId::new("t"), notice: SendNotice::Queued });
        let rows = state.rows(Some(RoomSyncStatus::SyncFailed), "@me:x.invalid", 42);
        let info = Info { sync: &rows, ..from_build() };
        for debug in [true, false] {
            let mut f = Flow::new(436., true, "en");
            f.debug = debug;
            f.rail.about = true;
            f.settle(&info);
            if !debug {
                assert!(!f.has("Sync status") && !f.has("Sync interrupted") && !f.has("@me:x.invalid"), "sync rows with debug off: {:?}", f.seen);
            } else {
                for want in ["Sync status", "Error", "Sync interrupted", "1 pending · 0 failed", "@me:x.invalid", "42"] {
                    assert!(f.has(want), "{want:?} not shown: {:?}", f.seen);
                }
                assert_eq!(rows.iter().map(|r| r.1.as_str()).collect::<Vec<_>>()[0], "Error");
            }
            // The button is the row under «Rooms»; a strip of clicks under that row finds it.
            let rooms = f.seen.iter().find(|(t, _)| t == "Rooms").map(|(_, p)| *p).unwrap_or(egui::pos2(20., 700.));
            for dy in (0..100).step_by(6) {
                f.click = Some(rooms + egui::vec2(14., dy as f32));
                f.step(&info);
                f.step(&info);
            }
            // Every click on the button copies the same text; with debug off there is no button to hit.
            f.copied.dedup();
            let want: Vec<String> = if debug { vec![crate::sync_state::text(&rows)] } else { vec![] };
            assert_eq!(f.copied, want, "debug {debug}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_missing_sha_or_date_drops_only_its_part_of_the_build_line() {
        let draw = |sha: &'static str, date: &'static str| {
            let ctx = crate::icons::test_context();
            crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { super::body(ui, &Info { sha, date, ..super::sample() }, &matrix_desktop::DARK); });
            out.textures_delta.clear();
            texts(&out.shapes).into_iter().map(|(t, _)| t).collect::<Vec<_>>()
        };
        let both = draw("abc1234", "01/02/2026 03:04");
        assert!(both.contains(&"abc1234 · 01/02/2026 03:04".to_owned()), "{both:?}");
        let no_date = draw("abc1234", "");
        assert!(no_date.contains(&"abc1234".to_owned()), "{no_date:?}");
        let no_sha = draw("", "01/02/2026 03:04");
        assert!(no_sha.contains(&"01/02/2026 03:04".to_owned()), "{no_sha:?}");
        let none = draw("", "");
        assert!(none.iter().all(|t| !t.contains('·') && !t.trim().is_empty()), "{none:?}");
        assert!(none.contains(&"0.31.0".to_owned()) && none.contains(&"gnobbi.chat".to_owned()), "{none:?}");
    }
}
