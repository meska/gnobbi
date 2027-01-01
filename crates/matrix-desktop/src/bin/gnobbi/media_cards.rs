//! What an attachment looks like in the chat: the album grid, the size of a single picture, the file card and the card of an
//! upload on its way. Drawn with egui shapes only (no new icon, no image asset); sizes come from the sender's declared
//! dimensions so a row keeps its height when the picture arrives.
use crate::list::rgb;
use crate::timeline::{Acts, Pictures};
use eframe::egui::{self, Color32, CornerRadius, Rect, RichText, Vec2, pos2, vec2};
use matrix_desktop::{DemoEvent, DesignTokens, i18n};
use matrix_domain::TimelineId;
use matrix_engine::history::{MediaKind, human_size};

/// What a row is in an album: one of the rows of an album run is drawn once, on the last of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Single,
    /// Not drawn: the leader shows it.
    Hidden,
    /// Draws the whole run, which starts at this row index.
    Leader(usize),
}

/// The album a picture or video belongs to, with who sent it: consecutive rows with the same key are one album (file cards never join one).
fn album_key(e: &DemoEvent) -> Option<(bool, &str, &str)> {
    let media = e.media.as_ref()?;
    let album = media.album.as_ref()?;
    if e.status || e.redacted || !matches!(e.id.id, TimelineId::Server(_)) || !matches!(media.kind, MediaKind::Image | MediaKind::Video) {
        return None;
    }
    Some((e.outgoing, e.sender.as_ref().map_or("", |s| s.id.as_str()), album.id.as_str()))
}

/// A row that says something of its own: a caption, reactions or a thread.
fn carries_content(e: &DemoEvent) -> bool {
    !e.text.is_empty() || !e.reactions.is_empty() || e.thread.is_some()
}

/// The role of every row. A run of one (the rest of its album is missing or not loaded yet) stays a single row.
pub fn album_roles(events: &[DemoEvent]) -> Vec<Role> {
    let mut roles = vec![Role::Single; events.len()];
    let mut start = 0;
    while start < events.len() {
        let key = album_key(&events[start]);
        let mut end = start + 1;
        // The mark is the sender's word: a run holds at most `count` (and 10) items, with growing indexes, and a row that
        // carries text, reactions or a thread ends it, so such a row is always drawn (as the leader), never hidden.
        let album = |e: &DemoEvent| e.media.as_ref().and_then(|m| m.album.as_ref()).map(|a| (a.index, a.count));
        let cap = album(&events[start]).map_or(1, |(_, count)| usize::from(count).clamp(1, 10));
        while key.is_some()
            && end < events.len()
            && end - start < cap
            && album_key(&events[end]) == key
            && album(&events[end]).map(|a| a.0) > album(&events[end - 1]).map(|a| a.0)
            && !carries_content(&events[end - 1])
            // One bubble sits under one date line: a new day starts a new run.
            && !matrix_desktop::time_fmt::starts_day(Some(events[end - 1].timestamp_ms), events[end].timestamp_ms)
        {
            end += 1;
        }
        if end - start > 1 {
            roles[start..end - 1].fill(Role::Hidden);
            roles[end - 1] = Role::Leader(start);
        }
        start = end;
    }
    roles
}

/// Rows of an album of `n` pictures, by how many cells each holds; two landscape pictures stack, anything else sits side by side.
fn row_pattern(aspects: &[f32]) -> Vec<usize> {
    match aspects.len() {
        0 => vec![],
        1 => vec![1],
        2 if aspects.iter().all(|a| *a > 1.2) => vec![1, 1],
        2 => vec![2],
        3 => vec![1, 2],
        4 => vec![2, 2],
        5 => vec![2, 3],
        6 => vec![3, 3],
        7 => vec![1, 3, 3],
        8 => vec![2, 3, 3],
        9 => vec![3, 3, 3],
        _ => vec![1, 3, 3, 3],
    }
}

/// Cells (relative to the grid's top-left) of an album whose pictures have these width/height ratios, in a column `width` wide,
/// and the grid's height. Every row spans the full width; a cell crops its picture to fit.
pub fn grid(aspects: &[f32], width: f32, gap: f32) -> (Vec<Rect>, f32) {
    let aspects: Vec<f32> = aspects.iter().map(|a| if a.is_finite() { a.clamp(0.66, 1.8) } else { 1. }).collect();
    let (mut cells, mut y, mut at) = (Vec::with_capacity(aspects.len()), 0., 0);
    for (r, count) in row_pattern(&aspects).into_iter().enumerate() {
        let row = &aspects[at..at + count];
        let free = width - gap * (count as f32 - 1.);
        // Shared height of the row, kept in a sane range.
        let h = (free / row.iter().sum::<f32>()).clamp(60., if count == 1 { width * 0.8 } else { width * 0.55 });
        let sum: f32 = row.iter().sum();
        let mut x = 0.;
        for a in row {
            let w = free * a / sum;
            cells.push(Rect::from_min_size(pos2(x, y), vec2(w, h)));
            x += w + gap;
        }
        y += h + if r + 1 < row_pattern(&aspects).len() { gap } else { 0. };
        at += count;
    }
    (cells, y)
}

/// The part of a `tex` x `tex` picture a cell of `cell` shape shows: the centre, as the cell is filled (uv rectangle).
pub fn cover(tex: Vec2, cell: Vec2) -> Rect {
    let (ta, ca) = (tex.x / tex.y, cell.x / cell.y);
    let full = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
    if !ta.is_finite() || !ca.is_finite() || ta <= 0. || ca <= 0. {
        full
    } else if ta > ca {
        let w = ca / ta;
        Rect::from_min_max(pos2((1. - w) / 2., 0.), pos2((1. + w) / 2., 1.))
    } else {
        let h = ta / ca;
        Rect::from_min_max(pos2(0., (1. - h) / 2.), pos2(1., (1. + h) / 2.))
    }
}

/// Ratio of a picture event: the sender's declared size, else the loaded thumbnail, else a square. A video goes by its
/// thumbnail first: some senders declare the size of the recorded pictures, before the track's turn.
fn aspect_of(e: &DemoEvent, pictures: &Pictures) -> f32 {
    let from = |w: f32, h: f32| (h > 0.).then(|| w / h);
    let declared = e.media.as_ref().and_then(|m| m.dims).and_then(|(w, h)| from(w as f32, h as f32));
    let loaded = match &e.id.id {
        TimelineId::Server(id) => pictures.get(id).and_then(|t| from(t.size_vec2().x, t.size_vec2().y)),
        _ => None,
    };
    let video = e.media.as_ref().is_some_and(|m| m.kind == MediaKind::Video);
    let (first, second) = if video { (loaded, declared) } else { (declared, loaded) };
    first.or(second).unwrap_or(1.)
}

/// The play disc over a video's picture, and its length in a small pill.
fn play_badge(ui: &egui::Ui, rect: Rect, duration: Option<&str>) {
    let p = ui.painter();
    let c = rect.center();
    p.circle_filled(c, 20., Color32::from_black_alpha(140));
    crate::icons::paint(p, c, crate::icons::Icon::Play, true, 20., Color32::WHITE);
    if let Some(d) = duration {
        let galley = p.layout_no_wrap(d.to_owned(), egui::FontId::proportional(crate::metrics::get().secondary), Color32::WHITE);
        // Tight padding: the label covers no more of the picture than it needs to be read.
        let pill = Rect::from_min_size(rect.left_bottom() + vec2(6., -galley.size().y - 8.), galley.size() + vec2(6., 2.));
        p.rect_filled(pill, 8., Color32::from_black_alpha(140));
        p.galley(pill.min + vec2(3., 1.), galley, Color32::WHITE);
    }
}

