//! Right panel: the open room's facts and its members.
use crate::list::rgb;
use eframe::egui::{self, Color32, FontId, RichText, Vec2};
use matrix_desktop::{DesignTokens, SidebarRoom, i18n};
use matrix_engine::operations::Member;

/// What the user did in the panel this frame.
#[derive(Default)]
pub struct Out {
    pub member: Option<crate::members::Act>,
    pub open_link: Option<matrix_desktop::SafeWebUrl>,
    pub edit: bool,
    /// «Media, files and links» was opened.
    pub shared: bool,
    /// «Report room» was clicked.
    pub report: bool,
    /// «Upgrade room version» was clicked.
    pub upgrade: bool,
    /// Debug mode: «Copy room state» was clicked.
    pub copy_state: bool,
    /// «Members · N» was clicked: the members page replaces the panel.
    pub members_page: bool,
    /// «Retry» on a members read that failed.
    pub retry_members: bool,
    /// What the join requests block asked for.
    pub knock: Option<crate::knocks::Act>,
}

/// What the members block shows: the list, the error with «Retry», or the spinner while a read is really in flight.
#[derive(Debug, PartialEq)]
pub enum MembersBlock { List, Failed, Loading }

pub fn members_block(have_list: bool, failed: bool) -> MembersBlock {
    if have_list { MembersBlock::List } else if failed { MembersBlock::Failed } else { MembersBlock::Loading }
}

/// Somebody's status phrase: untrusted text, so one plain truncated line, never markup or a link.
fn phrase_line(ui: &mut egui::Ui, phrase: Option<&str>, t: &DesignTokens) {
    if let Some(phrase) = phrase {
        ui.add(egui::Label::new(RichText::new(phrase).color(rgb(t.secondary))).truncate());
    }
}

pub fn show(ui: &mut egui::Ui, room: &SidebarRoom, members: Option<&crate::members::MemberList>, members_failed: bool, admin: Option<&crate::members::Admin>, knocks: Option<&mut crate::knocks::State>, me: &str, peer_status: Option<&str>, aliases: &mut AliasView, (status, hidden_status): (&mut matrix_desktop::StatusChoice, usize), upgrade: bool, developer: Option<Option<&matrix_engine::room_cache::RoomCache>>, avatars: &crate::avatar::Avatars, translate: Option<&mut bool>, t: &DesignTokens) -> Out {
    let mut out = Out::default();
    let area = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.add_space(16.);
        ui.horizontal(|ui| {
            ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
            ui.with_layout(crate::dir::col(), |ui| {
                ui.set_max_width(ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN));
                ui.horizontal(|ui| {
                    // Offered only with a right on something the form changes; without, the name takes the whole line.
                    let edit = room.info.edit_rights.any();
                    let width = (ui.available_width() - if edit { crate::metrics::button() + ui.spacing().item_spacing.x } else { 0. }).max(0.);
                    ui.add_sized([width, crate::metrics::button()], egui::Label::new(RichText::new(&room.name).heading()).truncate());
                    if edit && crate::icons::button(ui, crate::icons::Icon::PencilSimple, false, i18n::t("Edit")).on_hover_text(i18n::t("Edit")).clicked() {
                        out.edit = true;
                    }
                });
                phrase_line(ui, peer_status, t);
                if let Some(topic) = room.info.shown_topic().filter(|t| !t.text.is_empty()) {
                    ui.add_space(4.);
                    out.open_link = topic_view(ui, &topic, t);
                }
                ui.add_space(8.);
                ui.label(RichText::new(i18n::plural(room.info.joined_members as u64, "{n} member", "{n} members")).color(rgb(t.secondary)));
                if room.info.encrypted == Some(true) {
                    ui.label(RichText::new(i18n::t("Encrypted")).color(rgb(t.secondary)));
                }
                if let Some(version) = &room.info.room_version {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(i18n::t("Room version")).color(rgb(t.secondary)));
                        ui.label(RichText::new(version).color(rgb(t.secondary)));
                    });
                }
            });
        });
        ui.add_space(12.);
        addresses(ui, aliases, t);
        ui.add_space(8.);
        ui.horizontal(|ui| {
            ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
            ui.with_layout(crate::dir::col(), |ui| {
                ui.set_max_width(ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN));
                let label = i18n::t("Status messages");
                let name = ui.label(label);
                crate::metrics::clickable(egui::ComboBox::from_id_salt(label).selected_text(status.label()).width(ui.available_width()).show_ui(ui, |ui| {
                    for c in matrix_desktop::StatusChoice::ALL {
                        ui.selectable_value(status, c, c.label());
                    }
                }).response).labelled_by(name.id);
                if hidden_status > 0 {
                    ui.label(RichText::new(i18n::plural(hidden_status as u64, "{n} status message hidden", "{n} status messages hidden")).size(crate::metrics::get().secondary).color(rgb(t.secondary)));
                }
            });
        });
        if let Some(on) = translate {
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
                ui.with_layout(crate::dir::col(), |ui| {
                    ui.set_max_width(ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN));
                    crate::settings::switch(ui, i18n::t("Translate automatically"), on, t);
                });
            });
        }
        ui.add_space(8.);
        ui.horizontal(|ui| {
            ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
            let width = (ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN)).max(0.);
            if ui.add_sized([width, crate::mobile::target(crate::metrics::button())], egui::Button::new(crate::icons::with_label(crate::icons::Icon::Paperclip, i18n::t("Media, files and links")))).clicked() {
                out.shared = true;
            }
        });
        ui.add_space(8.);
        ui.horizontal(|ui| {
            ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
            let width = (ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN)).max(0.);
            if ui.add_sized([width, crate::mobile::target(crate::metrics::button())], egui::Button::new(crate::icons::with_label(crate::icons::Icon::WarningCircle, i18n::t("Report room")))).clicked() {
                out.report = true;
            }
        });
        if developer.is_some() {
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
                let width = (ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN)).max(0.);
                out.copy_state = ui.add_sized([width, crate::mobile::target(crate::metrics::button())], egui::Button::new(crate::icons::with_label(crate::icons::Icon::File, i18n::t("Copy room state")))).clicked();
            });
        }
        if let Some(cache) = developer {
            cache_section(ui, cache, t);
        }
        if room.info.knock_admin && let Some(k) = knocks {
            ui.add_space(8.);
            out.knock = crate::knocks::show(ui, k, avatars, t);
        }
        if upgrade {
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
                let width = (ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN)).max(0.);
                out.upgrade = ui.add_sized([width, crate::mobile::target(crate::metrics::button())], egui::Button::new(crate::icons::with_label(crate::icons::Icon::ArrowUp, i18n::t("Upgrade room version")))).clicked();
            });
        }
        let Some(members) = members else {
            ui.add_space(12.);
            match members_block(false, members_failed) {
                MembersBlock::Failed => {
                    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(16, 0)).show(ui, |ui| {
                        out.retry_members = crate::loading::error_line(ui, i18n::t("Couldn't load members"), true, rgb(t.error), egui::Align::Center);
                    });
                }
                _ => { ui.vertical_centered(|ui| ui.spinner()); }
            }
            return;
        };
        out.member = crate::members::preview(ui, members, admin, me, &mut out.members_page, avatars, t);
    });
    crate::touch_list::after(ui.ctx(), &area);
    out
}

/// Debug mode: the room's «Cache», read only, folded by default; «Copy» puts the same lines on the clipboard. `None`: still loading.
fn cache_section(ui: &mut egui::Ui, cache: Option<&matrix_engine::room_cache::RoomCache>, t: &DesignTokens) {
    cache_section_open(ui, cache, t, false);
}

fn cache_section_open(ui: &mut egui::Ui, cache: Option<&matrix_engine::room_cache::RoomCache>, t: &DesignTokens, open: bool) {
    ui.add_space(12.);
    egui::Frame::NONE.inner_margin(egui::Margin { left: 16, right: 18, top: 0, bottom: 0 }).show(ui, |ui| {
        // Unindented: the rows use the width the rest of the page uses.
        egui::CollapsingHeader::new(RichText::new(i18n::t("Cache")).strong().color(rgb(t.text))).id_salt("cache").default_open(open).show_unindented(ui, |ui| cache_body(ui, cache, t));
    });
}

fn cache_body(ui: &mut egui::Ui, cache: Option<&matrix_engine::room_cache::RoomCache>, t: &DesignTokens) {
    let Some(cache) = cache else {
        ui.vertical_centered(|ui| ui.spinner());
        return;
    };
    let rows = crate::cache_rows::rows(cache, &chrono::Local, matrix_desktop::time_fmt::active());
    // Two columns for every row: label (grey) left, value right; an event shows its shortened ID (tap copies the whole one), the date under it.
    egui::Grid::new("cache-rows").num_columns(2).spacing([12., 4.]).min_row_height(0.).show(ui, |ui| {
        for row in &rows {
            ui.label(RichText::new(&row.label).size(12.).color(rgb(t.secondary)));
            match &row.event {
                Some(id) => event_cell(ui, &row.label, id, &row.date, t),
                None => { ui.label(RichText::new(&row.value).size(12.).color(rgb(t.text))); }
            }
            ui.end_row();
        }
    });
    ui.add_space(8.);
    copy_button(ui, "cache", &crate::cache_rows::summary(&rows));
}

