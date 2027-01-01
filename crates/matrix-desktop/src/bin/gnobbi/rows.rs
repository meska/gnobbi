//! The one row of the drawers with a lead (avatar or icon), one to three text lines and something on the right (button, badge, label):
//! lead and text block are centred on the same horizontal axis, the right side too. No hand offsets: sizes come from the measured text.
use eframe::egui::{self, Color32, FontId, Sense, Vec2};

/// Standard height of a two-line row.
pub const ROW: f32 = 52.;
/// Space between lead and text.
const GAP: f32 = 12.;
/// Space between two text lines.
const LINE_GAP: f32 = 2.;

pub struct Line<'a> {
    pub text: &'a str,
    pub size: f32,
    pub color: Color32,
    pub mono: bool,
    /// A small filled tag after the text: (label, fill, ink).
    pub tag: Option<(&'a str, Color32, Color32)>,
}

impl<'a> Line<'a> {
    pub fn new(text: &'a str, size: f32, color: Color32) -> Self {
        Line { text, size, color, mono: false, tag: None }
    }
}

const AVATAR: f32 = 40.;
const CHECK: f32 = 22.;
const PAD: f32 = 12.;

/// The row of every room or space chooser: picture (initials without one), name, a second line only if there is one,
/// and the tick at the end. `multi` says several rows can be ticked. The caller reads the tap with `touch_list::tapped`.
pub fn choice_row(ui: &mut egui::Ui, id: egui::Id, name: &str, sub: &str, (avatar, initials, color): (&crate::avatar::Avatar, &str, u32), on: bool, multi: bool, t: &matrix_desktop::DesignTokens) -> egui::Response {
    use crate::list::{one_line, rgb};
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW.max(crate::metrics::button())), Sense::hover());
    let resp = crate::metrics::clickable(ui.interact(rect, id, Sense::click()));
    if on || resp.hovered() {
        ui.painter().rect_filled(rect, 0., rgb(if on { t.selected } else { t.input }));
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 0., ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
    // Worked out for LTR; `flip_pos`/`place` put each piece on its side.
    let c = crate::dir::flip_pos(rect, egui::pos2(rect.left() + PAD + AVATAR / 2., rect.center().y));
    crate::avatar::paint(ui, c, AVATAR, rgb(color), avatar, initials, 15., rgb(t.avatar_text));
    let left = rect.left() + PAD + AVATAR + PAD;
    let width = (rect.right() - PAD - CHECK - PAD - left).max(20.);
    let first = one_line(ui, name, 15., rgb(t.text), width);
    let second = (!sub.is_empty()).then(|| one_line(ui, sub, 12., rgb(t.secondary), width));
    let mut y = rect.center().y - (first.size().y + second.as_ref().map_or(0., |g| LINE_GAP + g.size().y)) / 2.;
    for (galley, color) in std::iter::once((first, t.text)).chain(second.map(|g| (g, t.secondary))) {
        let h = galley.size().y;
        ui.painter().galley(crate::dir::place(rect, egui::pos2(left, y), galley.size().x), galley, rgb(color));
        y += h + LINE_GAP;
    }
    let k = crate::dir::flip_pos(rect, egui::pos2(rect.right() - PAD - CHECK / 2., rect.center().y));
    if on {
        ui.painter().circle_filled(k, CHECK / 2., rgb(t.accent));
        crate::icons::paint(ui.painter(), k, crate::icons::Icon::Check, false, 14., rgb(t.on_accent));
    } else {
        ui.painter().circle_stroke(k, CHECK / 2. - 1., egui::Stroke::new(1.5, rgb(t.secondary)));
    }
    let spoken = format!("{name} {sub}");
    let role = if multi { egui::Role::CheckBox } else { egui::Role::RadioButton };
    resp.widget_info(|| egui::WidgetInfo::selected(role, true, on, spoken.trim_end()));
    resp
}