/// One picture (or video) cell: its thumbnail cropped to the cell, or an empty tile while it loads. A click opens the viewer on it.
fn cell(ui: &mut egui::Ui, rect: Rect, e: &DemoEvent, pictures: &Pictures, acts: &mut Acts, t: &DesignTokens) {
    let TimelineId::Server(id) = &e.id.id else { return };
    let video = e.media.as_ref().is_some_and(|m| m.kind == MediaKind::Video);
    let round = CornerRadius::same(6);
    match pictures.get(id) {
        Some(tex) => {
            egui::Image::new(tex).uv(cover(tex.size_vec2(), rect.size())).fit_to_exact_size(rect.size()).corner_radius(round).paint_at(ui, rect);
        }
        None => {
            waiting_fill(ui.painter(), rect, round, t);
            if !video && !is_failed(ui.ctx(), id.as_str()) { placeholder_icon(ui.painter(), rect, rgb(t.secondary)); }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
    let failed = !pictures.contains_key(id) && is_failed(ui.ctx(), id.as_str());
    if video && !failed {
        play_badge(ui, rect, e.video.as_ref().and_then(|v| v.duration.as_deref()));
    }
    let resp = crate::metrics::clickable(ui.interact(rect, ui.id().with(("album-cell", id.as_str())), egui::Sense::click()));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, i18n::t(if video { "Video" } else { "Image" })));
    if resp.clicked() {
        acts.picture = Some((id.clone(), video, e.attachment_name.clone().unwrap_or_else(|| i18n::t(if video { "video" } else { "image" }).into())));
    }
    if failed { retry_button(ui, rect, id.as_str(), t); }
    // Drawn last, so that a press on it is the pill's and not the cell's.
    if pictures.get(id).is_none() || video {
        tile_pill(ui, rect, e, acts);
    }
}

/// One square cell of the shared-media grid: the thumbnail cropped to the centre (an empty tile while it loads), the play disc on a
/// video. True when it was clicked.
pub fn square_cell(ui: &mut egui::Ui, rect: Rect, tex: Option<&egui::TextureHandle>, video: Option<Option<&str>>, key: &str, t: &DesignTokens) -> bool {
    let round = CornerRadius::same(6);
    match tex {
        Some(tex) => {
            egui::Image::new(tex).uv(cover(tex.size_vec2(), rect.size())).fit_to_exact_size(rect.size()).corner_radius(round).paint_at(ui, rect);
        }
        None => {
            waiting_fill(ui.painter(), rect, round, t);
            if video.is_none() && !is_failed(ui.ctx(), key) { placeholder_icon(ui.painter(), rect, rgb(t.secondary)); }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
    let failed = tex.is_none() && is_failed(ui.ctx(), key);
    if let Some(duration) = video.filter(|_| !failed) {
        play_badge(ui, rect, duration);
    }
    let resp = crate::metrics::clickable(ui.interact(rect, ui.id().with(("shared-cell", key)), egui::Sense::click()));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, i18n::t(if video.is_some() { "Video" } else { "Image" })));
    let opened = crate::touch_list::tapped(&resp);
    if failed { retry_button(ui, rect, key, t); }
    opened
}

/// The album: its pictures and videos in a grid of `width`. Files of an album (sent with «Send as file») stay one card each.
pub fn album(ui: &mut egui::Ui, items: &[DemoEvent], pictures: &Pictures, width: f32, acts: &mut Acts, t: &DesignTokens) {
    let aspects: Vec<f32> = items.iter().map(|e| aspect_of(e, pictures)).collect();
    let (cells, height) = grid(&aspects, width, 2.);
    let (outer, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    for (e, cell_rect) in items.iter().zip(cells) {
        cell(ui, cell_rect.translate(outer.min.to_vec2()), e, pictures, acts, t);
    }
}

fn column_key() -> egui::Id { egui::Id::new("preview-column") }

/// The chosen preview size, kept on the context so that rows need no extra argument.
pub fn set_size(ctx: &egui::Context, size: matrix_desktop::PreviewSize) {
    let width = crate::timeline::PIC_COLUMN * size.percent() as f32 / 100.;
    ctx.data_mut(|d| d.insert_temp(column_key(), width));
}

/// Width of the column of pictures and videos (not stickers).
pub fn column(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp(column_key())).unwrap_or(crate::timeline::PIC_COLUMN)
}

/// The box a loaded preview fits in: the 4:3 of the thumbnails, square for a moving picture.
pub fn fit_box(column: f32, animated: bool) -> Vec2 {
    vec2(column, if animated { column } else { column * 0.75 })
}

/// Size a single picture takes: its loaded thumbnail (never enlarged) within `fit`, else its declared shape in a 4:3 box as
/// wide as `fit`, so the row does not change height when the picture arrives.
pub fn single_size(dims: Option<(u32, u32)>, loaded: Option<Vec2>, avail: f32, fit: Vec2) -> Vec2 {
    let width = avail.min(fit.x);
    match (loaded, dims) {
        (Some(tex), _) => tex * (width / tex.x).min(1.).min(fit.y / tex.y),
        (None, Some((w, h))) if w > 0 && h > 0 => {
            let shape = vec2(w as f32, h as f32);
            shape * (width / shape.x).min(fit.x * 0.75 / shape.y)
        }
        _ => vec2(width, fit.x * 0.5),
    }
}

/// The fullscreen icon in the top right corner of a video's picture, drawn with plain strokes; true when it was pressed.
pub fn fullscreen_icon(ui: &mut egui::Ui, rect: Rect, key: &str) -> bool {
    const DISC: f32 = 28.;
    let c = rect.right_top() + vec2(-8. - DISC / 2., 8. + DISC / 2.);
    let resp = crate::metrics::clickable(ui.interact(Rect::from_center_size(c, Vec2::splat(crate::mobile::target(DISC))), ui.id().with(("fullscreen", key)), egui::Sense::click()));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, i18n::t("Fullscreen")));
    let p = ui.painter();
    p.circle_filled(c, DISC / 2., Color32::from_black_alpha(if resp.hovered() || resp.has_focus() { 190 } else { 140 }));
    if resp.has_focus() {
        p.circle_stroke(c, DISC / 2., ui.visuals().selection.stroke);
    }
    let stroke = egui::Stroke::new(1.6, Color32::WHITE);
    for (sx, sy) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
        let corner = c + vec2(sx * 5.5, sy * 5.5);
        p.line_segment([corner, corner - vec2(sx * 4., 0.)], stroke);
        p.line_segment([corner, corner - vec2(0., sy * 4.)], stroke);
    }
    resp.clicked()
}

/// Play disc of a single video over its picture.
pub fn video_badge(ui: &egui::Ui, rect: Rect, e: &DemoEvent) {
    play_badge(ui, rect, e.video.as_ref().and_then(|v| v.duration.as_deref()));
}

/// Where the icon of a waiting picture goes: centred in the tile, a third of its short side, 48 at most, so it never leaves a small tile.
pub fn placeholder_icon_rect(tile: Rect) -> Rect {
    Rect::from_center_size(tile.center(), Vec2::splat((tile.width().min(tile.height()) / 3.).min(48.)))
}

/// The «image» glyph of a picture still to come or without a preview.
pub fn placeholder_icon(p: &egui::Painter, tile: Rect, color: Color32) {
    let r = placeholder_icon_rect(tile);
    crate::icons::paint(p, r.center(), crate::icons::Icon::Image, false, r.width(), color);
}

/// An empty tile of the shape of a picture still to come.
pub fn tile(ui: &mut egui::Ui, size: Vec2, t: &DesignTokens) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    waiting_fill(ui.painter(), rect, 8., t);
    resp
}

/// The body of a tile without its picture: a fill and an edge that stand out on every theme's background.
fn waiting_fill(p: &egui::Painter, rect: Rect, round: impl Into<CornerRadius>, t: &DesignTokens) {
    p.rect(rect, round, rgb(t.input), egui::Stroke::new(1., rgb(t.border)), egui::StrokeKind::Inside);
}