/// A known event: its ID cut in the middle on one line, the date under it; a click copies the whole ID and the ID takes the copy button's accent and, where there is room beside it, its check for `COPIED_FOR`.
fn event_cell(ui: &mut egui::Ui, label: &str, id: &str, date: &str, t: &DesignTokens) {
    let key = ui.id().with(("cache-id", label));
    let ctx = ui.ctx().clone();
    let now = ctx.input(|i| i.time);
    let click: Option<f64> = ctx.data(|d| d.get_temp(key));
    let done = copy_icon_at(click, now) == crate::icons::Icon::Check;
    let ink = if done { ui.visuals().hyperlink_color } else { rgb(t.text) };
    let width = ui.available_width();
    let cell = ui.vertical(|ui| {
        let id_rect = ui.add(egui::Label::new(RichText::new(crate::cache_rows::shorten_id(id)).monospace().size(12.).color(ink)).truncate()).rect;
        // The check only where there is room beside the ID; the accent alone otherwise.
        let size = crate::metrics::get().icon;
        if done && width - id_rect.width() >= size + 4. {
            crate::icons::paint(ui.painter(), egui::pos2(id_rect.right() + 4. + size / 2., id_rect.center().y), crate::icons::Icon::Check, false, size, ink);
        }
        if !date.is_empty() {
            ui.label(RichText::new(date).size(12.).color(rgb(t.secondary)));
        }
    });
    // The whole cell is the target, not just the text.
    let resp = ui.interact(cell.response.rect, key.with("hit"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, if done { i18n::t("Copied") } else { label }));
    if resp.clicked() {
        crate::touch_menu::copy_message(&ctx, id.to_owned());
        crate::mobile::haptic_tick();
        ctx.data_mut(|d| d.insert_temp(key, now));
        ctx.request_repaint();
    }
    if done {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(COPIED_FOR - (now - click.unwrap_or(now))));
    }
}

/// One stretch of the topic drawn in a single style; `url` makes it a link.
struct Run<'a> {
    text: &'a str,
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    url: Option<matrix_desktop::SafeWebUrl>,
}

/// The engine's topic cut at every style and link edge; bare URLs become links as in the timeline, unsafe hrefs stay text.
fn topic_runs(topic: &matrix_engine::rich_text::Topic) -> Vec<Run<'_>> {
    use matrix_engine::rich_text::Style;
    let text = topic.text.as_str();
    let mut cuts = vec![0, text.len()];
    cuts.extend(topic.styles.iter().flat_map(|s| [s.range.start, s.range.end]));
    cuts.extend(topic.links.iter().flat_map(|l| [l.range.start, l.range.end]));
    cuts.retain(|&c| text.is_char_boundary(c));
    cuts.sort_unstable();
    cuts.dedup();
    let mut runs = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let has = |style| topic.styles.iter().any(|s| s.style == style && s.range.start <= a && b <= s.range.end);
        let href = topic.links.iter().find(|l| l.range.start <= a && b <= l.range.end).and_then(|l| matrix_desktop::SafeWebUrl::parse(&l.href));
        let parts = match href {
            Some(url) => vec![(&text[a..b], Some(url))],
            None => crate::timeline::link_parts(&text[a..b]),
        };
        let (bold, italic, strike, code) = (has(Style::Bold), has(Style::Italic), has(Style::Strike), has(Style::Code));
        runs.extend(parts.into_iter().map(|(text, url)| Run { text, bold, italic, strike, code, url }));
    }
    runs
}

/// The topic with its styles; links look and behave as in the timeline. Returns the link clicked this frame.
fn topic_view(ui: &mut egui::Ui, topic: &matrix_engine::rich_text::Topic, t: &DesignTokens) -> Option<matrix_desktop::SafeWebUrl> {
    let mut clicked = None;
    crate::dir::wrapped(ui, crate::dir::content_rtl(&topic.text), |ui| {
        ui.spacing_mut().item_spacing.x = 0.;
        for run in topic_runs(topic) {
            // shortcut: no bold face is bundled, bold is the main text colour; add a bold font to upgrade.
            let mut text = RichText::new(run.text).color(rgb(if run.url.is_some() { t.accent } else if run.bold { t.text } else { t.secondary }));
            if run.italic {
                text = text.italics();
            }
            if run.strike {
                text = text.strikethrough();
            }
            if run.code {
                text = text.monospace();
            }
            match run.url {
                Some(url) => {
                    if ui.link(text.underline()).clicked() {
                        clicked = Some(url);
                    }
                }
                None => {
                    ui.label(text);
                }
            }
        }
    });
    clicked
}

#[cfg(test)]
mod topic_tests {
    #[test]
    fn alias_row_wraps_before_the_server_or_field_is_squeezed() {
        assert!(!super::alias_wrap(280., 100., 30., 8.));
        assert!(super::alias_wrap(200., 100., 30., 8.));
        assert!(super::alias_wrap(0., 100., 30., 8.));
    }

    #[test]
    fn the_new_room_address_is_an_exact_field_wide_and_wrapped() {
        use eframe::egui;
        for width in [200., 800.] {
            let data = matrix_engine::alias::RoomAliases { can_edit_aliases: true, server: "x.org".into(), ..Default::default() };
            let ctx = crate::exact_fields_tests::context();
            let mut input = String::new();
            let mut view = super::AliasView { data: Some(&data), error: None, input: &mut input, action: None };
            let found = crate::exact_fields_tests::purposes(&ctx, |ui| {
                ui.set_width(width);
                super::addresses(ui, &mut view, &matrix_desktop::LIGHT);
            });
            assert!(found.contains(&egui::IMEPurpose::Terminal), "{width}: {found:?}");
        }
    }

    #[test]
    fn each_address_copy_button_copies_its_own_address() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let data = matrix_engine::alias::RoomAliases {
            canonical: matrix_engine::alias::Canonical { main: Some("#a:x.org".into()), alts: vec!["#bb:x.org".into()] },
            local: vec!["#ccc:x.org".into()],
            can_edit_aliases: true,
            server: "x.org".into(),
        };
        let mut copied = std::collections::BTreeSet::new();
        for y in (0..260).step_by(6) {
            let ctx = crate::icons::test_context();
            for step in 0..4 {
                let pos = egui::pos2(270., y as f32);
                let events = match step {
                    2 => vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
                    3 => vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }],
                    _ => vec![],
                };
                let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 300.))), events, ..Default::default() };
                let mut input_text = String::new();
                let mut view = super::AliasView { data: Some(&data), error: None, input: &mut input_text, action: None };
                let mut out = ctx.run_ui(input, |ui| super::addresses(ui, &mut view, &matrix_desktop::LIGHT));
                out.textures_delta.clear();
                for c in &out.platform_output.commands {
                    if let egui::OutputCommand::CopyText(text) = c {
                        copied.insert(text.clone());
                    }
                }
            }
        }
        assert_eq!(copied, ["#a:x.org", "#bb:x.org", "#ccc:x.org"].map(String::from).into());
    }

    #[test]
    fn own_member_row_alone_has_accent_background() {
        use eframe::egui;
        let m = matrix_engine::operations::Member { user_id: "@one:example.org".into(), name: "Marco".into(), avatar: None, role: matrix_domain::role::MemberRole::Member };
        for width in [436., 1280.] {
            for zoom in [1., 1.25, 1.5] {
                for t in [matrix_desktop::Theme::Dark.tokens(), matrix_desktop::LIGHT] {
                    let ctx = crate::icons::test_context();
                    ctx.set_zoom_factor(zoom);
                    let mut rects = Vec::new();
                    let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.))), ..Default::default() }, |ui| {
                        rects.clear();
                        for own in [false, true, false] {
                            rects.push(super::member_row(ui, &Default::default(), &m, false, own, &t).rect);
                        }
                    });
                    out.textures_delta.clear();
                    let fill = crate::list::rgb(t.accent).gamma_multiply(0.15);
                    for (i, rect) in rects.iter().enumerate() {
                        let found = out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.rect == *rect && r.fill == fill));
                        assert_eq!(found, i == 1, "width={width} zoom={zoom} row={i}");
                    }
                }
            }
        }
    }

    #[test]
    fn duplicate_member_row_opens_on_click() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let m = matrix_engine::operations::Member { user_id: "@one:example.org".into(), name: "Marco".into(), avatar: None, role: matrix_domain::role::MemberRole::Admin };
        let mut rect = egui::Rect::NOTHING;
        let mut clicked = false;
        for step in 0..4 {
            let pos = rect.center();
            let events = match step {
                2 => vec![Event::PointerMoved(pos), Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
                3 => vec![Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }],
                _ => vec![],
            };
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 200.))), events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let r = super::member_row(ui, &Default::default(), &m, true, false, &matrix_desktop::LIGHT);
                    rect = r.rect;
                    clicked |= r.clicked();
                });
            });
            output.textures_delta.clear();
        }
        assert!(clicked);
    }

    #[test]
    fn topic_runs_carry_styles_links_and_lists() {
        let topic = matrix_engine::rich_text::topic("[sito](https://example.org) **forte** *chino* [no](javascript:alert(1)) https://nudo.example\n\n- uno\n- due\n\n1. primo", None);
        let runs = super::topic_runs(&topic);
        assert_eq!(runs.iter().map(|r| r.text).collect::<String>(), topic.text);
        let run = |s: &str| runs.iter().find(|r| r.text.contains(s)).unwrap();
        assert!(run("sito").text == "sito" && run("sito").url.as_ref().is_some_and(|u| u.as_str().starts_with("https://example.org")));
        assert!(run("forte").bold && !run("forte").italic && run("chino").italic && !run("chino").bold);
        assert!(runs.iter().all(|r| r.url.as_ref().is_none_or(|u| !u.as_str().starts_with("javascript"))));
        assert!(run("nudo").url.is_some());
        assert!(topic.text.contains("• uno") && topic.text.contains("1. primo") && !topic.text.contains("**"));
        let plain = matrix_engine::RoomInfo { topic: Some("Solo testo è".into()), ..Default::default() }.shown_topic().unwrap();
        let runs = super::topic_runs(&plain);
        assert!(runs.len() == 1 && runs[0].text == "Solo testo è" && runs[0].url.is_none() && !runs[0].bold);
    }

    #[test]
    fn topic_runs_hide_raw_markdown_and_keep_plain_and_empty_unchanged() {
        let topic = matrix_engine::rich_text::topic("[sito](https://example.org) **forte** *chino*\n\n- uno\n- due\n\n1. primo\n2. secondo", None);
        let runs = super::topic_runs(&topic);
        let shown: String = runs.iter().map(|r| r.text).collect();
        for raw in ["**", "*", "](", "[sito]"] {
            assert!(!shown.contains(raw), "markdown grezzo {raw:?} in {shown:?}");
        }
        assert!(shown.contains("• uno") && shown.contains("• due") && shown.contains("1. primo") && shown.contains("2. secondo"));
        assert!(runs.iter().any(|r| r.text == "sito" && r.url.is_some()));
        assert!(runs.iter().any(|r| r.text == "forte" && r.bold) && runs.iter().any(|r| r.text == "chino" && r.italic));
        // Plain topic: one run, same text, no style (the old label's content).
        let plain = matrix_engine::RoomInfo { topic: Some("Benvenuti nella stanza".into()), ..Default::default() };
        let shown_plain = plain.shown_topic().unwrap();
        let runs = super::topic_runs(&shown_plain);
        assert!(runs.len() == 1 && runs[0].text == "Benvenuti nella stanza" && runs[0].url.is_none() && !runs[0].bold && !runs[0].italic);
        // Empty topic: nothing to draw (info::show filters it out) and no runs.
        assert!(matrix_engine::RoomInfo::default().shown_topic().is_none());
        assert!(super::topic_runs(&matrix_engine::rich_text::topic("", None)).is_empty());
    }
}

