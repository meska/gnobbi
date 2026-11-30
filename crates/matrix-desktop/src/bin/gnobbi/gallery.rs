//! The phone's recent pictures and videos as a grid on top of the attach popup (touch only): 3 columns, 2 rows in view,
//! up to `MAX` items. The system lists them (PhotoKit on iOS, MediaStore on Android) and asks for the permission the first
//! time the popup opens; when it is refused nothing is delivered and the popup shows its rows alone. Thumbnails are JPEG
//! bytes in memory and textures in the egui context, never on disk. A tap selects an item and shows its order number;
//! «Send (N)» exports the chosen ones as temp files, which come back through `pick::done_many` like a picker's answer.
use eframe::egui;
use matrix_desktop::i18n;
use std::{collections::HashMap, sync::{Arc, Mutex}};

#[cfg(target_os = "ios")]
mod ios;

/// Items kept and shown, newest first.
pub const MAX: usize = 60;
const COLUMNS: usize = 3;
const GAP: f32 = 2.;

#[derive(Clone)]
struct Item {
    /// The system's id of the item (PHAsset local identifier, MediaStore content URI).
    id: String,
    video: bool,
    jpeg: Option<Arc<[u8]>>,
}

static ITEMS: Mutex<Vec<Item>> = Mutex::new(Vec::new());
/// The context to wake when the system answers from its own thread.
static CTX: Mutex<Option<egui::Context>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn wake() {
    if let Some(ctx) = lock(&CTX).as_ref() { ctx.request_repaint(); }
}

/// The system's list, newest first: an item already known keeps its thumbnail, the rest of the old list is dropped.
#[cfg_attr(not(any(target_os = "ios", target_os = "android", test)), allow(dead_code))]
pub fn set_items(list: Vec<(String, bool)>) {
    let mut items = lock(&ITEMS);
    let old = std::mem::take(&mut *items);
    *items = list.into_iter().take(MAX).map(|(id, video)| Item { jpeg: old.iter().find(|o| o.id == id).and_then(|o| o.jpeg.clone()), id, video }).collect();
    drop(items);
    wake();
}

/// A thumbnail arrived for `id`.
#[cfg_attr(not(any(target_os = "ios", target_os = "android", test)), allow(dead_code))]
pub fn set_thumb(id: &str, jpeg: Vec<u8>) {
    if let Some(item) = lock(&ITEMS).iter_mut().find(|i| i.id == id) { item.jpeg = Some(jpeg.into()); }
    wake();
}

/// Whether the thumbnail of `id` is still to be asked for (a list that keeps an item keeps its thumbnail).
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
fn needs_thumb(id: &str) -> bool { lock(&ITEMS).iter().find(|i| i.id == id).is_some_and(|i| i.jpeg.is_none()) }

fn selected_id() -> egui::Id { egui::Id::new("gallery-selected") }

/// The popup opens: forget the last selection and ask the system for the list (it asks for the permission itself, once).
pub fn open(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Vec<String>>(selected_id()));
    *lock(&CTX) = Some(ctx.clone());
    #[cfg(target_os = "ios")]
    ios::load(MAX);
    #[cfg(target_os = "android")]
    crate::pick::load_gallery(MAX);
}

/// Exports the items with these ids to temp files and calls `done` with their paths (in order, the unreadable ones left out).
#[cfg(target_os = "ios")]
pub fn export(ids: Vec<String>, done: impl FnOnce(Vec<std::path::PathBuf>) + Send + 'static) {
    ios::export(ids.into_iter().take(crate::attach::MAX_ITEMS + 1).collect(), Box::new(done));
}