fn failed_key() -> egui::Id { egui::Id::new("thumb-failed") }
fn retry_key() -> egui::Id { egui::Id::new("thumb-retry") }

/// The events whose thumbnail could not be read, as the session knows them this frame.
pub fn set_failed(ctx: &egui::Context, ids: std::collections::HashSet<String>) {
    ctx.data_mut(|d| d.insert_temp(failed_key(), std::sync::Arc::new(ids)));
}

pub fn is_failed(ctx: &egui::Context, id: &str) -> bool {
    ctx.data(|d| d.get_temp::<std::sync::Arc<std::collections::HashSet<String>>>(failed_key())).is_some_and(|f| f.contains(id))
}

/// The «Retry» presses since the last call.
pub fn take_retries(ctx: &egui::Context) -> Vec<String> {
    ctx.data_mut(|d| d.remove_temp::<Vec<String>>(retry_key())).unwrap_or_default()
}

/// The «Retry» button in the middle of a failed tile. Call it after the tile's own click sense, so the press is this one's;
/// a press elsewhere on the tile still opens the viewer.
pub fn retry_button(ui: &mut egui::Ui, tile: Rect, id: &str, t: &DesignTokens) {
    let side = crate::mobile::target(32.).min(tile.width()).min(tile.height());
    let rect = Rect::from_center_size(tile.center(), Vec2::splat(side));
    let resp = crate::icons::button_ink(ui, rect, ui.id().with(("thumb-retry", id)), crate::icons::Icon::ArrowClockwise, false, side * 0.6, i18n::t("Retry"), Some(rgb(t.error)), true, true, 1.);
    if crate::touch_list::tapped(&resp) {
        press_retry(ui.ctx(), id);
    }
}

pub fn press_retry(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<String>>(retry_key()).push(id.to_owned()));
    ctx.request_repaint();
}

/// What the download pill of a tile asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pill {
    Idle,
    Start,
    Cancel,
}

/// The download button on the corner of a picture or video tile: the arrow and the size («↓ 8.2 MB»), or, while it runs, the bytes
/// received over the total with a bar and a cross that cancels. `running` is `(received, total)` of this very file.
pub fn download_pill(ui: &mut egui::Ui, tile: Rect, size: Option<u64>, running: Option<(u64, Option<u64>)>, key: &str) -> Pill {
    let label = match running {
        Some((got, total)) => progress_text(got, total),
        None => size.map_or_else(String::new, human_size),
    };
    let galley = ui.painter().layout_no_wrap(label, egui::FontId::proportional(12.), Color32::WHITE);
    let (icon, pad, height) = (14., 8., 26.);
    let width = if galley.size().x > 0. { pad + icon + 4. + galley.size().x + pad } else { pad + icon + pad };
    let pill = Rect::from_min_size(tile.min + vec2(8., 11.), vec2(width.min((tile.width() - 16.).max(height)), height));
    // Pressable over at least 44 pt, whatever the pill's own size.
    let hit = Rect::from_center_size(pill.center(), vec2(pill.width().max(44.), 44.));
    let resp = crate::metrics::clickable(ui.interact(hit, ui.id().with(("download-pill", key)), egui::Sense::click()));
    let name = format!("{} {}", i18n::t(if running.is_some() { "Cancel" } else { "Download" }), galley.text());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.trim()));
    let p = ui.painter();
    p.rect_filled(pill, height / 2., Color32::from_black_alpha(if resp.hovered() { 190 } else { 150 }));
    let icon_at = pos2(pill.left() + pad + icon / 2., pill.center().y);
    crate::icons::paint(p, icon_at, if running.is_some() { crate::icons::Icon::X } else { crate::icons::Icon::DownloadSimple }, false, icon, Color32::WHITE);
    if galley.size().x > 0. {
        let at = pos2(pill.left() + pad + icon + 4., pill.center().y - galley.size().y / 2.);
        p.galley(at, galley, Color32::WHITE);
    }
    if let Some(done) = running.and_then(|(got, total)| fraction(got, total)) {
        p.rect_filled(Rect::from_min_size(pill.left_bottom() - vec2(0., 3.), vec2(pill.width() * done, 3.)), 1.5, Color32::WHITE);
    }
    match (resp.clicked(), running.is_some()) {
        (true, true) => Pill::Cancel,
        (true, false) => Pill::Start,
        _ => Pill::Idle,
    }
}

/// The pill of `e`'s tile, from what the app says: the button while it is held back, the progress while it comes. Sets what was asked.
pub fn tile_pill(ui: &mut egui::Ui, tile: Rect, e: &DemoEvent, acts: &mut Acts) {
    let (Some(auto), TimelineId::Server(id), Some(media)) = (&acts.auto, &e.id.id, &e.media) else { return };
    let running = acts.transfer.as_ref().filter(|(t, ..)| t == id).map(|(_, got, total)| (*got, total.or(e.attachment_size)));
    let Some(size) = auto.button(e).or(running.map(|_| e.attachment_size)) else { return };
    match download_pill(ui, tile, size, running, id.as_str()) {
        Pill::Start => acts.fetch = matrix_desktop::auto_download::Kind::of(media.kind).map(|k| (id.clone(), k)),
        Pill::Cancel => acts.cancel_transfer = true,
        Pill::Idle => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family { Document, Sheet, Archive, Picture, Audio, Video, Other }

fn family(name: &str) -> (Family, String) {
    let ext = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_ascii_lowercase());
    let f = match ext.as_str() {
        "pdf" | "doc" | "docx" | "odt" | "txt" | "rtf" | "md" | "pages" => Family::Document,
        "xls" | "xlsx" | "csv" | "ods" | "numbers" => Family::Sheet,
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" => Family::Archive,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "heic" | "svg" => Family::Picture,
        "mp3" | "ogg" | "m4a" | "wav" | "flac" | "opus" => Family::Audio,
        "mp4" | "mov" | "mkv" | "webm" | "avi" => Family::Video,
        _ => Family::Other,
    };
    (f, ext.chars().take(4).collect::<String>().to_uppercase())
}

fn file_colour(family: Family) -> u32 {
    use matrix_domain::design as d;
    match family {
        Family::Document => d::FILE_DOCUMENT,
        Family::Sheet => d::FILE_SHEET,
        Family::Archive => d::FILE_ARCHIVE,
        Family::Picture => d::FILE_PICTURE,
        Family::Audio => d::FILE_AUDIO,
        Family::Video => d::FILE_VIDEO,
        Family::Other => d::FILE_OTHER,
    }
}

/// A page with a folded corner and the extension on it; the colour tells the family of file.
pub fn file_glyph(ui: &egui::Ui, rect: Rect, name: &str) {
    let (family, ext) = family(name);
    let ink = rgb(file_colour(family));
    let p = ui.painter();
    let fold = rect.width() * 0.3;
    let (l, r, top, b) = (rect.left(), rect.right(), rect.top(), rect.bottom());
    p.add(egui::Shape::convex_polygon(vec![pos2(l, top), pos2(r - fold, top), pos2(r, top + fold), pos2(r, b), pos2(l, b)], ink, egui::Stroke::NONE));
    p.add(egui::Shape::convex_polygon(vec![pos2(r - fold, top), pos2(r, top + fold), pos2(r - fold, top + fold)], Color32::from_white_alpha(70), egui::Stroke::NONE));
    if !ext.is_empty() {
        p.text(pos2(rect.center().x, rect.bottom() - rect.height() * 0.3), egui::Align2::CENTER_CENTER, ext, egui::FontId::proportional(rect.width() * 0.28), Color32::WHITE);
    }
}

/// Bytes as «received / total» (just «received» when the total is not known).
pub fn progress_text(received: u64, total: Option<u64>) -> String {
    match total {
        Some(total) => format!("{} / {}", human_size(received), human_size(total)),
        None => human_size(received),
    }
}

/// Fraction done, none while the total is unknown.
pub fn fraction(received: u64, total: Option<u64>) -> Option<f32> {
    total.filter(|t| *t > 0).map(|t| (received as f32 / t as f32).clamp(0., 1.))
}

/// Fraction of an upload; none (indeterminate) until the first byte is reported or while the total is unknown.
pub fn upload_fraction(sent: u64, total: Option<u64>) -> Option<f32> {
    if sent == 0 { None } else { fraction(sent, total) }
}

/// The part of the bar `(from, to)`, as fractions of its width, that the indeterminate segment covers at `time` seconds:
/// a segment of 30 % running to and fro, one trip every 1.6 s.
pub fn indeterminate_span(time: f64) -> (f32, f32) {
    const WIDTH: f32 = 0.3;
    const PERIOD: f64 = 1.6;
    let phase = (time.rem_euclid(PERIOD) / PERIOD) as f32;
    let from = (1. - (2. * phase - 1.).abs()) * (1. - WIDTH);
    (from, from + WIDTH)
}

pub fn indeterminate_bar(ui: &mut egui::Ui, fill: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.), egui::Sense::hover());
    let (from, to) = indeterminate_span(ui.input(|i| i.time));
    let radius = CornerRadius::same(3);
    ui.painter().rect_filled(rect, radius, ui.visuals().extreme_bg_color);
    let at = |f: f32| rect.left() + rect.width() * f;
    ui.painter().rect_filled(Rect::from_min_max(pos2(at(from), rect.top()), pos2(at(to), rect.bottom())), radius, fill);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
}