/// One member: initials, name on one line and the role badge at the right edge.
pub fn member_row(ui: &mut egui::Ui, avatars: &crate::avatar::Avatars, m: &Member, duplicate: bool, own: bool, t: &DesignTokens) -> egui::Response {
    use matrix_domain::role::MemberRole;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), crate::members::row_h()), egui::Sense::click());
    let resp = crate::metrics::clickable(resp);
    if own {
        ui.painter().rect_filled(rect, 0., rgb(t.accent).gamma_multiply(0.15));
    }
    if crate::touch_list::pressed(ui, &resp) {
        ui.painter().rect_filled(rect, 0., rgb(t.input));
    }
    let c = crate::dir::flip_pos(rect, egui::pos2(rect.left() + 28., rect.center().y));
    let initials: String = m.name.trim_start_matches('@').chars().take(2).collect::<String>().to_uppercase();
    crate::avatar::paint(ui, c, 28., rgb(matrix_desktop::AVATAR_FALLBACK), &crate::avatar::lookup(avatars, m.avatar.as_deref()), &initials, 12., rgb(t.on_accent));
    let role = crate::members::role_label(m.role);
    let ink = rgb(match m.role {
        MemberRole::Admin => t.on_accent,
        MemberRole::Moderator => t.accent,
        MemberRole::Member => t.secondary,
    });
    let label = ui.painter().layout_no_wrap(role.to_owned(), FontId::proportional(crate::metrics::get().secondary), ink);
    let pill = egui::Rect::from_center_size(egui::pos2(rect.right() - 8. - (label.size().x + 16.) / 2., rect.center().y), Vec2::new(label.size().x + 16., 20.));
    // `pill` stays the LTR one (the name's width is measured against it); `shown` is where it is painted.
    let shown = crate::dir::flip(rect, pill);
    match m.role {
        MemberRole::Admin => ui.painter().rect_filled(shown, 10., rgb(t.accent)),
        MemberRole::Moderator => ui.painter().rect_stroke(shown, 10., egui::Stroke::new(1., rgb(t.accent)), egui::StrokeKind::Inside),
        MemberRole::Member => ui.painter().rect_stroke(shown, 10., egui::Stroke::new(1., rgb(t.border)), egui::StrokeKind::Inside),
    };
    ui.painter().galley(shown.center() - label.size() / 2., label, ink);
    let width = (pill.left() - 8. - rect.left() - 52.).max(20.);
    let shown = if own { format!("{} {}", m.name, i18n::t("(you)")) } else { m.name.clone() };
    let name = crate::list::one_line(ui, &shown, 14., rgb(t.text), width);
    // A name that repeats shows the id under it, inside the same fixed height.
    let id = duplicate.then(|| crate::list::one_line(ui, &m.user_id, 12., rgb(t.secondary), width));
    let mut y = rect.center().y - (name.size().y + id.as_ref().map_or(0., |g| g.size().y)) / 2.;
    let h = name.size().y;
    ui.painter().galley(crate::dir::place(rect, egui::pos2(rect.left() + 52., y), name.size().x), name, rgb(t.text));
    y += h;
    if let Some(id) = id {
        ui.painter().galley(crate::dir::place(rect, egui::pos2(rect.left() + 52., y), id.size().x), id, rgb(t.secondary));
    }
    let label = if duplicate { format!("{shown}, {}, {role}", m.user_id) } else { format!("{shown}, {role}") };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.clone()));
    resp
}

/// Message search of the open room. `back`: a page of its own (one column), with «‹» in the field's row.
/// `calendar`: the room can be opened at a date; the button after the field sets it when pressed.
#[allow(clippy::too_many_arguments)]
pub fn search(ui: &mut egui::Ui, term: &mut String, state: &matrix_engine::operations::MessageSearchState, more_clicked: &mut bool, back: Option<&mut bool>, calendar: Option<&mut bool>, t: &DesignTokens) -> Option<matrix_engine::operations::MessageHit> {
    let mut selected = None;
    use matrix_engine::operations::MessageSearchState as S;
    ui.add_space(12.);
    ui.horizontal(|ui| {
        match back {
            Some(back) => {
                ui.add_space(4.);
                *back = crate::icons::button(ui, crate::icons::Icon::CaretLeft, false, i18n::t("Back")).clicked();
            }
            None => ui.add_space(12.),
        }
        // The button's own box is its margin, like «‹» on the other side.
        let w = ui.available_width() - if calendar.is_some() { 4. + crate::metrics::button() + ui.spacing().item_spacing.x } else { 12. };
        crate::metrics::search(ui, [w, crate::metrics::button()], term, i18n::t("Search in room"));
        if let Some(calendar) = calendar {
            *calendar = crate::icons::button(ui, crate::icons::Icon::CalendarBlank, false, i18n::t("Calendar")).clicked();
        }
    });
    ui.add_space(8.);
    match state {
        S::Idle => {}
        S::Searching { .. } => {
            ui.vertical_centered(|ui| ui.spinner());
        }
        S::NoResults { .. } => {
            ui.label(RichText::new(i18n::t("No results")).color(rgb(t.secondary)));
        }
        S::Error { .. } => {
            ui.colored_label(rgb(t.error), i18n::t("Search failed"));
        }
        S::Results { hits, more, .. } => {
            let area = egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for h in hits {
                    ui.add_space(6.);
                    let response = ui.horizontal(|ui| {
                        ui.set_min_width(ui.available_width()); // the whole row is the target, not only its text
                        ui.add_space(12.);
                        ui.with_layout(crate::dir::col(), |ui| {
                            ui.set_max_width(ui.available_width() - 12.);
                            ui.add(egui::Label::new(RichText::new(&h.sender_name).strong().size(12.).color(rgb(t.accent))).selectable(false)); // selectable labels would take the click
                            ui.add(egui::Label::new(&h.excerpt).selectable(false));
                        });
                    }).response.interact(egui::Sense::click());
                    let response = crate::metrics::clickable(response);
                    if crate::touch_list::tapped(&response) {
                        selected = Some(h.clone());
                    }
                    ui.separator();
                }
                match more {
                    matrix_engine::operations::MoreHits::Available | matrix_engine::operations::MoreHits::Failed => {
                        let label = if matches!(more, matrix_engine::operations::MoreHits::Failed) { i18n::t("Retry") } else { i18n::t("More results") };
                        if crate::touch_list::tapped(&ui.button(label)) { *more_clicked = true; }
                    }
                    matrix_engine::operations::MoreHits::Loading => { ui.spinner(); }
                    _ => {}
                }
            });
            crate::touch_list::after(ui.ctx(), &area);
        }
    }
    selected
}

#[derive(Clone, Copy)]
pub enum ProfileAction { Message, Mention, Verify, ReadReceipt, Picture }

/// Side of the picture on the member card, in points.
const PICTURE: f32 = 104.;

