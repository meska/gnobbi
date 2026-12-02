//! Picker chrome and row widgets, shared by the composer and reactions. The caller owns scrolling,
//! the active section, and which rows to draw for the current query.
use crate::{dir, list::rgb, metrics, mobile};
use eframe::egui::{self, Vec2};
use emojis::{Emoji, Group};
use matrix_desktop::{AppDirs, DesignTokens, emoji_catalog::{self, GROUPS, Recents, group_emojis, group_icon, group_label}, i18n};
use std::sync::{Arc, Mutex, OnceLock};

const DESKTOP_CELL: f32 = 36.;
const SIDE_PAD: f32 = 8.;
const SEARCH_GAP: f32 = 4.;
const TAB_GLYPH: f32 = 18.;
const CELL_GLYPH: f32 = 24.;
/// Cell width of a 436 pt phone at normal zoom (420 pt of grid, 9 columns): the glyph is `CELL_GLYPH` there and keeps that share of the cell at any zoom.
const PHONE_CELL: f32 = 420. / 9.;

pub struct Grid {
    pub columns: usize,
    pub cell: Vec2,
    pub glyph: f32,
}

impl Grid {
    fn new(width: f32, side: f32) -> Self {
        let columns = ((width / side).floor() as usize).max(1);
        let cell = egui::vec2(width / columns as f32, side);
        // Touch: zoom changes the column count, so the glyph follows the stretched cell instead of leaving it as air.
        let glyph = if mobile::touch() { CELL_GLYPH * cell.x / PHONE_CELL } else { CELL_GLYPH };
        Self { columns, cell, glyph }
    }

    /// Filter entries before splitting them into rows, so unsupported glyphs leave no holes.
    pub fn can_draw(ui: &egui::Ui, emoji: &Emoji) -> bool {
        // U+FE0F (variation selector) is in no emoji font's cmap, yet it must not veto the sequence.
        // Keycaps (digit + U+20E3) lay out as the plain text digit (13.5 wide), not the coloured key: leave them out.
        if emoji.as_str().contains('\u{20E3}') { return false; }
        let text: String = emoji.as_str().chars().filter(|&c| c != '\u{FE0F}').collect();
        ui.fonts_mut(|fonts| fonts.has_glyphs(&egui::FontId::proportional(CELL_GLYPH), &text))
    }

    pub fn heading(ui: &mut egui::Ui, key: &str, t: &DesignTokens) {
        ui.label(egui::RichText::new(i18n::t(key)).strong().color(rgb(t.text)));
    }

    pub fn row(&self, ui: &mut egui::Ui, items: &[&'static Emoji], on: &dyn Fn(&str) -> bool, t: &DesignTokens, mut select: impl FnMut(&'static Emoji)) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            for &emoji in items {
                let r = metrics::emoji_cell(ui, self.cell, self.glyph, emoji.name(), emoji.as_str(), on(emoji.as_str()), true, t);
                if r.clicked() { select(emoji); }
            }
        });
    }

    pub fn no_results(ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| { ui.add_space(12.); ui.label(i18n::t("No results")); });
    }
}

/// `body` receives the edited query and any requested jump; it can use ScrollArea::show_rows.
/// Give concurrent instances distinct parent Ui ids. Recent is the first section (`active = None`).
pub fn show(ui: &mut egui::Ui, size: Vec2, query: &mut String, active: Option<Group>, t: &DesignTokens,
    body: impl FnOnce(&mut egui::Ui, Grid, &str, Option<Group>)) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let inner = rect.shrink2(egui::vec2(SIDE_PAD, 0.));
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(dir::col()), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(inner));
        let side = mobile::target(DESKTOP_CELL);
        let width = inner.width();
        ui.spacing_mut().item_spacing.y = SEARCH_GAP;
        metrics::search(ui, [width, side], query, i18n::t("Search"));
        let mut jump = None;
        if query.trim().is_empty() {
            egui::ScrollArea::horizontal().id_salt("groups").auto_shrink([false, true]).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    let tab = egui::vec2((width / GROUPS.len() as f32).max(side), side);
                    for group in GROUPS {
                        let selected = active == Some(group);
                        let r = metrics::emoji_cell(ui, tab, TAB_GLYPH, group_label(group), group_icon(group).as_str(), selected, true, t);
                        if selected {
                            ui.painter().hline(r.rect.shrink(8.).x_range(), r.rect.bottom()-1., egui::Stroke::new(2., rgb(t.accent)));
                        }
                        if r.gained_focus() { r.scroll_to_me(None); }
                        if r.clicked() { jump = Some(group); }
                    }
                });
            });
        }
        ui.separator();
        ui.spacing_mut().item_spacing.y = 0.;
        body(ui, Grid::new(width, side), query, jump);
    });
}