/// What the file card asked for this frame.
#[derive(Default)]
pub struct CardOut {
    pub fetch: bool,
    pub open: bool,
    /// The Export icon of a touch card: the system share sheet, only from there.
    pub share: bool,
    pub reveal: bool,
    pub save: bool,
    pub cancel: bool,
}

/// A ring of radius `r` around `c`: `frac` of the circle from the top, or a quarter turning with `time` while the total is unknown.
fn ring(p: &egui::Painter, c: egui::Pos2, r: f32, frac: Option<f32>, time: f64, ink: Color32) {
    let (from, sweep) = match frac {
        Some(f) => (-std::f32::consts::FRAC_PI_2, f.max(0.02) * std::f32::consts::TAU),
        None => ((time * 4.) as f32, std::f32::consts::FRAC_PI_2),
    };
    let points = (0..=32).map(|i| { let a = from + sweep * i as f32 / 32.; c + vec2(a.cos(), a.sin()) * r }).collect();
    p.add(egui::Shape::line(points, egui::Stroke::new(2., ink)));
}

/// On touch the card is the only control: a tap opens (or saves) the file, downloads it when held back, or cancels an active download.
/// The Export icon at its end is the one place that shares.
fn touch_file_card(ui: &mut egui::Ui, size: Option<u64>, name: &str, transfer: Option<(u64, Option<u64>)>, held: Option<Option<u64>>, t: &DesignTokens) -> CardOut {
    let mut out = CardOut::default();
    // Only what the system may open without running anything; the rest is saved.
    let openable = matrix_engine::video_file::openable_name(name).is_some();
    let share = openable && transfer.is_none() && held.is_none();
    let mut share_rect = None;
    let card = ui.scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.;
            let (glyph, _) = ui.allocate_exact_size(vec2(36., 44.), egui::Sense::hover());
            file_glyph(ui, glyph, name);
            if transfer.is_some() || held.is_some() {
                let (c, white) = (glyph.center(), Color32::WHITE);
                ui.painter().circle_filled(c, 15., Color32::from_black_alpha(150));
                match transfer {
                    Some((got, total)) => {
                        ring(ui.painter(), c, 15., fraction(got, total), ui.input(|i| i.time), white);
                        crate::icons::paint(ui.painter(), c, crate::icons::Icon::X, false, 14., white);
                        if total.is_none() { ui.ctx().request_repaint_after(std::time::Duration::from_millis(33)); }
                    }
                    None => crate::icons::paint(ui.painter(), c, crate::icons::Icon::DownloadSimple, false, 18., white),
                }
            }
            let icon = crate::metrics::get().icon;
            let end = if share { icon + ui.spacing().item_spacing.x } else { 0. };
            let width = (ui.available_width() - end).max(0.);
            ui.allocate_ui_with_layout(vec2(width, 0.), crate::dir::col(), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 2.;
                // Not selectable: a selectable label takes the click and the tap on the name would not open the card.
                ui.add(egui::Label::new(RichText::new(crate::list::clean_single_line(name)).strong()).truncate().selectable(false));
                let text = match transfer {
                    Some((got, total)) => progress_text(got, total),
                    None => size.or(held.flatten()).map_or_else(String::new, human_size),
                };
                ui.add(egui::Label::new(RichText::new(text).size(crate::metrics::get().secondary).color(rgb(t.secondary))).selectable(false));
            });
            if share {
                let (rect, _) = ui.allocate_exact_size(vec2(icon, 44.), egui::Sense::hover());
                share_rect = Some(rect.expand2(vec2(ui.spacing().item_spacing.x, 0.)));
                crate::icons::paint(ui.painter(), rect.center(), crate::icons::Icon::Export, false, icon, rgb(t.secondary));
            }
        });
    });
    let resp = crate::metrics::clickable(card.response);
    resp.widget_info(|| {
        let name = crate::list::clean_single_line(name);
        let label = match (transfer, held) {
            (Some(_), _) => format!("{}, {name}", i18n::t("Cancel")),
            (None, Some(_)) => format!("{}, {name}", i18n::t("Download")),
            (None, None) => format!("{}, {name}", i18n::t(if openable { "Open" } else { "Save" })),
        };
        egui::WidgetInfo::labeled(egui::Role::Button, true, label)
    });
    if crate::touch_list::tapped(&resp) {
        match (transfer, held) {
            (Some(_), _) => out.cancel = true,
            (None, Some(_)) => out.fetch = true,
            (None, None) if openable => {
                let on_share = share_rect.is_some_and(|r| ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| r.contains(p)));
                (out.share, out.open) = (on_share, !on_share);
            }
            (None, None) => out.save = true,
        }
    }
    out
}