/// A member's card; returns the new ignore state when flipped.
pub fn card(ui: &mut egui::Ui, id: &str, status: Option<&str>, p: &matrix_engine::operations::UserProfile, rights: Option<&matrix_engine::operations::MemberRights>, load_failed: bool, failed: bool, busy: bool, dm_failed: bool, me: bool, can_verify: bool, picture: &crate::avatar::Avatar, action: &mut Option<ProfileAction>, confirm: &mut Option<&'static str>, moderation: &mut Option<matrix_engine::operations::Moderation>, close: &mut bool, copy_json: Option<&str>, who: &crate::list::AccountMark, t: &DesignTokens) -> Option<bool> {
    let mut flip = None;
    ui.add_space(16.);
    ui.horizontal(|ui| {
        ui.add_space(f32::from(crate::metrics::BAR_MARGIN));
        ui.vertical(|ui| {
            ui.set_max_width(ui.available_width() - f32::from(crate::metrics::BAR_MARGIN));
            // «Message» starts a chat from here: say with which account. Nothing to start on one's own card.
            *close |= crate::page::head_for(ui, Some(who).filter(|_| !me), "", i18n::t("Close card"), t, |_| {});
        });
    });
    ui.horizontal(|ui| {
        ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
        ui.with_layout(crate::dir::col(), |ui| {
            ui.set_max_width(ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN));
            // Telegram-like head: big picture (full size on a click), name and id centred under it.
            ui.vertical_centered(|ui| {
                let ready = matches!(picture, crate::avatar::Avatar::Ready(_));
                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(PICTURE), if ready { egui::Sense::click() } else { egui::Sense::hover() });
                crate::avatar::paint(ui, rect.center(), PICTURE, rgb(matrix_desktop::AVATAR_FALLBACK), picture, &matrix_desktop::initials(&p.name), 40., rgb(t.avatar_text));
                resp.widget_info(|| egui::WidgetInfo::labeled(if ready { egui::Role::Button } else { egui::Role::Image }, true, i18n::t("Profile picture")));
                if crate::metrics::clickable(resp).clicked() { *action = Some(ProfileAction::Picture); }
                ui.add_space(8.);
                ui.heading(&p.name);
                phrase_line(ui, status, t);
                let id_w = ui.painter().layout_no_wrap(id.to_owned(), FontId::proportional(14.), Color32::WHITE).size().x + crate::metrics::button() + ui.spacing().item_spacing.x;
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(((ui.available_width() - id_w) / 2.).max(0.));
                    ui.label(RichText::new(id).color(rgb(t.secondary)));
                    copy_button(ui, "mxid", id);
                });
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(i18n::t("Profile link"));
                copy_button(ui, "link", &format!("https://matrix.to/#/{id}"));
            });
            if let Some(json) = copy_json {
                ui.horizontal_wrapped(|ui| {
                    ui.label(i18n::t("Copy user"));
                    copy_button(ui, "user-json", json);
                });
            }
            match p.verified {
                Some(true) => ui.label(i18n::t("Verified")),
                Some(false) => ui.label(RichText::new(i18n::t("Not verified")).color(rgb(t.error))),
                None => ui.label(""),
            };
            if load_failed { ui.colored_label(rgb(t.error), i18n::t("Operation refused or unavailable")); }
            if !me {
                ui.horizontal_wrapped(|ui| {
                    if ui.button(i18n::t("Message")).clicked() { *action = Some(ProfileAction::Message); }
                    if ui.button(i18n::t("Mention")).clicked() { *action = Some(ProfileAction::Mention); }
                    if p.verified == Some(false) && ui.add_enabled(can_verify, egui::Button::new(i18n::t("Verify"))).clicked() { *action = Some(ProfileAction::Verify); }
                    if rights.is_some_and(|r| r.read_receipt.is_some()) && ui.button(i18n::t("Last read")).clicked() { *action = Some(ProfileAction::ReadReceipt); }
                });
                if dm_failed { ui.colored_label(rgb(t.error), i18n::t("Chat unavailable")); }
            }
            ui.add_space(8.);
            // No switch before the list is read: «off» would be a guess.
            if let Some(mut ignored) = p.ignored
                && crate::settings::switch(ui, i18n::t("Ignore"), &mut ignored, t)
            {
                flip = Some(ignored);
            }
            if let Some(r) = rights {
                use matrix_domain::role::MemberRole;
                use matrix_engine::operations::Moderation;
                ui.add_space(8.);
                ui.separator();
                // The role: plain text for the creator and without the power level, else only the roles the user may give.
                let roles: Vec<_> = [MemberRole::Member, MemberRole::Moderator, MemberRole::Admin].into_iter().filter(|x| *x == r.role || (!r.creator && r.levels.contains(&x.power_level()))).collect();
                ui.horizontal(|ui| {
                    if busy {
                        ui.spinner();
                    } else if roles.len() < 2 {
                        ui.label(crate::members::role_label(r.role));
                    } else {
                        for role in roles {
                            if ui.selectable_label(role == r.role, crate::members::role_label(role)).clicked() && role != r.role {
                                *moderation = Some(Moderation::SetPower(role.power_level()));
                            }
                        }
                    }
                });
                // Each destructive action asks once more before it goes out.
                let mut ask = |ui: &mut egui::Ui, key: &'static str, label: &str, action: Moderation| {
                    let label = if *confirm == Some(key) { i18n::t("Confirm") } else { label };
                    if ui.button(RichText::new(label).color(rgb(t.error))).clicked() {
                        if *confirm == Some(key) {
                            *moderation = Some(action);
                            *confirm = None;
                        } else {
                            *confirm = Some(key);
                        }
                    }
                };
                if r.kick {
                    ask(ui, "kick", i18n::t("Kick"), Moderation::Kick);
                }
                if r.ban {
                    ask(ui, "ban", i18n::t("Ban"), Moderation::Ban);
                }
                if !r.recent.is_empty() {
                    ask(ui, "redact", &i18n::plural(r.recent.len() as u64, "Delete {n} message", "Delete {n} messages"), Moderation::RedactMessages(r.recent.clone()));
                }
                if failed {
                    ui.colored_label(rgb(t.error), i18n::t("Failed"));
                }
            }
        });
    });
    flip
}

/// Developer mode: what «Copy user» puts on the clipboard, from what the card already holds (no request, no keys or messages).
/// `None` with the developer switch off: the card then has no «Copy user».
pub fn user_copy(developer: bool, id: &str, p: Option<&matrix_engine::operations::UserProfile>, rights: Option<&matrix_engine::operations::MemberRights>, presence: Option<matrix_engine::presence::Presence>) -> Option<String> {
    p.filter(|_| developer).map(|p| user_json(id, p, rights, presence))
}

pub fn user_json(id: &str, p: &matrix_engine::operations::UserProfile, rights: Option<&matrix_engine::operations::MemberRights>, presence: Option<matrix_engine::presence::Presence>) -> String {
    use matrix_engine::presence::Presence;
    let presence = presence.map(|x| match x {
        Presence::Online => serde_json::json!({ "state": "online" }),
        Presence::Unavailable(at) => serde_json::json!({ "state": "unavailable", "last_active_ms": at }),
        Presence::LastSeen(at) => serde_json::json!({ "state": "offline", "last_active_ms": at }),
    });
    let power_level = rights.and_then(|r| r.level);
    serde_json::to_string_pretty(&serde_json::json!({
        "user_id": id, "display_name": p.name, "avatar": p.avatar, "power_level": power_level,
        "presence": presence, "verified": p.verified, "ignored": p.ignored,
    })).unwrap_or_default()
}

/// What the thread drawer asks of the session this frame.
#[derive(Default)]
pub struct ThreadOut {
    pub follow: Option<bool>,
    pub send: Option<String>,
    pub voice: Option<crate::composer::VoiceAct>,
    pub picked: Vec<std::path::PathBuf>,
    pub attach: crate::attach::Acts,
    pub pasted: Option<crate::composer::Pasted>,
    pub save: Option<(matrix_domain::EventId, String)>,
}

/// Thread drawer: title bar, the root and its replies as the room's own bubbles (gathered at the bottom), and the room's composer bar.
/// The bars keep the panel's colour, the messages lie on the chat background. `recording` = seconds of the note being recorded here.
/// Vertical padding of the thread bar: it is as tall as a drawer's title bar when the buttons are touch-sized (44), 10 on desktop as before.
fn thread_head_pad(button: f32) -> i8 {
    ((crate::rail::HEAD - button) / 2.).clamp(0., 10.) as i8
}

pub fn thread(ui: &mut egui::Ui, th: &mut crate::session::ThreadState, pictures: &crate::timeline::Pictures, avatars: &crate::timeline::Avatars, members: u64, recording: Option<u64>, stickers: &mut crate::stickers::Panel, acts: &mut crate::timeline::Acts, close: &mut bool, t: &DesignTokens, jump: Option<usize>) -> ThreadOut {
    let mut out = ThreadOut::default();
    crate::layout_boxes::mark(ui, ui.max_rect(), crate::layout_boxes::Kind::Panel);
    egui::Panel::top("thread-head").show_separator_line(false).frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, thread_head_pad(crate::metrics::button())))).show_inside(ui, |ui| crate::dir::scope(ui, |ui| {
        *close |= crate::page::head(ui, i18n::t("Thread"), i18n::t("Close thread"), t, |ui| {
            if let Some(on) = th.following && ui.button(i18n::t(if on { "Unfollow thread" } else { "Follow thread" })).clicked() {
                out.follow = Some(!on);
            }
        });
    }));
    egui::Panel::bottom("thread-input").show_separator_line(false).frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 4))).show_inside(ui, |ui| crate::dir::scope(ui, |ui| {
        if let Some((id, name)) = &th.reply_to {
            let title = if name.is_empty() { i18n::t_ctx("banner", "Reply").to_owned() } else { i18n::t("Reply to {name}").replace("{name}", name) };
            let line = th.history.as_ref().and_then(|h| h.row(id)).map(crate::composer::quote_line).unwrap_or_default();
            if crate::composer::quote_bar(ui, &title, &line, t) { th.reply_to = None; }
        }
        let mut poll = false;
        out.send = crate::composer::show(ui, crate::composer::THREAD, &mut th.draft, crate::composer::Mode::Send, th.attachment.as_mut(), &mut out.attach, &mut poll, &mut out.picked, &mut out.pasted, recording, &mut out.voice, &[], &mut Vec::new(), Some((stickers, avatars)), t);
    }));
    th.tail_visible = false;
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(rgb(t.thread_background))).show_inside(ui, |ui| crate::dir::scope(ui, |ui| {
        let Some(history) = th.history.as_ref().filter(|_| th.loaded || !th.failed) else {
            ui.add_space(16.);
            if th.failed {
                ui.vertical_centered(|ui| ui.colored_label(rgb(t.error), i18n::t("Thread unavailable")));
            } else {
                ui.vertical_centered(|ui| ui.spinner());
            }
            return;
        };
        let top = ui.max_rect().center_top();
        let head = th.head();
        let (first, _, menu, save, _) = ui.push_id(("thread", th.root.as_str()), |ui| crate::timeline::show(ui, 0, history.events(), history, &mut th.heights, pictures, avatars, acts, members, &Default::default(), t, jump, Some(head))).inner;
        // The finger that opened the reply menu must not also activate the file on release.
        if crate::mobile::touch() && (th.menu.is_some() || acts.held.is_some()) {
            acts.open_file = None;
            acts.share_file = None;
            acts.fetch = None;
            acts.cancel_transfer = false;
        } else {
            out.save = save;
        }
        let opened = menu.and_then(|(id, pos)| match id.id { matrix_domain::TimelineId::Server(id) => Some((id, pos)), _ => None });
        if let Some((id, pos)) = th.menu.clone().filter(|_| opened.is_none()) {
            use crate::touch_menu::{self, Action};
            let row = history.row(&id);
            let file = touch_menu::file(row);
            let (action, dismiss) = if crate::mobile::touch() {
                let mut items = vec![(Action::Reply, false)];
                if let Some((_, name)) = file {
                    items.extend(touch_menu::file_actions(name).map(|a| (a, false)));
                }
                // The backdrop only dismisses on its own click, not the release of the opening hold.
                let menu = egui::Modal::new(egui::Id::new("thread-touch-menu")).frame(egui::Frame::popup(ui.style()).fill(rgb(t.surface))).show(ui.ctx(), |ui| crate::dir::scope(ui, |ui| {
                    ui.set_width(touch_menu::width(ui, &items));
                    touch_menu::body(ui, &items, &[], avatars, touch_menu::ROW, t)
                }));
                (menu.inner, menu.should_close())
            } else {
                let reply = egui::Area::new(egui::Id::new("thread-menu")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| egui::Frame::popup(ui.style()).fill(rgb(t.surface)).show(ui, |ui| ui.button(i18n::t("Reply")).clicked()).inner).inner;
                (reply.then_some(Action::Reply), ui.input(|i| i.pointer.any_click() || i.key_pressed(egui::Key::Escape)))
            };
            match (action, file) {
                (Some(Action::Reply), _) => {
                    let name = row.and_then(|e| e.sender.as_ref()).map(|s| s.name.clone().unwrap_or_else(|| s.id.clone())).unwrap_or_default();
                    th.reply_to = Some((id, name));
                }
                (Some(Action::Share), Some((event, name))) => acts.share_file = Some((event.clone(), name.to_owned())),
                (Some(Action::Save), Some((event, name))) => out.save = Some((event.clone(), name.to_owned())),
                _ => {}
            }
            if action.is_some() || dismiss { th.menu = None; }
        }
        if opened.is_some() {
            th.menu = opened;
            if crate::mobile::touch() { ui.ctx().request_repaint(); }
        }
        th.tail_visible = th.heights.at_bottom;
        th.scrolled(first);
        if th.growing.is_some() || !th.loaded {
            // Over the list, not in it: the rows do not move when it comes and goes.
            ui.put(egui::Rect::from_center_size(top + Vec2::new(0., 16.), Vec2::splat(16.)), egui::Spinner::new().size(16.));
        }
    }));
    out
}