static DIRS: OnceLock<AppDirs> = OnceLock::new();
static RECENTS: Mutex<Option<Recents>> = Mutex::new(None);

/// Where the recents are saved; without it (tests) they live in memory only.
pub fn init(dirs: &AppDirs) {
    let _ = DIRS.set(dirs.clone());
}

fn recents<R>(f: impl FnOnce(&mut Recents) -> R) -> R {
    let mut guard = RECENTS.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(|| DIRS.get().map_or_else(Recents::default, Recents::load)))
}

fn record(emoji: &str) {
    recents(|r| match DIRS.get().map(|d| Recents::record(d, emoji)) {
        Some(Ok(saved)) => *r = saved,
        _ => r.push(emoji),
    });
}

enum Row {
    Head(&'static str),
    Cells(Vec<&'static Emoji>),
}

/// The whole picker as rows of equal height; only the visible ones are drawn.
struct Layout {
    columns: usize,
    recent: Vec<String>,
    rows: Vec<Row>,
    /// First row (the heading) of each group of `GROUPS`.
    starts: Vec<usize>,
}

impl Layout {
    fn build(ui: &egui::Ui, columns: usize, recent: Vec<String>) -> Self {
        let mut rows = Vec::new();
        let push = |rows: &mut Vec<Row>, items: Vec<&'static Emoji>| rows.extend(items.chunks(columns).map(|c| Row::Cells(c.to_vec())));
        let used: Vec<_> = recent.iter().filter_map(|e| emojis::get(e)).filter(|e| Grid::can_draw(ui, e)).collect();
        if !used.is_empty() {
            rows.push(Row::Head("Recent"));
            push(&mut rows, used);
        }
        let mut starts = Vec::new();
        for group in GROUPS {
            starts.push(rows.len());
            rows.push(Row::Head(group_label(group)));
            push(&mut rows, group_emojis(group).filter(|e| Grid::can_draw(ui, e)).collect());
        }
        Self { columns, recent, rows, starts }
    }

    /// Group the row at the top belongs to; `None` in the recents.
    fn group_at(&self, row: usize) -> Option<Group> {
        self.starts.iter().rposition(|&s| s <= row).map(|i| GROUPS[i])
    }
}

#[derive(Clone, Default)]
struct State {
    query: String,
    top: usize,
    layout: Option<Arc<Layout>>,
    found: Option<(String, Arc<Vec<Row>>)>,
}

/// The full picker: search, group tabs, recents and a virtualized grid. Returns the emoji tapped (already recorded in the recents).
/// `on` marks the emoji to show as selected (own reactions). `id` must differ between pickers shown at once.
pub fn picker(ui: &mut egui::Ui, id: egui::Id, size: Vec2, on: &dyn Fn(&str) -> bool, t: &DesignTokens) -> Option<&'static str> {
    let key = id.with("emoji-picker-state");
    let mut st: State = ui.data(|d| d.get_temp(key)).unwrap_or_default();
    let mut picked = None;
    let State { query, top, layout, found } = &mut st;
    let active = layout.as_ref().and_then(|l| l.group_at(*top));
    ui.push_id(id, |ui| show(ui, size, query, active, t, |ui, grid, q, jump| {
        let q = q.trim();
        let (rows, scroll_id): (&[Row], _) = if q.is_empty() {
            let recent = recents(|r| layout.as_ref().is_none_or(|l| l.columns != grid.columns || l.recent != r.items()).then(|| r.items().to_vec()));
            if let Some(recent) = recent {
                *layout = Some(Arc::new(Layout::build(ui, grid.columns, recent)));
            }
            let l = layout.as_ref().unwrap();
            (&l.rows, "all")
        } else {
            if found.as_ref().is_none_or(|(f, _)| f != q) {
                let hits: Vec<_> = emoji_catalog::search(q).into_iter().filter(|e| Grid::can_draw(ui, e)).collect();
                *found = Some((q.to_owned(), Arc::new(hits.chunks(grid.columns).map(|c| Row::Cells(c.to_vec())).collect())));
            }
            (&found.as_ref().unwrap().1, "found")
        };
        if rows.is_empty() {
            return Grid::no_results(ui);
        }
        let mut area = egui::ScrollArea::vertical().id_salt(scroll_id).auto_shrink([false, false]);
        if let (Some(group), Some(l)) = (jump, layout.as_ref()) {
            let i = GROUPS.iter().position(|g| *g == group).unwrap_or(0);
            area = area.vertical_scroll_offset(l.starts[i] as f32 * grid.cell.y);
        }
        let mut first = 0;
        area.show_rows(ui, grid.cell.y, rows.len(), |ui, range| {
            first = range.start;
            for row in &rows[range] {
                match row {
                    Row::Head(key) => { ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), grid.cell.y), crate::dir::row(egui::Align::Center), |ui| Grid::heading(ui, key, t)); }
                    Row::Cells(items) => grid.row(ui, items, on, t, |e| picked = Some(e.as_str())),
                }
            }
        });
        *top = first;
    }));
    ui.data_mut(|d| d.insert_temp(key, st));
    if let Some(e) = picked {
        record(e);
    }
    picked
}