/// The card of a file attachment: glyph, name, size or download progress, and at its end the actions as icons: Open / Save
/// (Cancel while it downloads). `transfer` is `(received, declared total)` of the download of this very file now running.
/// `held` is `Some(size)` while the file is not in memory and the settings keep the app from fetching it: the card then offers
/// the download icon, and Open and Save once it is here.
pub fn file_card(ui: &mut egui::Ui, size: Option<u64>, name: &str, transfer: Option<(u64, Option<u64>)>, held: Option<Option<u64>>, saved: bool, t: &DesignTokens) -> CardOut {
    if crate::mobile::touch() { return touch_file_card(ui, size, name, transfer, held, t); }
    use crate::icons::Icon;
    let mut out = CardOut::default();
    // Only what the system may open without running anything; the rest is saved.
    let open = matrix_engine::video_file::openable_name(name).is_some();
    let icons = if transfer.is_some() || held.is_some() { 1 } else { 1 + usize::from(open) + usize::from(saved) };
    // A column too narrow for glyph, name and icons side by side stacks them (only under 200 pt of timeline).
    let narrow = ui.available_width() < 160.;
    let card = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.x = 10.;
        let (glyph, _) = ui.allocate_exact_size(vec2(36., 44.), egui::Sense::hover());
        file_glyph(ui, glyph, name);
        // The text takes what the icons leave: a long name is cut before them, and they sit at the end of the card. An exact width in
        // the reading direction: a `ui.vertical` is left-aligned and in a right-to-left row would push the icons out of the card.
        let width = if narrow { ui.available_width() } else { (ui.available_width() - 10. - icons as f32 * crate::metrics::button()).max(60.) };
        ui.allocate_ui_with_layout(vec2(width, 0.), crate::dir::col(), |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 2.;
            ui.add(egui::Label::new(RichText::new(crate::list::clean_single_line(name)).strong()).truncate());
            match transfer {
                Some((got, total)) => {
                    let bar = egui::ProgressBar::new(fraction(got, total).unwrap_or(0.)).desired_height(6.).animate(total.is_none()).fill(rgb(t.accent));
                    ui.add(bar);
                    ui.label(RichText::new(progress_text(got, total)).size(crate::metrics::get().secondary).color(rgb(t.secondary)));
                }
                None => {
                    ui.label(RichText::new(size.map_or_else(String::new, human_size)).size(crate::metrics::get().secondary).color(rgb(t.secondary)));
                }
            }
        });
        let mut buttons = |ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            let icon = |ui: &mut egui::Ui, icon, label: &str| crate::icons::button(ui, icon, false, label).on_hover_text(label).clicked();
            if transfer.is_some() {
                out.cancel = icon(ui, Icon::X, i18n::t("Cancel"));
            } else if let Some(declared) = held {
                out.fetch = icon(ui, Icon::DownloadSimple, &declared.map_or_else(|| i18n::t("Download").to_owned(), human_size));
            } else {
                if open {
                    let share = cfg!(any(target_os = "ios", target_os = "android"));
                    let pressed = icon(ui, if share { Icon::Export } else { Icon::ArrowSquareOut }, i18n::t(if share { "Share" } else { "Open" }));
                    (out.share, out.open) = (share && pressed, !share && pressed);
                }
                out.save = icon(ui, Icon::DownloadSimple, i18n::t("Save"));
                if saved {
                    out.reveal = icon(ui, Icon::FolderSimple, i18n::t("Show in folder"));
                }
            }
        };
        if narrow { ui.horizontal_wrapped(buttons); } else { buttons(ui); }
    };
    if narrow { ui.vertical(card); } else { ui.horizontal(card); }
    out
}

/// The card of an attachment going out: glyph, name, bar and a cancel button. True when Cancel was pressed.
pub fn upload_card(ui: &mut egui::Ui, name: &str, sent: u64, total: u64, t: &DesignTokens) -> bool {
    let mut cancel = false;
    // The far margin puts the X in the column of the composer's mic.
    let mut margin = egui::Margin::symmetric(10, 6);
    *(if crate::dir::rtl() { &mut margin.left } else { &mut margin.right }) = crate::composer::trailing_inset(ui) as i8;
    egui::Frame::NONE.fill(rgb(t.surface)).corner_radius(CornerRadius::same(8)).inner_margin(margin).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.;
            let (glyph, _) = ui.allocate_exact_size(vec2(28., 34.), egui::Sense::hover());
            file_glyph(ui, glyph, name);
            // In the reading direction, as in `file_card`: a `ui.vertical` would push the X out of a right-to-left card.
            let width = (ui.available_width() - crate::metrics::button() - 10.).max(60.);
            ui.allocate_ui_with_layout(vec2(width, 0.), crate::dir::col(), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 2.;
                ui.add(egui::Label::new(crate::list::clean_single_line(name)).truncate());
                let total = (total > 0).then_some(total);
                // No byte reported yet: the file is being stored (and encrypted, in a room that is) before it goes out, so the card says it is busy, not «0 B».
                match upload_fraction(sent, total) {
                    Some(f) => {
                        ui.add(egui::ProgressBar::new(f).desired_height(6.).fill(rgb(t.accent)));
                        ui.label(RichText::new(progress_text(sent, total)).size(crate::metrics::get().secondary).color(rgb(t.secondary)));
                    }
                    None => {
                        indeterminate_bar(ui, rgb(t.accent));
                        ui.label(RichText::new(total.map_or_else(String::new, human_size)).size(crate::metrics::get().secondary).color(rgb(t.secondary)));
                    }
                }
            });
            cancel = crate::icons::button(ui, crate::icons::Icon::X, false, i18n::t("Cancel")).on_hover_text(i18n::t("Cancel")).clicked();
        });
    });
    cancel
}

/// Test probe: draws a screen of the real code in an egui context and presses one of its named buttons the way a finger or a
/// mouse does (pointer move, press, release), so the tests run what the user triggers and not a copy of it.
#[cfg(test)]
pub mod probe {
    use super::*;