/// How long the copy button shows the check.
const COPIED_FOR: f64 = 1.5;

/// The icon a copy button shows `now` (egui time, seconds) after a click at `click`; `None` = never clicked.
fn copy_icon_at(click: Option<f64>, now: f64) -> crate::icons::Icon {
    match click {
        Some(t) if (0. ..COPIED_FOR).contains(&(now - t)) => crate::icons::Icon::Check,
        _ => crate::icons::Icon::Copy,
    }
}

/// The one copy button: a click runs `copy` and turns the icon into a check in the accent colour for `COPIED_FOR`.
/// `id` must be unique among the copy buttons of the same parent; the screen-reader name is «Copied» meanwhile.
pub fn copy_button_with(ui: &mut egui::Ui, id: &str, label: &str, copy: impl FnOnce(&egui::Context)) -> egui::Response {
    let id = ui.scope_id().with(("copy-button", id));
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(crate::metrics::button()), egui::Sense::hover());
    let ctx = ui.ctx().clone();
    let now = ctx.input(|i| i.time);
    let mut click: Option<f64> = ctx.data(|d| d.get_temp(id));
    let icon = copy_icon_at(click, now);
    let done = icon == crate::icons::Icon::Check;
    let accent = done.then(|| ui.visuals().hyperlink_color);
    let resp = crate::icons::button_ink(ui, rect, id, icon, false, crate::metrics::get().icon, if done { i18n::t("Copied") } else { label }, accent, true, true, 1.);
    if resp.clicked() {
        crate::touch_menu::note_copy();
        copy(&ctx);
        crate::mobile::haptic_tick();
        click = Some(now);
        ctx.data_mut(|d| d.insert_temp(id, now));
    }
    // Repaints only while the check shows, and once more when it is due to go.
    if copy_icon_at(click, now) == crate::icons::Icon::Check {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(COPIED_FOR - (now - click.unwrap_or(now))));
    }
    resp
}

/// A copy button that puts `text` on the clipboard.
pub fn copy_button(ui: &mut egui::Ui, id: &str, text: &str) {
    copy_button_lazy(ui, id, i18n::t("Copy"), || text.to_owned());
}

/// `copy_button` with its own screen-reader `label`, whose text is built only when the button is clicked.
pub fn copy_button_lazy(ui: &mut egui::Ui, id: &str, label: &str, text: impl FnOnce() -> String) {
    copy_button_with(ui, id, label, |ctx| ctx.copy_text(text()));
}

/// What the panel needs for the room's addresses and what the user did with them this frame.
pub struct AliasView<'a> {
    pub data: Option<&'a matrix_engine::alias::RoomAliases>,
    pub error: Option<&'static str>,
    pub input: &'a mut String,
    pub action: Option<matrix_engine::alias::AliasAction>,
}

fn alias_wrap(width: f32, server: f32, button: f32, gap: f32) -> bool {
    width < server + button * 3. + gap * 2.
}

fn addresses(ui: &mut egui::Ui, view: &mut AliasView, t: &DesignTokens) {
    use matrix_engine::alias::AliasAction;
    let Some(data) = view.data else { return };
    // Main first, then the other published ones, then the local ones that are not published.
    let mut list: Vec<String> = data.canonical.main.iter().cloned().collect();
    for a in data.canonical.alts.iter().chain(&data.local) {
        if !list.contains(a) {
            list.push(a.clone());
        }
    }
    if list.is_empty() && !data.can_edit_aliases {
        return;
    }
    ui.add_space(8.);
    ui.horizontal(|ui| {
        ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
        ui.with_layout(crate::dir::col(), |ui| {
            ui.set_max_width(ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN));
            ui.label(RichText::new(i18n::t("Addresses")).strong());
            for alias in &list {
                // Own id scope per address: the icon buttons derive their ids from the parent scope and their label.
                ui.push_id(alias, |ui| {
                    ui.horizontal(|ui| {
                        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                            copy_button(ui, "alias", alias);
                            if data.can_edit_aliases && crate::info::close_icon(ui, i18n::t("Remove address")).clicked() {
                                view.action = Some(AliasAction::Remove { alias: alias.clone() });
                            }
                            if data.canonical.main.as_deref() == Some(alias) {
                                ui.label(RichText::new(i18n::t("main")).size(crate::metrics::get().secondary).color(rgb(t.secondary)));
                            } else if data.can_edit_aliases && ui.add(egui::Button::new(i18n::t("Main")).min_size(Vec2::splat(crate::metrics::button()))).clicked() {
                                view.action = Some(AliasAction::SetCanonical { alias: alias.clone() });
                            }
                            // The address takes what is left and wraps at any character (aliases have no spaces): never cut.
                            ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(alias).wrap_mode(egui::TextWrapMode::Wrap));
                            });
                        });
                    });
                });
            }
            if data.can_edit_aliases {
                let server = format!(":{}", data.server);
                let font = egui::TextStyle::Body.resolve(ui.style());
                let server_width = ui.fonts_mut(|fonts| fonts.layout_no_wrap(server.clone(), font, rgb(t.secondary)).size().x);
                let available = ui.available_width();
                let gap = ui.spacing().item_spacing.x;
                let button = crate::metrics::button();
                let wrap = alias_wrap(available, server_width, button, gap);
                if wrap {
                    ui.add(crate::metrics::line(view.input).raw_input(true).desired_width(available).hint_text(i18n::t("name")));
                }
                ui.horizontal(|ui| {
                    if wrap {
                        let indent = (available - server_width - button - gap * 2.).max(0.);
                        if indent > 0. { ui.add_space(indent); }
                    } else {
                        ui.add(crate::metrics::line(view.input).raw_input(true).desired_width((available - server_width - button - gap * 2.).max(0.)).hint_text(i18n::t("name")));
                    }
                    ui.label(RichText::new(server).color(rgb(t.secondary)));
                    if crate::icons::button(ui, crate::icons::Icon::Plus, false, i18n::t("Add")).on_hover_text(i18n::t("Add")).clicked() && !view.input.trim().is_empty() {
                        view.action = Some(AliasAction::Add { local: view.input.trim().to_owned(), make_canonical: None });
                        view.input.clear();
                    }
                });
            }
            if let Some(e) = view.error {
                ui.colored_label(rgb(t.error), e);
            }
        });
    });
    ui.add_space(4.);
}

/// The small close button; `label` is its screen-reader name.
pub fn close_icon(ui: &mut egui::Ui, label: &str) -> egui::Response {
    // Not `icons::button`: its id is the same in twin rows, and two bars with an X can be on screen at once.
    let (rect, slot) = ui.allocate_exact_size(egui::Vec2::splat(crate::metrics::button()), egui::Sense::hover());
    crate::icons::button_at(ui, rect, slot.id.with(label), crate::icons::Icon::X, false, crate::metrics::get().icon, label, None, true, 1.)
}

#[cfg(test)]
mod copy_button_tests {
    use super::*;
    use crate::icons::Icon;
    use std::{cell::Cell, collections::HashMap};

    #[test]
    fn check_shows_for_a_second_and_a_half_after_the_click() {
        assert_eq!(copy_icon_at(None, 10.), Icon::Copy);
        assert_eq!(copy_icon_at(Some(10.), 10.), Icon::Check);
        assert_eq!(copy_icon_at(Some(10.), 11.49), Icon::Check);
        assert_eq!(copy_icon_at(Some(10.), 11.5), Icon::Copy);
        // A click time in the future (clock reset) must not leave the check on.
        assert_eq!(copy_icon_at(Some(10.), 9.), Icon::Copy);
    }

    /// Two copy buttons («a», «b») side by side on a headless egui context, driven through the real `copy_button_with`.
    /// What is on screen is read back from the frame: the icon glyphs painted and the screen-reader name of each button.
    struct Rig {
        ctx: egui::Context,
        time: f64,
        rects: Vec<(egui::Id, egui::Rect)>,
        names: HashMap<egui::accesskit::NodeId, String>,
        copies: Cell<[u32; 2]>,
        glyphs: String,
        /// Ink of each painted glyph, in layout order.
        inks: Vec<egui::Color32>,
        /// How soon the last frame asked to be painted again (`ZERO` = at once).
        repaint_in: std::time::Duration,
    }