pub fn duplicate_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<bool> {
    let names: Vec<String> = names.into_iter().map(|name| name.trim().to_lowercase()).collect();
    let mut counts = std::collections::HashMap::new();
    for name in &names { *counts.entry(name).or_insert(0usize) += 1; }
    names.iter().map(|name| counts[name] > 1).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn person_row_is_clickable() {
        use eframe::egui::{self, Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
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
                let r = super::person_row(ui, "Marco", "@one:example.org", true, false, &crate::avatar::Avatar::Missing, &matrix_desktop::LIGHT);
                rect = r.rect;
                clicked |= r.clicked();
            });
            output.textures_delta.clear();
        }
        assert!(clicked);
    }

    #[test]
    fn initials_edge_cases() {
        for (name, want) in [
            ("Massimiliano Mazzoni", "MM"), ("Mahdi Drissi", "MD"), // the query «ma» must not leak in
            ("  Manuel   Pasquetto  ", "MP"), ("Anna", "AN"), ("a", "A"), ("", ""), ("   ", ""), ("@", ""),
            ("@mario:example.org", "MA"), ("Мария Иванова", "МИ"), ("山田 太郎", "山太"), ("山田太郎", "山田"),
            ("😀 Bob", "😀B"), ("émile zola", "ÉZ"), ("Manuel Maria Pasquetto", "MM"),
        ] {
            assert_eq!(matrix_desktop::initials(name), want, "{name:?}");
        }
    }

    /// Renders one person row and returns its painted texts and whether a picture (textured mesh) was painted.
    fn paint_row(name: &str, id: &str, avatar: &crate::avatar::Avatar) -> (Vec<String>, bool, Vec<eframe::egui::Color32>) {
        use eframe::egui::{self, epaint::Shape};
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 200.))), ..Default::default() };
        // The first frame only loads the fonts: texts are empty until the second.
        let mut out = Default::default();
        for _ in 0..2 {
            out = ctx.run_ui(input.clone(), |ui| { super::person_row(ui, name, id, false, false, avatar, &matrix_desktop::LIGHT); });
            out.textures_delta.clear();
        }
        let (mut texts, mut picture, mut circles) = (vec![], false, vec![]);
        for c in &out.shapes {
            match &c.shape {
                Shape::Text(t) => texts.push(t.galley.job.text.clone()),
                Shape::Mesh(m) => picture |= m.texture_id != egui::TextureId::default(),
                Shape::Rect(r) if r.fill_texture_id() != egui::TextureId::default() => picture = true,
                Shape::Circle(c) => circles.push(c.fill),
                _ => {}
            }
        }
        (texts, picture, circles)
    }

    #[test]
    fn row_without_picture_shows_name_initials() {
        let missing = crate::avatar::Avatar::Missing;
        let (texts, picture, circles) = paint_row("Manuel Pasquetto", "@manuel:x.org", &missing);
        assert!(texts.iter().any(|t| t == "MP") && !texts.iter().any(|t| t == "Ma" || t == "MA") && !picture, "{texts:?}");
        let (_, _, again) = paint_row("Manuel Pasquetto", "@manuel:x.org", &missing);
        assert_eq!(circles, again);
        // shortcut: the fallback color is one constant for everyone, so «stable per MXID» is trivially true; a per-MXID palette needs its own test.
        let (_, _, other) = paint_row("Mahdi Drissi", "@mahdi:x.org", &missing);
        assert_eq!(circles, other);
        // No display name: the callers pass the MXID as the name (`unwrap_or(&user_id)`), initials come from it.
        let (texts, _, _) = paint_row("@mario:x.org", "@mario:x.org", &missing);
        assert!(texts.iter().any(|t| t == "MA"), "{texts:?}");
    }

    #[test]
    fn row_with_a_ready_picture_paints_it_and_no_letters_while_loading_none() {
        use crate::avatar::{lookup, Avatar, Avatars};
        let ctx = eframe::egui::Context::default();
        let tex = ctx.load_texture("t", eframe::egui::ColorImage::example(), Default::default());
        let mut map = Avatars::new();
        map.insert("mxc://x/mp".into(), Avatar::Ready(tex));
        // avatar_url of the hit → lookup → row: the picture is painted instead of the initials.
        let (texts, picture, _) = paint_row("Manuel Pasquetto", "@manuel:x.org", &lookup(&map, Some("mxc://x/mp")));
        assert!(picture && !texts.iter().any(|t| t == "MP"), "{texts:?}");
        // Requested but not arrived: circle without letters. No url: initials.
        let (texts, picture, _) = paint_row("Manuel Pasquetto", "@manuel:x.org", &lookup(&map, Some("mxc://x/other")));
        assert!(!picture && !texts.iter().any(|t| t == "MP"));
        let (texts, _, _) = paint_row("Manuel Pasquetto", "@manuel:x.org", &lookup(&map, None));
        assert!(texts.iter().any(|t| t == "MP"));
    }

    #[test]
    fn result_pictures_are_asked_in_new_chat_quick_search_and_invite() {
        use matrix_engine::operations::{SearchState, UserHit};
        let users = SearchState::Results { hits: vec![UserHit { user_id: "@a:x".into(), display_name: None, avatar_url: Some("mxc://x/a".into()) }, UserHit { user_id: "@b:x".into(), display_name: None, avatar_url: None }], direct: None };
        for (new, quick, inviting) in [(true, false, false), (false, true, false), (false, false, true)] {
            assert_eq!(super::result_avatars(super::user_search_open(new, quick, inviting), &users), ["mxc://x/a"], "{new} {quick} {inviting}");
        }
        assert!(super::result_avatars(super::user_search_open(false, false, false), &users).is_empty());
        assert!(super::result_avatars(true, &SearchState::Searching).is_empty());
    }

    #[test]
    fn duplicate_names_ignore_case_and_surrounding_space() {
        assert_eq!(super::duplicate_names([" Marco ", "MARCO", "Anna", "Éva", "éVA"]), [true, true, false, true, true]);
        assert!(super::duplicate_names(["Solo"]).iter().all(|x| !x));
    }
}

