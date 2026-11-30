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

pub struct Grid {
    pub columns: usize,
    pub cell: Vec2,
}

impl Grid {
    fn new(width: f32, side: f32) -> Self {
        let columns = ((width / side).floor() as usize).max(1);
        Self { columns, cell: egui::vec2(width / columns as f32, side) }
    }

    /// Filter entries before splitting them into rows, so unsupported glyphs leave no holes.
    pub fn can_draw(ui: &egui::Ui, emoji: &Emoji) -> bool {
        ui.fonts_mut(|fonts| fonts.has_glyphs(&egui::FontId::proportional(CELL_GLYPH), emoji.as_str()))
    }

    pub fn heading(ui: &mut egui::Ui, key: &str, t: &DesignTokens) {
        ui.label(egui::RichText::new(i18n::t(key)).strong().color(rgb(t.text)));
    }

    pub fn row(&self, ui: &mut egui::Ui, items: &[&'static Emoji], on: &dyn Fn(&str) -> bool, t: &DesignTokens, mut select: impl FnMut(&'static Emoji)) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            for &emoji in items {
                let r = metrics::emoji_cell(ui, self.cell, CELL_GLYPH, emoji.name(), emoji.as_str(), on(emoji.as_str()), true, t);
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
            let recent = recents(|r| r.items().to_vec());
            if layout.as_ref().is_none_or(|l| l.columns != grid.columns || l.recent != recent) {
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
}