    impl Rig {
        fn new() -> Self {
            let ctx = crate::icons::test_context();
            ctx.enable_accesskit();
            let mut rig = Rig { ctx, time: 100., rects: Vec::new(), names: HashMap::new(), copies: Cell::new([0; 2]), glyphs: String::new(), inks: Vec::new(), repaint_in: std::time::Duration::MAX };
            rig.frame(vec![]);
            rig.frame(vec![]);
            rig
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 100.))), events, time: Some(self.time), ..Default::default() };
            let (rects, copies) = (&mut self.rects, &self.copies);
            let mut out = self.ctx.run_ui(raw, |ui| {
                rects.clear();
                ui.horizontal(|ui| {
                    for (i, id) in ["a", "b"].into_iter().enumerate() {
                        let r = copy_button_with(ui, id, "Copy", |_| { let mut c = copies.get(); c[i] += 1; copies.set(c) });
                        rects.push((r.id, r.rect));
                    }
                });
            });
            out.textures_delta.clear();
            self.repaint_in = out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap_or(std::time::Duration::MAX);
            self.glyphs = out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) => Some(t.galley.text().to_owned()), _ => None }).collect();
            self.inks = out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) => Some(t.galley.job.sections[0].format.color).map(|c| if c == egui::Color32::PLACEHOLDER { t.fallback_color } else { c }), _ => None }).collect();
            for (id, node) in out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes) {
                self.names.insert(id, node.label().unwrap_or_default().to_owned());
            }
        }

        fn click(&mut self, button: usize) {
            let pos = self.rects[button].1.center();
            let btn = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![btn(true)]);
            self.frame(vec![btn(false)]);
            // The frame of the click still paints the old icon: it has to ask for the next one at once, or the check would wait for more input.
            assert_eq!(self.repaint_in, std::time::Duration::ZERO, "no immediate repaint after the click");
            self.frame(vec![]);
        }

        fn advance(&mut self, secs: f64) {
            self.time += secs;
            self.frame(vec![]);
        }

        fn icon(&self, button: usize) -> Icon {
            // Each button paints exactly one icon glyph, in layout order.
            let glyphs: Vec<char> = self.glyphs.chars().collect();
            assert_eq!(glyphs.len(), 2, "expected two icon glyphs, got {:?}", self.glyphs);
            [Icon::Copy, Icon::Check].into_iter().find(|i| i.ch() == glyphs[button]).expect("a copy or check glyph")
        }

        fn name(&self, button: usize) -> &str {
            &self.names[&self.rects[button].0.accesskit_id()]
        }
    }

    #[test]
    fn idle_buttons_show_copy() {
        let mut rig = Rig::new();
        rig.advance(5.);
        assert!(rig.repaint_in > std::time::Duration::from_secs(1), "an idle copy button must not ask for repaints: {:?}", rig.repaint_in);
        assert_eq!((rig.icon(0), rig.icon(1)), (Icon::Copy, Icon::Copy));
        assert_eq!(rig.copies.get(), [0, 0]);
    }

    #[test]
    fn click_copies_once_and_shows_check() {
        let mut rig = Rig::new();
        rig.click(0);
        assert_eq!(rig.copies.get(), [1, 0]);
        assert_eq!(rig.icon(0), Icon::Check);
    }

    #[test]
    fn check_goes_back_to_copy_after_one_and_a_half_seconds() {
        let mut rig = Rig::new();
        rig.click(0);
        rig.advance(1.0);
        assert_eq!(rig.icon(0), Icon::Check, "still inside the feedback window");
        rig.advance(0.6);
        assert_eq!(rig.icon(0), Icon::Copy, "1.6 s after the click");
        assert!(rig.repaint_in > std::time::Duration::from_secs(1), "no repaint requested once the check is gone: {:?}", rig.repaint_in);
        assert_eq!(rig.copies.get(), [1, 0], "waiting must not copy again");
    }

    #[test]
    fn check_is_accent_even_with_the_pointer_still_on_the_button() {
        let mut rig = Rig::new();
        let accent = rig.ctx.global_style().visuals.hyperlink_color;
        rig.click(0); // the pointer stays on button 0
        assert_eq!(rig.icon(0), Icon::Check);
        assert_eq!(rig.inks[0], accent, "check under the pointer");
        assert_ne!(rig.inks[1], accent, "the other button is not accent");
        rig.advance(1.6);
        assert_ne!(rig.inks[0], accent, "back to the copy icon: hover colour again");
    }

    #[test]
    fn buttons_with_different_ids_are_independent() {
        let mut rig = Rig::new();
        rig.click(0);
        assert_eq!((rig.icon(0), rig.icon(1)), (Icon::Check, Icon::Copy));
        rig.advance(1.0);
        rig.click(1);
        assert_eq!((rig.icon(0), rig.icon(1)), (Icon::Check, Icon::Check));
        assert_eq!(rig.copies.get(), [1, 1]);
        // The first one expires on its own clock, the second keeps its check.
        rig.advance(0.6);
        assert_eq!((rig.icon(0), rig.icon(1)), (Icon::Copy, Icon::Check));
        rig.advance(1.0);
        assert_eq!((rig.icon(0), rig.icon(1)), (Icon::Copy, Icon::Copy));
    }

    #[test]
    fn a_second_click_restarts_the_feedback() {
        let mut rig = Rig::new();
        rig.click(0);
        rig.advance(1.2);
        rig.click(0);
        rig.advance(1.2);
        assert_eq!(rig.icon(0), Icon::Check, "2.4 s after the first click but 1.2 s after the second");
        assert_eq!(rig.copies.get(), [2, 0]);
    }

    #[test]
    fn screen_reader_name_is_copied_only_during_the_feedback() {
        let mut rig = Rig::new();
        assert_eq!((rig.name(0), rig.name(1)), ("Copy", "Copy"));
        rig.click(0);
        assert_eq!((rig.name(0), rig.name(1)), (i18n::t("Copied"), "Copy"));
        rig.advance(1.6);
        assert_eq!((rig.name(0), rig.name(1)), ("Copy", "Copy"));
    }

    #[test]
    fn user_json_has_the_card_fields_and_nothing_secret() {
        let p = matrix_engine::operations::UserProfile { user_id: "@a:t".into(), name: "Ann".into(), avatar: Some("mxc://t/x".into()), verified: Some(true), ignored: Some(false) };
        let r = matrix_engine::operations::MemberRights { role: matrix_domain::role::MemberRole::Moderator, level: Some(75), ..Default::default() };
        let v: serde_json::Value = serde_json::from_str(&user_json("@a:t", &p, Some(&r), Some(matrix_engine::presence::Presence::Online))).unwrap();
        assert_eq!((v["user_id"].as_str(), v["display_name"].as_str(), v["avatar"].as_str()), (Some("@a:t"), Some("Ann"), Some("mxc://t/x")));
        assert_eq!((v["power_level"].as_i64(), v["presence"]["state"].as_str()), (Some(75), Some("online")));
        let v: serde_json::Value = serde_json::from_str(&user_json("@a:t", &p, None, None)).unwrap();
        assert!(v["power_level"].is_null() && v["presence"].is_null());
        assert_eq!(v.as_object().unwrap().len(), 7);
    }

    /// Every copy button goes through `copy_button`/`copy_button_with`: outside the helper, `Icon::Copy` and `.copy_text(`
    /// appear only the expected number of times (checked by hand, see the notes):
    /// - info.rs: the helper itself (1 + 1);
    /// - secret_clip.rs: the clipboard write with the timed wipe, called by the helper's closure (recovery key);
    /// - touch_menu.rs: the long-press menu entries «Copy» and «Copy JSON source», which close the menu (2 + 1, both through `copy_message`);
    /// - main.rs: the text button «Copy link» of a modal that closes (0 + 1);
    /// - stickers.rs: the text button «Copy link» of a shared sticker pack, a labelled button with no icon swap (0 + 1).
    #[test]
    fn no_copy_button_bypasses_the_helper() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/bin/gnobbi");
        // file -> (Icon::Copy, .copy_text() occurrences)
        let expected: HashMap<&str, (usize, usize)> = HashMap::from([("info.rs", (1, 1)), ("secret_clip.rs", (0, 3)), ("touch_menu.rs", (2, 1)), ("main.rs", (0, 1)), ("stickers.rs", (0, 1))]);
        let mut stack = vec![dir.clone()];
        let mut seen = 0;
        let mut offenders = Vec::new();
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().path()) {
                if e.is_dir() {
                    stack.push(e);
                } else if e.extension().is_some_and(|x| x == "rs") {
                    seen += 1;
                    let name = e.strip_prefix(&dir).unwrap().to_string_lossy().into_owned();
                    let text = std::fs::read_to_string(&e).unwrap();
                    // This file's own test text is cut off.
                    let text = text.split("mod copy_button_tests").next().unwrap();
                    if text.contains("copy_icon(") {
                        offenders.push(format!("{name}: copy_icon"));
                    }
                    let found = (text.matches("Icon::Copy").count(), text.matches(".copy_text(").count());
                    let want = expected.get(name.as_str()).copied().unwrap_or((0, 0));
                    if found != want {
                        offenders.push(format!("{name}: Icon::Copy / copy_text {found:?}, expected {want:?}"));
                    }
                }
            }
        }
        assert!(seen > 20, "the scan found only {seen} files");
        assert!(offenders.is_empty(), "copy buttons outside the helper: {offenders:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::{EventId, TimelineId};

    fn pdf_thread() -> crate::session::ThreadState {
        let mut file = crate::timeline::test_media("$file:fixture.invalid", matrix_engine::history::MediaKind::File, "File", Some(1024));
        file.attachment_name = Some("relazione.pdf".into());
        let root = EventId::new("$root:fixture.invalid");
        file.thread_root = Some(root.clone());
        file.sender = Some(matrix_engine::history::HistorySender::new("@x:fixture.invalid", None));
        let history = matrix_desktop::DemoHistory::seeded(file.id.scope.clone(), file);
        let mut th = crate::session::ThreadState::open(root, Some(history));
        th.loaded = true;
        th
    }

    fn pdf_id(th: &crate::session::ThreadState) -> EventId {
        let TimelineId::Server(id) = &th.history.as_ref().unwrap().events()[0].id.id else { unreachable!() };
        id.clone()
    }

    #[test]
    fn thread_can_save_an_openable_pdf_reply_on_desktop() {
        let mut th = pdf_thread();
        let id = pdf_id(&th);
        let mut click = |label, saved: bool| {
            let mut clicked = None;
            crate::media_cards::probe::press(egui::vec2(320., 460.), Some(label), |ui| {
                let mut acts = crate::timeline::Acts { saved: saved.then(|| id.clone()).into_iter().collect(), ..Default::default() };
                let out = thread(ui, &mut th, &Default::default(), &Default::default(), 2, None, &mut Default::default(), &mut acts, &mut false, &matrix_desktop::LIGHT, None);
                clicked = Some((out, acts));
            });
            clicked.unwrap()
        };
        let (out, acts) = click("Save", false);
        assert_eq!(out.save, Some((id.clone(), "relazione.pdf".into())));
        assert!(acts.open_file.is_none());

        let (out, acts) = click("Show in folder", true);
        assert_eq!(acts.reveal_file, Some(id.clone()));
        assert!(acts.open_file.is_none() && out.save.is_none());

        let (out, acts) = click("Open", false);
        assert_eq!(acts.open_file, Some((id, "relazione.pdf".into())));
        assert!(out.save.is_none());
    }

    #[test]
    fn thread_bar_is_a_drawer_title_bar_on_a_phone_and_unchanged_on_desktop() {
        let close_y = || {
            let mut th = pdf_thread();
            let bounds = crate::media_cards::probe::bounds(egui::vec2(436., 460.), |ui| {
                thread(ui, &mut th, &Default::default(), &Default::default(), 2, None, &mut Default::default(), &mut Default::default(), &mut false, &matrix_desktop::LIGHT, None);
            });
            // One column: «‹» (named «Back»); wide: the X.
            bounds.iter().find(|(_, name, _)| name == "Close thread" || name == "Back").map(|(_, _, r)| r.center().y).expect("close button")
        };
        let desktop = close_y();
        crate::mobile::FORCE_TOUCH.set(true);
        let phone = close_y();
        crate::mobile::FORCE_TOUCH.set(false);
        // The close button is centred in the bar, which starts at the top of the panel.
        assert_eq!(phone * 2., crate::rail::HEAD, "phone bar height");
        assert_eq!(desktop * 2., 52., "desktop bar height");
    }

    #[test]
    fn touch_thread_file_menu_survives_release_and_targets_the_reply() {
        crate::mobile::FORCE_TOUCH.set(true);
        for choice in ["Share", "Save", "Reply"] {
            choose_thread_file_action(choice);
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    fn choose_thread_file_action(choice: &str) {
        use egui::{Event, Pos2, accesskit::Role};
        let named_button = |update: Option<egui::accesskit::TreeUpdate>, name| {
            update.into_iter().flat_map(|u| u.nodes).find_map(|(_, node)| {
                let b = node.bounds()?;
                (node.role() == Role::Button && node.label() == Some(name))
                    .then(|| egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32))
            })
        };
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let mut th = pdf_thread();
        let id = pdf_id(&th);
        let mut frame = |time, events| {
            let mut acts = crate::timeline::Acts::default();
            let mut out = ThreadOut::default();
            let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(320., 460.))), time: Some(time), events, ..Default::default() }, |ui| {
                out = thread(ui, &mut th, &Default::default(), &Default::default(), 2, None, &mut Default::default(), &mut acts, &mut false, &matrix_desktop::LIGHT, None);
            });
            output.textures_delta.clear();
            (acts, out.save, th.menu.as_ref().map(|(id, _)| id.clone()), th.reply_to.clone(), output.platform_output.accesskit_update)
        };
        let mut pos = None;
        for i in 0..6 {
            let update = frame(f64::from(i) / 60., vec![]).4;
            pos = named_button(update, "Open, relazione.pdf").or(pos);
        }
        let pos = pos.expect("file card");
        let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        frame(0.1, vec![Event::PointerMoved(pos)]);
        frame(0.12, vec![button(pos, true)]);
        assert_eq!(frame(0.50, vec![]).2, Some(id.clone()), "hold opens the reply menu");
        frame(0.51, vec![]);
        let (acts, save, menu, reply, update) = frame(0.52, vec![button(pos, false), Event::PointerGone]);
        assert!(acts.open_file.is_none() && acts.share_file.is_none() && acts.fetch.is_none() && !acts.cancel_transfer && save.is_none() && reply.is_none(), "release must not activate any action");
        assert_eq!(menu, Some(id.clone()), "menu must survive the opening release");
        let at = named_button(frame(0.53, vec![]).4, choice).or_else(|| named_button(update, choice)).expect(choice);
        frame(0.7, vec![Event::PointerMoved(at), button(at, true)]);
        let (acts, save, menu, reply, _) = frame(0.71, vec![button(at, false), Event::PointerGone]);
        assert!(menu.is_none());
        let file = (id.clone(), "relazione.pdf".into());
        assert_eq!(acts.share_file, (choice == "Share").then(|| file.clone()));
        assert!(acts.open_file.is_none(), "the menu never opens in place: {choice}");
        assert_eq!(save, (choice == "Save").then_some(file));
        assert_eq!(reply.map(|(id, _)| id), (choice == "Reply").then_some(id));
    }

    /// Clicks the centre of the on-screen text named `at` in the real room search panel; what the panel reports as chosen.
    fn click_text(at: &str) -> Option<String> {
        let hit = |id: &str| matrix_engine::operations::MessageHit {
            room_id: "!r:t.invalid".into(), event_id: id.into(), sender: "@a:t.invalid".into(), sender_name: "Anna".into(),
            ts: 0, excerpt: format!("testo di {id}"), matches: vec![], thread_root: None,
        };
        let state = matrix_engine::operations::MessageSearchState::Results { term: "testo".into(), source: matrix_engine::operations::MessageSource::Server, hits: vec![hit("$one"), hit("$two")], more: matrix_engine::operations::MoreHits::None, partial: false };
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let (mut pos, mut chosen, mut term) = (None, None, String::new());
        for step in 0..8 {
            let events = match (step, pos) {
                (4, Some(p)) => vec![egui::Event::PointerMoved(p)],
                (5, Some(p)) => vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }],
                (6, Some(p)) => vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }],
                _ => vec![],
            };
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 500.))), time: Some(step as f64 * 0.05), events, ..Default::default() };
            let mut frame = ctx.run_ui(raw, |ui| {
                if let Some(h) = search(ui, &mut term, &state, &mut false, None, None, &matrix_desktop::LIGHT) { chosen = Some(h.event_id); }
            });
            frame.textures_delta.clear();
            if step == 2 {
                let nodes = frame.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes);
                pos = nodes.filter(|(_, n)| n.label().or(n.value()) == Some(at)).find_map(|(_, n)| n.bounds()).map(|b| egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32));
                assert!(pos.is_some(), "no text {at:?} on screen");
            }
        }
        chosen
    }

    #[test]
    fn room_search_result_opens_when_its_text_is_clicked() {
        assert_eq!(click_text("testo di $two").as_deref(), Some("$two"), "preview text");
        assert_eq!(click_text("Anna").as_deref(), Some("$one"), "sender name");
    }
}