    /// `(is a button, name, rect)` of every named node of a screen of `size`, as the screen reader sees it.
    pub fn bounds(size: Vec2, mut draw: impl FnMut(&mut egui::Ui)) -> Vec<(bool, String, Rect)> {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let mut out = None;
        for _ in 0..2 {
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), size)), ..Default::default() };
            let mut frame = ctx.run_ui(raw, |ui| draw(ui));
            frame.textures_delta.clear();
            out = Some(frame);
        }
        let nodes = out.unwrap().platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes);
        nodes.filter_map(|(_, n)| {
            let b = n.bounds()?;
            Some((n.role() == egui::accesskit::Role::Button, n.label().or(n.value())?.to_owned(), Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32))))
        }).collect()
    }

    /// `(names of the buttons, texts that appear while the pointer rests on the pressed one, i.e. its tooltip)`. `press` is the screen-reader name of the
    /// button to press; `draw` is called once per frame and keeps what the screen reports.
    pub fn press(size: Vec2, press: Option<&str>, mut draw: impl FnMut(&mut egui::Ui)) -> (Vec<String>, Vec<String>) {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx.style_mut_of(ctx.theme(), |s| { s.interaction.tooltip_delay = 0.; s.interaction.show_tooltips_only_when_still = false; });
        let (mut buttons, mut shown, mut plain) = (Vec::new(), Vec::new(), Vec::<String>::new());
        let mut at = None;
        // Let virtualized panels settle before reading their button bounds.
        for step in -4..7 {
            let pos = at.unwrap_or_default();
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            let events = match step {
                2 | 3 | 4 if at.is_some() => vec![egui::Event::PointerMoved(pos)],
                5 if at.is_some() => vec![button(true)],
                6 if at.is_some() => vec![button(false)],
                _ => vec![],
            };
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), size)), time: Some((step + 4) as f64 * 0.05), events, ..Default::default() };
            let mut frame = ctx.run_ui(raw, |ui| draw(ui));
            frame.textures_delta.clear();
            let nodes: Vec<_> = frame.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).collect();
            if step == 1 {
                let named = |n: &egui::accesskit::Node| n.label().or(n.value()).map(str::to_owned);
                plain = nodes.iter().filter(|(_, n)| n.role() != egui::accesskit::Role::Button).filter_map(|(_, n)| named(n)).collect();
                buttons = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button).filter_map(|(_, n)| named(n)).collect();
                at = press.and_then(|l| nodes.iter().find(|(_, n)| n.role() == egui::accesskit::Role::Button && named(n).as_deref() == Some(l))).and_then(|(_, n)| n.bounds()).map(|b| pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32));
                assert!(press.is_none() || at.is_some(), "no button named {press:?} among {buttons:?}");
            }
            if step == 4 {
                shown = nodes.iter().filter(|(_, n)| n.role() != egui::accesskit::Role::Button).filter_map(|(_, n)| n.label().or(n.value()).map(str::to_owned)).filter(|t| !plain.contains(t)).collect();
            }
        }
        (buttons, shown)
    }

    /// Settles `draw` (called once per frame), then taps the painted Export glyph (the touch card's share icon); false when none is painted.
    pub fn tap_export(size: Vec2, mut draw: impl FnMut(&mut egui::Ui)) -> bool {
        let ctx = crate::icons::test_context();
        let export = crate::icons::Icon::Export.ch().to_string();
        let mut at = None;
        for step in 0..14 {
            let events = match (step, at) {
                (10, Some(pos)) => vec![egui::Event::PointerMoved(pos)],
                (11, Some(pos)) => vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }],
                (12, Some(pos)) => vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }],
                _ => vec![],
            };
            let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), size)), time: Some(step as f64 * 0.05), events, ..Default::default() };
            let mut frame = ctx.run_ui(raw, |ui| draw(ui));
            frame.textures_delta.clear();
            if step == 9 {
                at = frame.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == export => Some(t.pos + t.galley.size() / 2.),
                    _ => None,
                });
            }
        }
        at.is_some()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_duration_over_a_video_covers_no_more_than_it_did_at_eleven_points() {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let eleven = 11.;
        for duration in ["0:07", "12:05", "1:02:33"] {
            let mut old = egui::Vec2::ZERO;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                old = ui.painter().layout_no_wrap(duration.into(), egui::FontId::proportional(eleven), egui::Color32::WHITE).size() + egui::vec2(10., 4.);
                super::play_badge(ui, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(120., 120.)), Some(duration));
            });
            output.textures_delta.clear();
            let pill = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) => Some(r.rect.size()),
                _ => None,
            }).expect("the pill");
            let text = output.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(x) if x.galley.text() == duration => Some(x.galley.job.sections[0].format.font_id.size),
                _ => None,
            }).expect("the duration");
            assert!(text >= crate::metrics::get().secondary, "{text}");
            assert!(pill.y <= old.y && pill.x * pill.y <= old.x * old.y * 1.05, "{duration}: {pill:?} was {old:?}");
        }
    }

    #[test]
    fn white_lettering_reads_on_every_file_colour() {
        use super::{Family as F, file_colour};
        let lum = |c: u32| {
            let ch = |v: u32| { let v = f64::from(v & 255) / 255.; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
            0.2126 * ch(c >> 16) + 0.7152 * ch(c >> 8) + 0.0722 * ch(c)
        };
        for f in [F::Document, F::Sheet, F::Archive, F::Picture, F::Audio, F::Video, F::Other] {
            let c = file_colour(f);
            assert!(1.05 / (lum(c) + 0.05) >= 4.5, "{f:?} {c:#08x} under white");
            for t in [matrix_desktop::DARK, matrix_desktop::NIGHT] {
                assert!((lum(c) + 0.05) / (lum(t.surface) + 0.05) >= 2.5, "{f:?} {c:#08x} on {:#08x}", t.surface);
            }
        }
    }

    #[test]
    fn the_placeholder_icon_is_centred_and_inside_the_tile() {
        use eframe::egui::{pos2, vec2, Rect};
        for (w, h) in [(436., 327.), (320., 240.), (1280., 600.), (30., 30.), (12., 8.), (200., 20.)] {
            let tile = Rect::from_min_size(pos2(7., 9.), vec2(w, h));
            let r = super::placeholder_icon_rect(tile);
            assert!((r.center() - tile.center()).length() < 0.01, "{w}x{h}");
            assert!(tile.contains_rect(r) && r.width() <= 48. && r.width() > 0., "{w}x{h}: {r:?}");
        }
    }
    use super::*;

    #[test]
    fn a_video_in_an_album_has_the_shape_of_its_picture_not_of_the_declared_size() {
        let ctx = crate::icons::test_context();
        let mut pictures = Pictures::new();
        let id = matrix_domain::EventId::new("$v:fixture.invalid");
        pictures.insert(id.clone(), ctx.load_texture("t", egui::ColorImage::filled([270, 480], egui::Color32::GRAY), Default::default()));
        for (kind, shape) in [(MediaKind::Video, 270. / 480.), (MediaKind::Image, 480. / 270.)] {
            let mut e = crate::timeline::test_media("$v:fixture.invalid", kind, "x", None);
            // Some clients declare the recorded size of a phone video, before the turn.
            e.media.as_mut().unwrap().dims = Some((480, 270));
            assert!((aspect_of(&e, &pictures) - shape).abs() < 0.01, "{kind:?}");
        }
    }

    fn ev(index: u8, album: Option<&str>, who: &str) -> DemoEvent {
        let scope = matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:fixture.invalid") };
        DemoEvent {
            forwarded: false,
            server_confirmed: true, redacted: false, annotation: String::new(), reactions: Vec::new(), transaction_id: None,
            id: matrix_domain::ScopedTimelineId { scope, id: TimelineId::Server(matrix_domain::EventId::new(format!("$e{index}{who}{}", album.unwrap_or("-")))) },
            text: String::new(), outgoing: false, send_state: None, timestamp_ms: 0, styles: Vec::new(), mentions: Vec::new(),
            highlighted: false, thread: None, thread_root: None, reply_to: None, status: false, status_row: None, utd: false,
            video: None, audio: None, poll: None, location: None, attachment_name: None, attachment_size: None, sender: Some(matrix_engine::history::HistorySender::new(who, None)),
            time: String::new(),
            media: Some(matrix_engine::history::Media {
                kind: MediaKind::Image,
                label: "Image".into(),
                animated: false, encrypted: false,
                thumb: None,
                sticker: None,
                dims: Some((400, 300)),
                album: album.map(|id| matrix_engine::sending::Album { id: id.into(), index, count: 3 }),
            }),
        }
    }

    #[test]
    fn a_run_of_album_rows_is_drawn_once_on_the_last_and_a_lone_one_stays_single() {
        let rows = [ev(0, Some("a"), "@x:y"), ev(1, Some("a"), "@x:y"), ev(2, Some("a"), "@x:y"), ev(0, Some("b"), "@x:y"), ev(0, None, "@x:y"), ev(0, Some("c"), "@x:y"), ev(1, Some("c"), "@z:y")];
        assert_eq!(album_roles(&rows), [Role::Hidden, Role::Hidden, Role::Leader(0), Role::Single, Role::Single, Role::Single, Role::Single]);
        // Files of an album are cards of their own.
        let file = |i| {
            let mut e = ev(i, Some("f"), "@x:y");
            e.media.as_mut().unwrap().kind = MediaKind::File;
            e
        };
        let (file, file2) = (file(0), file(1));
        assert_eq!(album_roles(&[file, file2]), [Role::Single; 2]);
        // The same album id from another sender is another album; a row in between splits the run.
        assert_eq!(album_roles(&[ev(0, Some("a"), "@x:y"), ev(0, None, "@x:y"), ev(1, Some("a"), "@x:y")]), [Role::Single; 3]);
    }

    #[test]
    fn a_marked_album_is_bounded_by_its_count_and_never_hides_a_row_with_content() {
        let who = "@x:y";
        // 12 rows with the same id but a count of 3: runs of 3, the rest of their own.
        let rows: Vec<_> = (0..12).map(|_| ev(0, Some("a"), who)).collect();
        assert!(album_roles(&rows).iter().all(|r| *r == Role::Single), "equal indexes are not an album");
        let rows: Vec<_> = (0..12).map(|i| ev(i % 3, Some("a"), who)).collect();
        let roles = album_roles(&rows);
        assert_eq!(roles[..3], [Role::Hidden, Role::Hidden, Role::Leader(0)]);
        assert_eq!(roles.iter().filter(|r| **r == Role::Hidden).count(), 8);
        // A member in the middle with text ends the run: it is drawn, not hidden.
        let mut rows = [ev(0, Some("b"), who), ev(1, Some("b"), who), ev(2, Some("b"), who)];
        rows[1].text = "@tutti".into();
        assert_eq!(album_roles(&rows), [Role::Hidden, Role::Leader(0), Role::Single]);
    }

    #[test]
    fn the_grid_fills_the_width_in_every_row_and_never_overlaps() {
        for n in 1..=10 {
            let aspects: Vec<f32> = (0..n).map(|i| [1.33, 0.75, 1., 1.78, 0.56][i % 5]).collect();
            let (cells, height) = grid(&aspects, 300., 2.);
            assert_eq!(cells.len(), n);
            for c in &cells {
                assert!(c.min.x >= -0.01 && c.max.x <= 300.01 && c.min.y >= -0.01 && c.max.y <= height + 0.01, "{n}: {c:?}");
                assert!(c.width() > 20. && c.height() >= 60., "{n}: {c:?}");
            }
            for (i, a) in cells.iter().enumerate() {
                for b in &cells[i + 1..] {
                    assert!(!a.shrink(0.5).intersects(b.shrink(0.5)), "{n}: {a:?} {b:?}");
                }
            }
            // A row ends at the right edge.
            assert!(cells.iter().any(|c| (c.max.x - 300.).abs() < 0.01));
        }
    }

    #[test]
    fn three_pictures_make_a_big_one_over_two() {
        let (cells, _) = grid(&[1.33, 1.33, 1.33], 300., 2.);
        assert!((cells[0].width() - 300.).abs() < 0.01);
        assert!(cells[1].min.y > cells[0].max.y && (cells[1].min.y - cells[2].min.y).abs() < 0.01 && cells[2].min.x > cells[1].max.x);
    }

    #[test]
    fn cover_crops_the_long_side_around_the_centre() {
        let wide = cover(vec2(400., 100.), vec2(100., 100.));
        assert!((wide.width() - 0.25).abs() < 1e-5 && (wide.center().x - 0.5).abs() < 1e-5 && wide.height() == 1.);
        let tall = cover(vec2(100., 400.), vec2(100., 100.));
        assert!((tall.height() - 0.25).abs() < 1e-5 && tall.width() == 1.);
        assert_eq!(cover(vec2(0., 0.), vec2(1., 1.)), Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)));
    }

    #[test]
    fn the_preview_size_scales_the_box_and_never_enlarges_the_picture() {
        use matrix_desktop::PreviewSize::{self, ExtraLarge, Large, Normal, Small};
        let ctx = egui::Context::default();
        assert_eq!(column(&ctx), 320., "nothing chosen yet");
        let at = |size: PreviewSize| { set_size(&ctx, size); column(&ctx) };
        assert_eq!(PreviewSize::ALL.map(at), [240., 320., 416., 512.]);
        let still = |size, tex: Vec2, avail| single_size(None, Some(tex), avail, fit_box(at(size), false)).round();
        // Normal is the look there always was, also with the larger texture a bigger size left behind.
        for (tex, want) in [(vec2(320., 240.), vec2(320., 240.)), (vec2(180., 240.), vec2(180., 240.)), (vec2(384., 512.), vec2(180., 240.))] {
            assert_eq!(still(Normal, tex, 700.), want, "{tex:?}");
        }
        assert_eq!(still(Small, vec2(320., 240.), 700.), vec2(240., 180.));
        assert_eq!(still(Small, vec2(180., 240.), 700.), vec2(135., 180.));
        assert_eq!(still(Large, vec2(416., 312.), 700.), vec2(416., 312.));
        assert_eq!(still(ExtraLarge, vec2(512., 384.), 700.), vec2(512., 384.));
        assert_eq!(still(ExtraLarge, vec2(320., 240.), 700.), vec2(320., 240.), "never enlarged");
        assert_eq!(still(ExtraLarge, vec2(512., 384.), 340.), vec2(340., 255.), "never wider than the chat");
        // A moving picture keeps its square box.
        assert_eq!(single_size(None, Some(vec2(512., 512.)), 700., fit_box(at(Normal), true)), vec2(320., 320.));
        assert_eq!(single_size(None, Some(vec2(512., 512.)), 700., fit_box(at(Small), true)), vec2(240., 240.));
        // The waiting tile has the shape and size of the picture to come.
        assert_eq!(single_size(Some((4000, 3000)), None, 700., fit_box(at(ExtraLarge), false)).round(), vec2(512., 384.));
        assert_eq!(single_size(Some((3000, 4000)), None, 700., fit_box(at(Normal), false)), vec2(180., 240.));
    }

    #[test]
    fn a_single_picture_keeps_its_shape_before_and_after_it_loads() {
        // Declared 3000x4000 (portrait): the tile has the shape the 180x240 thumbnail will have.
        let before = single_size(Some((3000, 4000)), None, 320., Vec2::splat(320.));
        let after = single_size(Some((3000, 4000)), Some(vec2(180., 240.)), 320., Vec2::splat(320.));
        assert!((before.x / before.y - after.x / after.y).abs() < 1e-3, "{before:?} {after:?}");
        assert_eq!(single_size(None, Some(vec2(320., 240.)), 200., Vec2::splat(320.)), vec2(200., 150.));
        assert_eq!(single_size(None, Some(vec2(100., 50.)), 320., Vec2::splat(320.)), vec2(100., 50.));
    }

    #[test]
    fn an_upload_with_no_byte_yet_is_indeterminate_then_it_fills() {
        assert_eq!(upload_fraction(0, Some(30 << 20)), None, "«0 B» must not be shown as a bar at rest");
        assert_eq!(upload_fraction(0, None), None);
        assert_eq!(upload_fraction(3 << 20, Some(30 << 20)), Some(0.1));
        assert_eq!(upload_fraction(5, None), None, "no total: nothing to divide by");
        assert_eq!(upload_fraction(30 << 20, Some(30 << 20)), Some(1.));
    }

    #[test]
    fn the_indeterminate_segment_moves_and_stays_inside_the_bar() {
        let spans: Vec<_> = (0..200).map(|i| indeterminate_span(i as f64 * 0.05)).collect();
        assert!(spans.iter().all(|(a, b)| *a >= 0. && *b <= 1.0001 && (b - a - 0.3).abs() < 1e-5), "{spans:?}");
        assert!(spans.windows(2).any(|w| w[0].0 != w[1].0), "it must move");
        let (first, mid) = (indeterminate_span(0.), indeterminate_span(0.8));
        assert!(first.0.abs() < 1e-6 && (mid.1 - 1.).abs() < 1e-5, "it runs from one end to the other: {first:?} {mid:?}");
    }

    #[test]
    fn the_upload_card_keeps_repainting_while_it_prepares() {
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let frame = |sent: u64| {
            let ctx = egui::Context::default();
            let mut out = None;
            for _ in 0..2 {
                let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(400., 200.))), ..Default::default() };
                let mut frame = ctx.run_ui(raw, |ui| { upload_card(ui, "grande.bin", sent, 30 << 20, &tokens); });
                frame.textures_delta.clear();
                out = Some(frame);
            }
            out.unwrap().viewport_output.values().next().map(|v| v.repaint_delay).unwrap()
        };
        assert!(frame(0) <= std::time::Duration::from_millis(33), "the card keeps repainting while it prepares");
        frame(1 << 20); // the determinate bar draws too
    }

    #[test]
    fn the_desktop_file_card_actions_are_named_icons_at_its_end() {
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let name = "Relazione annuale con un nome davvero molto lungo che non sta nella card.pdf";
        // (label, x0, x1, height) of every named node of the card, 260 pt wide.
        let nodes = |transfer, held, saved| {
            let ctx = crate::icons::test_context();
            ctx.enable_accesskit();
            crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
            let mut out = None;
            for _ in 0..2 {
                let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(260., 200.))), ..Default::default() };
                let mut frame = ctx.run_ui(raw, |ui| { file_card(ui, Some(5 << 20), name, transfer, held, saved, &tokens); });
                frame.textures_delta.clear();
                out = Some(frame);
            }
            let nodes = out.unwrap().platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes);
            nodes.filter_map(|(_, n)| Some((n.role() == egui::accesskit::Role::Button, n.label().or(n.value())?.to_owned(), n.bounds()?))).map(|(button, l, b)| (button, l, b.x0 as f32, b.x1 as f32, (b.y1 - b.y0) as f32)).collect::<Vec<_>>()
        };
        let labels = |n: &[(bool, String, f32, f32, f32)]| n.iter().filter(|n| n.0).map(|n| n.1.clone()).collect::<Vec<_>>();
        let (here, loading, held) = (nodes(None, None, true), nodes(Some((1 << 20, None)), None, false), nodes(None, Some(None), false));
        assert_eq!(labels(&here), ["Open", "Save", "Show in folder"]);
        assert_eq!(labels(&loading), ["Cancel"]);
        assert_eq!(labels(&held), ["Download"]);
        let text_end = here.iter().find(|n| n.1.contains("Relazione")).expect("the name").3;
        for (_, label, x0, x1, h) in here.iter().filter(|n| n.0) {
            let side = crate::metrics::button();
            assert!(x1 - x0 >= side - 0.5 && *h >= side - 0.5, "«{label}» is a desktop target: {x0}..{x1} x {h}");
            assert!(*x0 >= text_end, "«{label}» starts after the name: {x0} < {text_end}");
        }
    }

    #[test]
    fn touch_file_card_has_one_named_target_and_taps_its_name() {
        crate::mobile::FORCE_TOUCH.set(true);
        let flags = |o: &CardOut| [o.open, o.save, o.fetch, o.cancel, o.share];
        for (name, transfer, held, label, expected) in [
            ("a.pdf", None, None, "Open, a.pdf", [true, false, false, false, false]),
            ("a.exe", None, None, "Save, a.exe", [false, true, false, false, false]),
            ("a.pdf", None, Some(Some(4096)), "Download, a.pdf", [false, false, true, false, false]),
            ("a.pdf", Some((1, None)), None, "Cancel, a.pdf", [false, false, false, true, false]),
        ] {
            let draw = |ui: &mut egui::Ui| file_card(ui, Some(4096), name, transfer, held, true, &matrix_desktop::DARK);
            let nodes = probe::bounds(vec2(320., 120.), |ui| { draw(ui); });
            let buttons: Vec<_> = nodes.iter().filter(|n| n.0).collect();
            assert_eq!(buttons.iter().map(|n| n.1.as_str()).collect::<Vec<_>>(), [label]);
            assert!(buttons[0].2.height() >= 44.);
            let text = nodes.iter().find(|n| !n.0 && n.1 == name).expect("visible filename");
            let ctx = crate::icons::test_context();
            let mut action = CardOut::default();
            let mut frame = |events| {
                let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(320., 120.))), events, ..Default::default() }, |ui| action = draw(ui));
                output.textures_delta.clear();
                (flags(&action), output.shapes)
            };
            frame(vec![]);
            let (_, shapes) = frame(vec![]);
            let export = crate::icons::Icon::Export.ch().to_string();
            let glyph = shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == export => Some(t.pos + t.galley.size() / 2.),
                _ => None,
            });
            assert_eq!(glyph.is_some(), expected[0], "Export is painted only when ready to share");
            // The body opens; only the Export icon shares (one tap, one action).
            for (at, expected) in std::iter::once((text.2.center(), expected)).chain(glyph.map(|g| (g, [false, false, false, false, true]))) {
                assert!(buttons[0].2.contains(at), "part of the same target: {label}");
                let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
                frame(vec![egui::Event::PointerMoved(at)]);
                frame(vec![button(true)]);
                assert_eq!(frame(vec![button(false)]).0, expected, "tap on the card: {label}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// The card as the timeline and the shared panel call it: one of its icons pressed, what `CardOut` says came out.
    fn pressed(name: &str, transfer: Option<(u64, Option<u64>)>, held: Option<Option<u64>>, saved: bool, label: &str) -> (CardOut, Vec<String>) {
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let mut out = CardOut::default();
        let (_, tip) = probe::press(vec2(360., 120.), Some(label), |ui| {
            let c = file_card(ui, Some(5 << 20), name, transfer, held, saved, &tokens);
            (out.open, out.save, out.reveal, out.fetch, out.cancel) = (out.open | c.open, out.save | c.save, out.reveal | c.reveal, out.fetch | c.fetch, out.cancel | c.cancel);
        });
        (out, tip)
    }

    #[test]
    fn every_icon_of_the_file_card_raises_its_own_action_and_only_that_one() {
        let flags = |o: &CardOut| [o.open, o.save, o.reveal, o.fetch, o.cancel];
        // (state, label of the icon pressed, index in [open, save, reveal, fetch, cancel])
        let (a, b) = ("a.pdf", "a.exe");
        let cases = [
            ("here", pressed(a, None, None, false, i18n::t("Open")), 0),
            ("here", pressed(a, None, None, false, i18n::t("Save")), 1),
            ("saved", pressed(a, None, None, true, i18n::t("Show in folder")), 2),
            ("saved", pressed(a, None, None, true, i18n::t("Open")), 0),
            ("saved", pressed(a, None, None, true, i18n::t("Save")), 1),
            ("not openable", pressed(b, None, None, false, i18n::t("Save")), 1),
            ("held, size known", pressed(a, None, Some(Some(7 << 20)), false, &human_size(7 << 20)), 3),
            ("held, size unknown", pressed(a, None, Some(None), false, i18n::t("Download")), 3),
            ("downloading", pressed(a, Some((1 << 20, Some(5 << 20))), None, false, i18n::t("Cancel")), 4),
            ("downloading, no total", pressed(a, Some((1 << 20, None)), None, false, i18n::t("Cancel")), 4),
        ];
        for (state, (out, tip), index) in cases {
            let mut expected = [false; 5];
            expected[index] = true;
            assert_eq!(flags(&out), expected, "{state}");
            assert_eq!(tip.len(), 1, "{state}: the tooltip is the name of the action and nothing else, got {tip:?}");
        }
    }

    #[test]
    fn the_file_card_names_and_tooltips_are_the_existing_strings_and_there_is_no_help_text() {
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let names = |transfer, held, saved, name| probe::press(vec2(360., 120.), None, |ui| { file_card(ui, Some(5 << 20), name, transfer, held, saved, &tokens); }).0;
        assert_eq!(names(None, None, true, "a.pdf"), [i18n::t("Open"), i18n::t("Save"), i18n::t("Show in folder")]);
        assert_eq!(names(None, None, false, "a.exe"), [i18n::t("Save")]);
        assert_eq!(names(Some((1, None)), None, false, "a.pdf"), [i18n::t("Cancel")]);
        assert_eq!(names(None, Some(None), false, "a.pdf"), [i18n::t("Download")]);
        // The hover text of each icon is its own name: no sentence explaining it.
        for label in [i18n::t("Open"), i18n::t("Save"), i18n::t("Show in folder")] {
            assert_eq!(pressed("a.pdf", None, None, true, label).1, [label]);
        }
    }

    #[test]
    fn the_upload_card_cancel_icon_reports_the_cancel_and_has_the_cancel_tooltip() {
        let tokens = matrix_desktop::Theme::Dark.tokens();
        let mut cancelled = false;
        let (buttons, tip) = probe::press(vec2(360., 120.), Some(i18n::t("Cancel")), |ui| cancelled |= upload_card(ui, "grande.bin", 1 << 20, 30 << 20, &tokens));
        assert_eq!(buttons, [i18n::t("Cancel")]);
        assert_eq!(tip, [i18n::t("Cancel")]);
        assert!(cancelled);
        let mut idle = false;
        probe::press(vec2(360., 120.), None, |ui| idle |= upload_card(ui, "grande.bin", 1 << 20, 30 << 20, &tokens));
        assert!(!idle, "nothing pressed: no cancel");
    }

    #[test]
    fn file_families_follow_the_extension() {
        assert_eq!(family("Relazione.PDF"), (Family::Document, "PDF".into()));
        assert_eq!(family("a.tar.gz"), (Family::Archive, "GZ".into()));
        assert_eq!(family("senzaestensione"), (Family::Other, String::new()));
        assert_eq!(progress_text(1_048_576, Some(5_242_880)), "1.0 MB / 5.0 MB");
        assert_eq!(fraction(1, Some(4)), Some(0.25));
        assert_eq!(fraction(1, None), None);
        assert_eq!(fraction(9, Some(4)), Some(1.));
    }
}