/// The grid and, with something selected, «Send (N)»; the chosen ids in the order of the taps when Send is tapped.
/// `below` is the number of rows the popup shows under the grid: the grid only takes the height left by them and «Send», so a phone held
/// sideways gets one row of smaller cells (never under 44 pt) or no grid at all.
pub fn show(ui: &mut egui::Ui, t: &matrix_desktop::DesignTokens, below: usize) -> Option<Vec<String>> {
    let items = lock(&ITEMS).clone();
    if items.is_empty() { return None; }
    let mut chosen: Vec<String> = ui.data(|d| d.get_temp(selected_id())).unwrap_or_default();
    let width = (ui.ctx().content_rect().width() - 48.).clamp(0., 360.);
    let target = crate::mobile::target(0.);
    let left = ui.ctx().content_rect().height() - (below + 1) as f32 * (target + ui.spacing().item_spacing.y) - 24.; // 24: the popup's frame and the screen's margin
    let wide = (width - GAP * (COLUMNS - 1) as f32) / COLUMNS as f32;
    let fit = |rows: f32| wide.min((left - (rows - 1.) * GAP) / rows);
    let wanted = items.len().div_ceil(COLUMNS).min(2);
    let Some(rows) = (1..=wanted).rev().find(|r| fit(*r as f32) >= target) else { return None };
    let rows = rows as f32;
    let side = fit(rows);
    let width = side * COLUMNS as f32 + GAP * (COLUMNS - 1) as f32;
    ui.set_width(width);
    ui.spacing_mut().item_spacing = egui::Vec2::splat(GAP);
    let cache_id = egui::Id::new("gallery-textures");
    let mut textures: HashMap<String, egui::TextureHandle> = ui.data(|d| d.get_temp(cache_id)).unwrap_or_default();
    textures.retain(|id, _| items.iter().any(|i| &i.id == id)); // the thumbnails of a list that is gone are freed
    egui::ScrollArea::vertical().id_salt("gallery-grid").max_height(rows * side + (rows - 1.) * GAP).show(ui, |ui| {
        for row in items.chunks(COLUMNS) {
            ui.horizontal(|ui| {
                for item in row {
                    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::hover());
                    let resp = ui.interact(rect, egui::Id::new(("gallery-cell", &item.id)), egui::Sense::click());
                    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CheckBox, true, chosen.contains(&item.id), i18n::t("Photo or video")));
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(rect, 4., crate::list::rgb(t.selected));
                    if !textures.contains_key(&item.id) && let Some(img) = item.jpeg.as_deref().and_then(|b| matrix_desktop::composer_image::thumbnail_at(b, 256)) {
                        textures.insert(item.id.clone(), ui.ctx().load_texture(format!("gallery-{}", item.id), img, Default::default()));
                    }
                    if let Some(tex) = textures.get(&item.id) {
                        // Cover the square, cropping the long side.
                        let [w, h] = tex.size();
                        let (w, h) = (w as f32, h as f32);
                        let scale = (side / w).max(side / h);
                        let uv = egui::Rect::from_center_size(egui::pos2(0.5, 0.5), egui::vec2(side / (w * scale), side / (h * scale)));
                        painter.image(tex.id(), rect, uv, egui::Color32::WHITE);
                    }
                    if item.video {
                        painter.text(rect.left_bottom() + egui::vec2(6., -6.), egui::Align2::LEFT_BOTTOM, crate::icons::Icon::Play.ch(), egui::FontId::new(crate::metrics::get().icon, crate::icons::family(true)), egui::Color32::WHITE);
                    }
                    let order = chosen.iter().position(|c| c == &item.id);
                    if let Some(n) = order {
                        painter.rect_filled(rect, 4., egui::Color32::from_black_alpha(80));
                        let badge = egui::Rect::from_center_size(rect.right_top() + egui::vec2(-16., 16.), egui::Vec2::splat(24.));
                        painter.circle_filled(badge.center(), 12., crate::list::rgb(t.accent));
                        painter.text(badge.center(), egui::Align2::CENTER_CENTER, (n + 1).to_string(), egui::FontId::proportional(crate::metrics::get().body), crate::list::rgb(t.on_accent));
                    }
                    if resp.clicked() {
                        match order {
                            Some(n) => { chosen.remove(n); }
                            None => chosen.push(item.id.clone()),
                        }
                    }
                }
            });
        }
    });
    ui.data_mut(|d| { d.insert_temp(cache_id, textures); d.insert_temp(selected_id(), chosen.clone()); });
    if chosen.is_empty() { return None; }
    let label = i18n::t("Send ({n})").replace("{n}", &chosen.len().to_string());
    let button = egui::Button::new(egui::RichText::new(label).color(crate::list::rgb(t.on_accent))).fill(crate::list::rgb(t.accent));
    let send = ui.add_sized([width, crate::mobile::target(0.)], button).clicked();
    send.then(|| { ui.data_mut(|d| d.remove::<Vec<String>>(selected_id())); chosen })
}

/// Debug and test-hooks builds, GNOBBI_EGUI_VIEW=gallery: the composer alone on the sign-in screen, for trying the grid on a simulator or an
/// emulator without an account; what «Send (N)» exports is shown as the preview card above it.
#[cfg(any(debug_assertions, feature = "test-hooks"))]
pub fn demo(ctx: &egui::Context, t: &matrix_desktop::DesignTokens) {
    type State = (String, Option<crate::attach::Pending>, crate::avatar::Avatars, crate::stickers::Panel);
    thread_local!(static DEMO: std::cell::RefCell<State> = std::cell::RefCell::new((String::new(), None, Default::default(), Default::default())));
    if matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").as_deref() != Ok("gallery") {
        return;
    }
    DEMO.with_borrow_mut(|(draft, pending, avatars, panel)| {
        egui::Area::new(egui::Id::new("gallery-demo")).anchor(egui::Align2::LEFT_BOTTOM, [0., 0.]).show(ctx, |ui| {
            ui.set_width(ctx.content_rect().width());
            let (mut cancel, mut acts, mut poll, mut picked, mut pasted, mut voice) = (false, crate::attach::Acts::default(), false, Vec::new(), None, None);
            crate::composer::show(ui, "", draft, crate::composer::Mode::Send, pending.as_mut(), &mut cancel, &mut acts, &mut poll, &mut picked, &mut pasted, None, &mut voice, &[], &mut Vec::new(), Some((panel, avatars)), t);
            for path in picked {
                let (name, data) = (path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), std::fs::read(&path).unwrap_or_default());
                match pending {
                    Some(p) => { p.push(name, data); }
                    None => *pending = Some(crate::attach::Pending::single(name, data, None)),
                }
            }
            if acts.clear { *pending = None; }
        });
    });
}

/// The list is global: the tests that fill it take turns.
#[cfg(test)]
pub static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_list_keeps_the_thumbnails_it_already_has_and_is_capped() {
        let _turn = lock(&TEST_LOCK);
        set_items(vec![("a".into(), false), ("b".into(), true)]);
        set_thumb("b", vec![1, 2]);
        set_items((0..MAX + 5).map(|i| (if i == 3 { "b".to_owned() } else { format!("n{i}") }, false)).collect());
        let items = lock(&ITEMS).clone();
        assert_eq!(items.len(), MAX);
        assert_eq!(items[3].jpeg.as_deref(), Some(&[1u8, 2][..]));
        assert!(items[0].jpeg.is_none());
        set_items(Vec::new());
    }
}