/// Developer mode: «Copy room state» and «Copy user» exist only with the switch on, and what «Copy user» copies.
#[cfg(test)]
mod developer_tests {
    use matrix_engine::operations::{MemberRights, UserProfile};
    use eframe::egui;
    use matrix_engine::presence::Presence;

    /// Every text the real room panel (`show`) and member card (`card`) paint with the switch `on`.
    fn painted(on: bool) -> String {
        let room = matrix_desktop::SidebarRoom { scope: matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!a:x") }, name: "a".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
        let profile = UserProfile { user_id: "@a:t".into(), name: "Ann".into(), avatar: None, verified: None, ignored: Some(false) };
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let cache = matrix_engine::room_cache::RoomCache { in_memory: 7, on_disk: 41, ..Default::default() };
        let ctx = crate::icons::test_context();
        let json = super::user_copy(on, "@a:t", Some(&profile), None, None);
        let mut texts = Vec::new();
        for (panel, tall) in [(true, 900.), (false, 900.)] {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., tall))), ..Default::default() }, |ui| {
                if panel {
                    let (mut status, mut input) = (Default::default(), String::new());
                    let mut view = super::AliasView { data: None, error: None, input: &mut input, action: None };
                    super::show(ui, &room, None, false, None, None, "@me:t", None, &mut view, (&mut status, 0), false, on.then_some(Some(&cache)), &Default::default(), None, &tokens);
                } else {
                    let (mut action, mut confirm, mut moderation, mut close) = (None, None, None, false);
                    super::card(ui, "@a:t", None, &profile, None, false, false, false, false, false, false, &crate::avatar::Avatar::Missing, &mut action, &mut confirm, &mut moderation, &mut close, json.as_deref(), &crate::list::AccountMark::test("Marta"), &tokens);
                }
            });
            out.textures_delta.clear();
            texts.extend(out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_owned()) } else { None }));
        }
        texts.join("|")
    }

    /// The member card and the info panel paint the phrase as one plain truncated line: a long one with a URL never
    /// wraps, never becomes a link and leaves the panel its width.
    #[test]
    fn a_long_phrase_is_one_truncated_plain_line() {
        let phrase = format!("👨‍👩‍👧 https://example.com/{}", "x".repeat(200));
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let profile = matrix_engine::operations::UserProfile { user_id: "@a:t".into(), name: "Ada".into(), avatar: None, verified: None, ignored: None };
        let room = matrix_desktop::SidebarRoom { scope: matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:t") }, name: "Ada".into(), initials: String::new(), preview: String::new(), time: "", color: 0, unread: 0, info: Default::default() };
        for panel in [false, true] {
            let ctx = crate::icons::test_context();
            let mut rows = Vec::new();
            for _ in 0..3 {
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 900.))), ..Default::default() }, |ui| {
                    if panel {
                        let (mut status, mut input) = (Default::default(), String::new());
                        let mut view = super::AliasView { data: None, error: None, input: &mut input, action: None };
                        super::show(ui, &room, None, false, None, None, "@me:t", Some(&phrase), &mut view, (&mut status, 0), false, None, &Default::default(), None, &tokens);
                    } else {
                        let (mut action, mut confirm, mut moderation, mut close) = (None, None, None, false);
                        super::card(ui, "@a:t", Some(&phrase), &profile, None, false, false, false, false, false, false, &crate::avatar::Avatar::Missing, &mut action, &mut confirm, &mut moderation, &mut close, None, &crate::list::AccountMark::test("Marta"), &tokens);
                    }
                });
                out.textures_delta.clear();
                rows = out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) if t.galley.text().contains("example.com") => Some((t.galley.rows.len(), t.galley.elided, t.galley.rect.width())), _ => None }).collect();
            }
            assert!(matches!(rows[..], [(1, true, w)] if w <= 300.), "panel {panel}: {rows:?}");
        }
    }

    #[test]
    fn copy_room_state_and_copy_user_appear_only_with_the_switch_on() {
        let (on, off) = (painted(true), painted(false));
        for label in ["Copy room state", "Copy user"] {
            assert!(on.contains(label), "{label} missing with the switch on: {on}");
            assert!(!off.contains(label), "{label} shown with the switch off: {off}");
        }
    }

    #[test]
    fn a_card_with_a_failed_read_shows_one_line_and_no_unknown_state() {
        let p = UserProfile { user_id: "@a:t".into(), name: "Ann".into(), avatar: None, verified: None, ignored: None };
        let ctx = crate::icons::test_context();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 900.))), ..Default::default() }, |ui| {
            let (mut action, mut confirm, mut moderation, mut close) = (None, None, None, false);
            super::card(ui, "@a:t", None, &p, None, true, false, false, false, false, false, &crate::avatar::Avatar::Missing, &mut action, &mut confirm, &mut moderation, &mut close, None, &crate::list::AccountMark::test("Marta"), &matrix_desktop::Theme::Dark.tokens());
        });
        out.textures_delta.clear();
        let painted: Vec<_> = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
        assert!(painted.iter().any(|t| t == "Ann"), "the known name stays: {painted:?}");
        assert!(painted.iter().any(|t| t == "Operation refused or unavailable"), "{painted:?}");
        assert!(!painted.iter().any(|t| t == "Ignore"), "no switch before the list is read: {painted:?}");
    }

    #[test]
    fn user_copy_is_none_with_the_switch_off() {
        let p = UserProfile { user_id: "@a:t".into(), name: "Ann".into(), avatar: None, verified: None, ignored: Some(false) };
        assert!(super::user_copy(false, "@a:t", Some(&p), None, None).is_none());
        assert!(super::user_copy(true, "@a:t", Some(&p), None, None).is_some());
    }

    fn long_cache() -> (String, matrix_engine::room_cache::RoomCache) {
        let id = format!("${}", "abcdef0123456789".repeat(3));
        let event = matrix_engine::room_cache::KnownEvent { event_id: id.clone(), ts: Some(0) };
        (id, matrix_engine::room_cache::RoomCache { in_memory: 579, on_disk: 1432, first: Some(event.clone()), last: Some(event), indexed: Some(907), ..Default::default() })
    }

    /// The real section, opened, as the panel draws it: `interact` is the height the app gives its buttons (32 desktop, 44 touch).
    fn cache_frame(ctx: &egui::Context, width: f32, interact: f32, events: Vec<egui::Event>, cache: &matrix_engine::room_cache::RoomCache) -> egui::FullOutput {
        ctx.global_style_mut(|s| s.spacing.interact_size.y = interact);
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1200.))), events, ..Default::default() };
        let mut out = ctx.run_ui(raw, |ui| super::cache_section_open(ui, Some(cache), &matrix_desktop::Theme::Dark.tokens(), true));
        out.textures_delta.clear();
        out
    }

    fn texts(out: &egui::FullOutput) -> Vec<(egui::Rect, std::sync::Arc<egui::Galley>, egui::Pos2)> {
        out.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((s.clip_rect, t.galley.clone(), t.pos)),
            _ => None,
        }).collect()
    }

    #[test]
    fn cache_events_stay_on_one_line_in_two_aligned_compact_columns() {
        let (id, cache) = long_cache();
        let short = crate::cache_rows::shorten_id(&id);
        for width in [291., 340., 436.] {
            for interact in [32., 44.] {
                let ctx = crate::icons::test_context();
                cache_frame(&ctx, width, interact, vec![], &cache);
                let out = cache_frame(&ctx, width, interact, vec![], &cache);
                let texts = texts(&out);
                let find = |prefix: &str| texts.iter().find(|(_, g, _)| g.text().starts_with(prefix)).map(|(_, _, p)| *p).expect(prefix);
                let (mem, disk, first_ev, last_ev) = (find("Events in memory"), find("Events on disk"), find("First known event"), find("Last known event"));
                // One label column; the rows are close (the text is 12, not the 32 or 44 of a button).
                assert!(mem.x == disk.x && mem.x == first_ev.x, "width={width}");
                assert!(disk.y - mem.y <= 22., "width={width} interact={interact} pitch {}", disk.y - mem.y);
                let ids: Vec<_> = texts.iter().filter(|(_, g, _)| g.text() == short).collect();
                assert_eq!(ids.len(), 2, "{short}");
                for (_, g, pos) in &ids {
                    // 291 = a 436 phone at 150 %: the ID is whole and on one line.
                    assert!(g.rows.len() == 1 && !g.elided, "width={width} interact={interact}: the ID is cut or wrapped");
                    assert!(pos.x > mem.x && pos.x == ids[0].2.x);
                }
                // Two lines per event (ID, date): the second event starts right after.
                assert!(last_ev.y - first_ev.y <= 44., "width={width} interact={interact}");
                assert!(texts.iter().all(|(_, g, _)| !g.text().contains(&id)), "the whole ID is painted");
                for (clip, galley, pos) in texts {
                    for row in &galley.rows {
                        let rect = row.rect().translate(pos.to_vec2());
                        if rect.width() == 0. { continue; }
                        assert!(rect.left() >= 16. - 0.1 && rect.right() <= width - 16. + 0.1, "width={width} rect={rect:?}");
                        assert!(clip.contains_rect(rect), "clipped {rect:?} by {clip:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_tap_on_a_cache_event_copies_the_whole_id_and_shows_it() {
        use egui::{Event, Modifiers, PointerButton};
        let (id, cache) = long_cache();
        let short = crate::cache_rows::shorten_id(&id);
        let ctx = crate::icons::test_context();
        let first = cache_frame(&ctx, 300., 44., vec![], &cache);
        let target = texts(&first).iter().find(|(_, g, _)| g.text() == short).map(|(_, g, p)| *p + g.rect.center().to_vec2()).expect("the ID");
        let tap = |pressed| vec![Event::PointerMoved(target), Event::PointerButton { pos: target, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }];
        let mut copied = Vec::new();
        let (mut before, mut after) = (None, None);
        for step in 0..5 {
            let events = match step { 2 => tap(true), 3 => tap(false), _ => vec![] };
            let out = cache_frame(&ctx, 300., 44., events, &cache);
            copied.extend(out.platform_output.commands.iter().filter_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None }));
            let ink = texts(&out).iter().find(|(_, g, _)| g.text() == short).map(|(_, g, _)| g.job.sections[0].format.color).expect("the ID");
            if step == 1 { before = Some(ink); }
            if step == 4 { after = Some(ink); }
        }
        assert_eq!(copied, [id], "the whole ID, once, not the shortened one");
        assert_ne!(before, after, "the ID shows no sign of the copy");
        assert_eq!(after, Some(ctx.global_style().visuals.hyperlink_color));
    }

    #[test]
    fn cache_section_is_folded_and_shown_only_with_the_switch_on() {
        let (on, off) = (painted(true), painted(false));
        assert!(on.split('|').any(|t| t == "Cache"), "header missing with the switch on: {on}");
        assert!(!on.contains("Events in memory"), "the section opens by itself: {on}");
        assert!(!off.split('|').any(|t| t == "Cache"), "cache shown with the switch off: {off}");
    }

    #[test]
    fn cache_body_has_every_row_and_copy() {
        let cache = matrix_engine::room_cache::RoomCache { in_memory: 7, on_disk: 41, ..Default::default() };
        let ctx = crate::icons::test_context();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 900.))), ..Default::default() }, |ui| super::cache_body(ui, Some(&cache), &matrix_desktop::Theme::Dark.tokens()));
        out.textures_delta.clear();
        let painted: Vec<_> = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
        for text in ["Events in memory", "Events on disk", "First known event", "Last known event", "Back token", "Forward token", "Start of history reached", "Indexed messages", "7", "41"] {
            assert!(painted.iter().any(|p| p == text), "{text} missing: {painted:?}");
        }
    }

    #[test]
    fn user_json_with_nothing_known_keeps_every_field_and_leaks_nothing() {
        let p = UserProfile { user_id: "@b:t".into(), name: "@b:t".into(), avatar: None, verified: None, ignored: Some(true) };
        let text = super::user_json("@b:t", &p, None, None);
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["avatar", "display_name", "ignored", "power_level", "presence", "user_id", "verified"]);
        assert!(v["avatar"].is_null() && v["presence"].is_null() && v["power_level"].is_null() && v["verified"].is_null());
        assert_eq!(v["ignored"], true);
        assert!(["token", "key", "body", "device"].iter().all(|w| !text.contains(w)), "{text}");
    }

    #[test]
    fn user_json_presence_and_creator_power_level() {
        let p = UserProfile { user_id: "@a:t".into(), name: "Ann".into(), avatar: None, verified: Some(false), ignored: Some(false) };
        let json = |r: Option<&MemberRights>, pr| serde_json::from_str::<serde_json::Value>(&super::user_json("@a:t", &p, r, pr)).unwrap();
        let v = json(None, Some(Presence::Unavailable(Some(5))));
        assert_eq!((v["presence"]["state"].as_str(), v["presence"]["last_active_ms"].as_u64()), (Some("unavailable"), Some(5)));
        let v = json(None, Some(Presence::LastSeen(7)));
        assert_eq!((v["presence"]["state"].as_str(), v["presence"]["last_active_ms"].as_u64()), (Some("offline"), Some(7)));
        let admin = MemberRights { role: matrix_domain::role::MemberRole::Admin, level: Some(100), ..Default::default() };
        assert_eq!(json(Some(&admin), None)["power_level"].as_i64(), Some(100));
        let creator = MemberRights { creator: true, level: None, ..admin };
        assert!(json(Some(&creator), None)["power_level"].is_null());
        assert_eq!(v["verified"], false);
    }
}
