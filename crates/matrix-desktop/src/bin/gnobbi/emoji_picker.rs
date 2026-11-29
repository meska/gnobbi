//! Picker chrome and row widgets, shared by the composer and reactions. The caller owns scrolling,
//! the active section, and which rows to draw for the current query.
use crate::{dir, list::rgb, metrics, mobile};
use eframe::egui::{self, Vec2};
use emojis::{Emoji, Group};
use matrix_desktop::{DesignTokens, emoji_catalog::{GROUPS, group_icon, group_label}, i18n};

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

    pub fn row(&self, ui: &mut egui::Ui, items: &[&Emoji], t: &DesignTokens, mut select: impl FnMut(&Emoji)) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            for &emoji in items {
                let r = metrics::emoji_cell(ui, self.cell, CELL_GLYPH, emoji.name(), emoji.as_str(), false, true, t);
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
                for row in recent.chunks(grid.columns) { grid.row(ui, row, t, |_| {}); }
                for group in GROUPS {
                    Grid::heading(ui, group_label(group), t);
                    let items: Vec<_> = matrix_desktop::emoji_catalog::group_emojis(group).filter(|e| Grid::can_draw(ui, e)).take(16).collect();
                    for row in items.chunks(grid.columns) { grid.row(ui, row, t, |_| {}); }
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
}