#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    let Ok(view) = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW") else { return };
    if view != "emoji-picker" && view != "emoji-picker-empty" { return; }
    egui::Window::new("Emoji").title_bar(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
        let size = egui::vec2((ctx.content_rect().width()-32.).min(400.), 340.);
        let mut query = if view.ends_with("empty") { "zzzz".into() } else { String::new() };
        show(ui, size, &mut query, Some(GROUPS[0]), t, |ui, grid, query, _| {
            if !query.is_empty() { Grid::no_results(ui); return; }
            egui::ScrollArea::vertical().show(ui, |ui| {
                Grid::heading(ui, "Recent", t);
                let recent: Vec<_> = ["😀", "👍", "❤️", "🥳", "👋", "🐱"].into_iter().filter_map(emojis::get).collect();
                for row in recent.chunks(grid.columns) { grid.row(ui, row, &|_| false, t, |_| {}); }
                for group in GROUPS {
                    Grid::heading(ui, group_label(group), t);
                    let items: Vec<_> = matrix_desktop::emoji_catalog::group_emojis(group).filter(|e| Grid::can_draw(ui, e)).take(16).collect();
                    for row in items.chunks(grid.columns) { grid.row(ui, row, &|_| false, t, |_| {}); }
                }
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phone_glyph_keeps_its_share_of_the_cell_at_every_zoom() {
        mobile::FORCE_TOUCH.set(true);
        let at = |zoom: f32| Grid::new(436. / zoom - 2. * SIDE_PAD, mobile::target(DESKTOP_CELL));
        let normal = at(1.);
        assert_eq!((normal.columns, normal.glyph), (9, CELL_GLYPH));
        for zoom in [1., 1.25, 1.3, 1.6] {
            let grid = at(zoom);
            assert!(((grid.glyph / grid.cell.x) / (CELL_GLYPH / PHONE_CELL) - 1.).abs() < 0.05, "{zoom}");
            assert!((grid.cell.x * grid.columns as f32 - (436. / zoom - 2. * SIDE_PAD)).abs() < 0.01, "{zoom}");
        }
        assert!(at(1.25).glyph * 1.25 > normal.glyph); // bigger on screen, not just more spaced
        mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn desktop_glyph_is_fixed() {
        assert_eq!(Grid::new(384., 36.).glyph, CELL_GLYPH);
    }

    #[test]
    fn grid_fits_available_width() {
        for (width, side) in [(384., 36.), (388., 48.), (204., 48.)] {
            let grid = Grid::new(width, side);
            assert!(grid.cell.x >= side && (grid.cell.x * grid.columns as f32 - width).abs() < 0.01);
        }
    }

    #[test]
    fn picker_lays_out_every_group_and_picks_from_the_grid() {
        let ctx = crate::icons::test_context();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400., 600.))), ..Default::default() }, |ui| {
            let layout = Layout::build(ui, 8, vec!["🦩".into()]);
            assert_eq!(layout.starts.len(), GROUPS.len());
            // The test fonts may lack the glyphs: then the recents and the groups are simply empty, never holes.
            assert_eq!(layout.group_at(0), if layout.starts[0] == 0 { Some(GROUPS[0]) } else { None });
            assert_eq!(layout.group_at(layout.rows.len() - 1), Some(Group::Flags));
                        assert_eq!(picker(ui, egui::Id::new("p"), egui::vec2(380., 300.), &|_| false, &matrix_desktop::LIGHT), None);
        });
        out.textures_delta.clear();
    }

    /// Icon fonts plus the bundled emoji font (the test fonts alone hold no emoji, so every cell would be filtered out).
    fn emoji_context() -> egui::Context {
        let ctx = crate::icons::test_context();
        ctx.add_font(egui::epaint::text::FontInsert::new(
            "noto-color-emoji",
            egui::FontData::from_static(include_bytes!("../../../assets/fonts/NotoColorEmoji.ttf")),
            vec![egui::epaint::text::InsertFontFamily { family: egui::FontFamily::Proportional, priority: egui::epaint::text::FontPriority::Lowest }],
        ));
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear(); // fonts apply from the next pass
        ctx
    }

    /// Painted emoji cells of one frame (text shapes holding one emoji), and how many `Layout` holds.
    fn frame(ctx: &egui::Context, size: Vec2, query: &str) -> (usize, usize) {
        let mut total = 0;
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420., 700.))), ..Default::default() }, |ui| {
            let id = egui::Id::new("headless");
            ui.data_mut(|d| d.insert_temp(id.with("emoji-picker-state"), State { query: query.into(), ..Default::default() }));
            picker(ui, id, size, &|_| false, &matrix_desktop::LIGHT);
            total = ui.data(|d| d.get_temp::<State>(id.with("emoji-picker-state"))).and_then(|s| s.layout).map_or(0, |l| l.rows.iter().map(|r| if let Row::Cells(c) = r { c.len() } else { 0 }).sum());
        });
        let drawn = out.shapes.iter().filter(|s| matches!(&s.shape, egui::epaint::Shape::Text(t) if t.galley.text().chars().count() <= 8 && emojis::get(t.galley.text().trim()).is_some())).count();
        out.textures_delta.clear();
        (drawn, total)
    }

    #[test]
    fn picker_draws_only_the_visible_rows() {
        let ctx = emoji_context();
        let (drawn, total) = frame(&ctx, egui::vec2(380., 300.), "");
        eprintln!("drawn {drawn} of {total}");
        assert!(total > 1000, "layout holds {total}");
        assert!(drawn > 0 && drawn * 10 < total, "drawn {drawn} of {total}");
    }

    #[test]
    fn variation_selector_does_not_hide_emoji() {
        let ctx = emoji_context();
        let mut dropped = vec![];
        let mut out = ctx.run_ui(Default::default(), |ui| {
            for e in ["❤️", "🏳️‍🌈"] { assert!(Grid::can_draw(ui, emojis::get(e).unwrap()), "{e}"); }
            dropped = emoji_catalog::all().filter(|e| !Grid::can_draw(ui, e)).map(|e| e.as_str().to_owned()).collect();
            assert!(!Grid::can_draw(ui, emojis::get("1️⃣").unwrap()));
        });
        out.textures_delta.clear();
        dropped.retain(|e| !e.contains('\u{20E3}')); // keycaps are left out on purpose
        assert!(dropped.len() < 20, "{dropped:?}");
    }

    #[test]
    fn picker_search_edge_cases_do_not_panic() {
        let ctx = emoji_context();
        for q in ["", "   ", "THUMBS", ":joy:", "zzzzqqqq", "ñ🦩\u{0}"] {
            let (drawn, _) = frame(&ctx, egui::vec2(380., 300.), q);
            if q == "THUMBS" { assert!(drawn > 0, "no hits for {q}"); }
            if q == "zzzzqqqq" { assert_eq!(drawn, 0); }
        }
    }
}