fn font(l: &Line) -> FontId {
    if l.mono { FontId::monospace(l.size) } else { FontId::proportional(l.size) }
}

/// Where the user search is open: its result rows need their pictures asked (else a Loading circle stays blank).
pub fn user_search_open(new_open: bool, quick_open: bool, inviting: bool) -> bool { new_open || quick_open || inviting }

/// The pictures (mxc) of the search results to ask for, when the search is open.
pub fn result_avatars(open: bool, users: &matrix_engine::operations::SearchState) -> Vec<String> {
    match users {
        matrix_engine::operations::SearchState::Results { hits, .. } if open => hits.iter().filter_map(|h| h.avatar_url.clone()).collect(),
        _ => vec![],
    }
}

pub fn person_row(ui: &mut egui::Ui, name: &str, id: &str, duplicate: bool, selected: bool, avatar: &crate::avatar::Avatar, t: &matrix_desktop::DesignTokens) -> egui::Response {
    named_row(ui, name, Some((id, duplicate)), selected, avatar, &matrix_desktop::initials(&crate::list::clean_single_line(name)), t)
}

/// Picture and name; `id` (a person's) is spoken, and shown under a name that repeats.
pub fn named_row(ui: &mut egui::Ui, name: &str, id: Option<(&str, bool)>, selected: bool, avatar: &crate::avatar::Avatar, initials: &str, t: &matrix_desktop::DesignTokens) -> egui::Response {
    let name = crate::list::clean_single_line(name);
    let clean_id = id.map(|(id, _)| crate::list::clean_single_line(id));
    let mut lines = vec![Line::new(&name, 14., crate::list::rgb(t.text))];
    if let (Some((_, true)), Some(clean_id)) = (id, &clean_id) { lines.push(Line::new(clean_id, 12., crate::list::rgb(t.secondary))); }
    let row = ui.scope(|ui| {
        lines_row(ui, |ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(28.), Sense::hover());
            crate::avatar::paint(ui, r.center(), 28., crate::list::rgb(matrix_desktop::AVATAR_FALLBACK), avatar, initials, 12., crate::list::rgb(t.on_accent));
        }, &lines, |_| {});
    }).response;
    let resp = crate::metrics::clickable(ui.interact(row.rect, row.id, Sense::click()));
    if selected { ui.painter().rect_stroke(row.rect, 3., egui::Stroke::new(1., crate::list::rgb(t.accent)), egui::StrokeKind::Inside); }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, id.map_or_else(|| name.clone(), |(id, _)| format!("{name}, {id}"))));
    resp
}

/// `lead` draws its own fixed-size picture (allocate it with `allocate_exact_size`); `trailing` is laid out right to left.
pub fn lines_row(ui: &mut egui::Ui, lead: impl FnOnce(&mut egui::Ui), lines: &[Line], trailing: impl FnOnce(&mut egui::Ui)) {
    let heights: Vec<f32> = lines.iter().map(|l| ui.painter().layout_no_wrap(l.text.to_owned(), font(l), Color32::WHITE).size().y).collect();
    let block = heights.iter().sum::<f32>() + LINE_GAP * lines.len().saturating_sub(1) as f32;
    let main = |ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            lead(ui);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), block), Sense::hover());
            let mut y = rect.top();
            for (l, h) in lines.iter().zip(&heights) {
                let tag = l.tag.map(|(text, fill, ink)| (ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(crate::metrics::get().secondary), ink), fill));
                let tag_w = tag.as_ref().map_or(0., |(g, _)| g.size().x + 8. + 6.);
                let mut job = egui::text::LayoutJob::simple_singleline(l.text.to_owned(), font(l), l.color);
                job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - tag_w).max(20.));
                let galley = ui.painter().layout_job(job);
                let x = rect.left() + galley.size().x + 6.;
                ui.painter().galley(crate::dir::place(rect, egui::pos2(rect.left(), y), galley.size().x), galley, l.color);
                if let Some((g, fill)) = tag {
                    let pill = crate::dir::flip(rect, egui::Rect::from_min_size(egui::pos2(x, y + (h - g.size().y - 2.) / 2.), g.size() + Vec2::new(8., 2.)));
                    ui.painter().rect_filled(pill, 4., fill);
                    ui.painter().galley(pill.center() - g.size() / 2., g, Color32::WHITE);
                }
                y += h + LINE_GAP;
            }
    };
    // `Sides` names its halves left and right: in RTL lead and text go to the right one.
    let sides = egui::containers::Sides::new().height(ROW.max(block + 12.)).spacing(GAP).truncate();
    if crate::dir::rtl() { sides.shrink_right().show(ui, trailing, main); } else { sides.shrink_left().show(ui, main, trailing); }
}
