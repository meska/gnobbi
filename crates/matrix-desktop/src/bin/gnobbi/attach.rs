//! What is about to be sent as attachments: the pending files of a composer (picked, dropped or pasted), the preview card
//! above the bar with their thumbnails, and the menu popup behind the paperclip. The caption is the composer's own
//! text; sending turns the list into one `Attachment` per file (an album when there are several).
use crate::icons::Icon;
use eframe::egui;
use matrix_desktop::i18n;
use matrix_engine::sending::{Album, Attachment, Delivery, Voice};

/// As many files as Telegram puts in one album.
pub const MAX_ITEMS: usize = matrix_desktop::paste_files::MAX_FILES;

pub struct Item {
    pub name: String,
    pub data: Vec<u8>,
    /// The thumbnail, decoded on first draw and kept in memory only (`Some(None)`: not a picture).
    thumb: Option<Option<egui::TextureHandle>>,
    /// The thumbnail of a GIF/WebP/APNG moves.
    anim: crate::animation::Owned,
    /// UTF-8 text (the error log, a note): a click on its box shows it before it goes out.
    text: bool,
}

impl Item {
    fn new(name: String, data: Vec<u8>) -> Self {
        let text = std::str::from_utf8(&data).is_ok_and(|s| !s.contains('\0'));
        Self { name, data, thumb: None, anim: Default::default(), text }
    }
}

#[derive(Default)]
pub struct Pending {
    pub items: Vec<Item>,
    /// «Send as file»: every item goes out as an uncompressed `m.file`; otherwise pictures and videos as media.
    pub as_file: bool,
    /// A recorded voice note (one item, no card).
    pub voice: Option<Voice>,
    /// The text file open for reading.
    pub shown: Option<usize>,
}

impl Pending {
    pub fn single(name: String, data: Vec<u8>, voice: Option<Voice>) -> Self {
        Self { items: vec![Item::new(name, data)], as_file: false, voice, shown: None }
    }

    /// Adds a file; false when the album is full.
    pub fn push(&mut self, name: String, data: Vec<u8>) -> bool {
        let room = self.items.len() < MAX_ITEMS && self.voice.is_none();
        if room {
            self.items.push(Item::new(name, data));
        }
        room
    }

    /// One attachment per file, in order; with more than one they share an album id (index and count).
    pub fn into_attachments(self) -> Vec<Attachment> {
        let count = self.items.len();
        let id = matrix_engine::sending::fresh_transaction_id().as_str().to_owned();
        let delivery = if self.as_file { Delivery::File } else { Delivery::Compressed };
        let mut voice = self.voice;
        self.items
            .into_iter()
            .enumerate()
            .map(|(i, item)| Attachment {
                filename: item.name,
                data: item.data,
                delivery: if voice.is_some() { Delivery::Original } else { delivery },
                voice: voice.take(),
                album: (count > 1).then(|| Album { id: id.clone(), index: i as u8, count: count as u8 }),
            })
            .collect()
    }

    fn has_picture(&mut self, ctx: &egui::Context) -> bool {
        (0..self.items.len()).any(|i| self.thumb(ctx, i).is_some())
    }

    fn thumb(&mut self, ctx: &egui::Context, i: usize) -> Option<egui::TextureHandle> {
        let item = &mut self.items[i];
        item.thumb
            .get_or_insert_with(|| matrix_desktop::composer_image::thumbnail(&item.data).map(|img| ctx.load_texture(format!("attach-{}", item.name), img, Default::default())))
            .clone()
    }
}

/// The pending files follow the room like the draft: parked when the room is left, back when it is reopened, so a
/// preview never goes out into a room other than the one it was built in. Files read in the background land in their own room.
pub struct Shelf<K>(std::collections::HashMap<K, Pending>);

impl<K> Default for Shelf<K> {
    fn default() -> Self { Self(Default::default()) }
}

impl<K: std::hash::Hash + Eq> Shelf<K> {
    /// The open room changes from `old` to `new`: `current` is parked under `old` and replaced by what `new` had parked.
    pub fn switch(&mut self, current: &mut Option<Pending>, old: Option<K>, new: Option<&K>) {
        if let (Some(old), Some(pending)) = (old, current.take()) {
            self.0.insert(old, pending);
        }
        *current = new.and_then(|k| self.0.remove(k));
    }

    /// Whether `room` already has a parked file of this name.
    pub fn has(&self, room: &K, name: &str) -> bool {
        self.0.get(room).is_some_and(|p| p.items.iter().any(|i| i.name == name))
    }

    /// A file for a room that is not open; false when its album is full.
    pub fn add(&mut self, room: K, name: String, data: Vec<u8>) -> bool {
        match self.0.get_mut(&room) {
            Some(pending) => pending.push(name, data),
            None => {
                self.0.insert(room, Pending::single(name, data, None));
                true
            }
        }
    }
}

/// What the card asks for this frame.
#[derive(Default)]
pub struct Acts {
    pub add: bool,
    pub remove: Option<usize>,
    pub clear: bool,
    /// A single picture to keep as a sticker instead.
    pub sticker: bool,
}

/// The preview card: title and cancel, one thumbnail per file with its own remove button, «Add», and the choice between
/// compressed pictures and plain files. No help text: only what the sending needs.
pub fn card(ui: &mut egui::Ui, pending: &mut Pending, t: &matrix_desktop::DesignTokens, sticker_ok: bool) -> Acts {
    let mut acts = Acts::default();
    let m = crate::metrics::get();
    // A thumbnail is at least twice the touch target, so its remove button can be 44 pt without covering it.
    let side = if crate::mobile::touch() { 96. } else { 72. };
    let pictures = pending.has_picture(ui.ctx());
    egui::Frame::new().fill(crate::list::rgb(t.surface)).corner_radius(10).inner_margin(8).outer_margin(egui::Margin::symmetric(12, 0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(i18n::t("Send files")).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if crate::info::close_icon(ui, i18n::t("Cancel")).clicked() {
                    acts.clear = true;
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            for i in 0..pending.items.len() {
                let text = pending.items[i].text;
                let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(side), if text { egui::Sense::click() } else { egui::Sense::hover() });
                if text {
                    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &pending.items[i].name));
                    if resp.clicked() {
                        pending.shown = Some(i);
                    }
                }
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 8., crate::list::rgb(t.selected));
                if let Some(tex) = pending.thumb(ui.ctx(), i) {
                    // Cover the square, cropping the long side.
                    let [w, h] = tex.size();
                    let (w, h) = (w as f32, h as f32);
                    let scale = (side / w).max(side / h);
                    let uv = egui::Rect::from_center_size(egui::pos2(0.5, 0.5), egui::vec2(side / (w * scale), side / (h * scale)));
                    painter.image(tex.id(), rect, uv, egui::Color32::WHITE);
                    let item = &mut pending.items[i];
                    if ui.is_rect_visible(rect) {
                        item.anim.play(ui.ctx(), &tex, crate::animation::Source::Bytes(&item.data));
                    }
                } else {
                    let font = egui::FontId::proportional(m.body);
                    painter.text(rect.center_top() + egui::vec2(0., side * 0.3), egui::Align2::CENTER_CENTER, Icon::Paperclip.ch(), egui::FontId::new(m.icon * 1.4, crate::icons::family(false)), crate::list::rgb(t.text));
                    let shown = crate::composer::fit_name(&pending.items[i].name, |s| painter.layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::WHITE).size().x <= side - 8.);
                    painter.text(rect.center_bottom() - egui::vec2(0., side * 0.2), egui::Align2::CENTER_CENTER, shown, font, crate::list::rgb(t.text));
                }
                // The remove button sits on the corner: 44 pt on touch, a small disc on desktop.
                let b = crate::mobile::target(24.);
                let close = egui::Rect::from_min_size(egui::pos2(rect.right() - b, rect.top()), egui::Vec2::splat(b));
                let hit = ui.interact(close, ui.scope_id().with(("attach-remove", i)), egui::Sense::click());
                hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, i18n::t("Remove attachment")));
                painter.circle_filled(close.center(), 11., egui::Color32::from_black_alpha(150));
                painter.text(close.center(), egui::Align2::CENTER_CENTER, Icon::X.ch(), egui::FontId::new(m.icon * 0.7, crate::icons::family(false)), egui::Color32::WHITE);
                if hit.clicked() {
                    acts.remove = acts.remove.or(Some(i));
                    pending.shown = None;
                }
            }
            if pending.items.len() < MAX_ITEMS {
                let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::click());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, i18n::t("Add")));
                ui.painter().rect_stroke(rect, 8., egui::Stroke::new(1., crate::list::rgb(t.selected)), egui::StrokeKind::Inside);
                ui.painter().text(rect.center() - egui::vec2(0., 10.), egui::Align2::CENTER_CENTER, Icon::Plus.ch(), egui::FontId::new(m.icon * 1.4, crate::icons::family(false)), crate::list::rgb(t.text));
                ui.painter().text(rect.center() + egui::vec2(0., 16.), egui::Align2::CENTER_CENTER, i18n::t("Add"), egui::FontId::proportional(m.body), crate::list::rgb(t.text));
                acts.add |= resp.clicked();
            }
        });
        if pictures || pending.items.len() > 1 {
            ui.horizontal(|ui| {
                let h = crate::metrics::button();
                let compress = ui.add_sized([0., h], egui::Button::selectable(!pending.as_file, i18n::t("Compress images"))).clicked();
                let file = ui.add_sized([0., h], egui::Button::selectable(pending.as_file, i18n::t("Send as file"))).clicked();
                pending.as_file = (pending.as_file && !compress) || file;
                if pending.items.len() == 1 && pictures && sticker_ok && crate::icons::button(ui, Icon::Sticker, false, i18n::t("Save as sticker")).clicked() {
                    acts.sticker = true;
                }
            });
        }
    });
    read_text(ui, pending);
    acts
}

/// The open text file, read-only: what will be sent, line by line (only the visible ones are laid out).
fn read_text(ui: &mut egui::Ui, pending: &mut Pending) {
    let Some(item) = pending.shown.and_then(|i| pending.items.get(i)) else { return };
    let content = String::from_utf8_lossy(&item.data);
    let lines: Vec<&str> = content.lines().collect();
    let mut close = false;
    let frame = egui::Frame::popup(&ui.ctx().global_style()).inner_margin(16);
    let modal = egui::Modal::new(ui.id().with("attach-text")).frame(frame).show(ui.ctx(), |ui| crate::dir::scope(ui, |ui| {
        let screen = ui.ctx().content_rect().size();
        ui.set_width((screen.x - 64.).min(720.));
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = crate::info::close_icon(ui, i18n::t("Close")).clicked();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.add(egui::Label::new(egui::RichText::new(&item.name).strong()).truncate()));
            });
        });
        let row = ui.text_style_height(&egui::TextStyle::Monospace);
        egui::ScrollArea::both().max_height(screen.y * 0.7).auto_shrink([false, true]).show_rows(ui, row, lines.len(), |ui, rows| {
            for line in &lines[rows] {
                ui.add(egui::Label::new(egui::RichText::new(*line).monospace()).extend());
            }
        });
    }));
    if close || modal.should_close() {
        pending.shown = None;
    }
}

/// One row of the attach menu, the same popup on every screen: each row with its icon and its name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SheetRow {
    Emoji,
    Sticker,
    /// Pictures and videos only.
    Media,
    /// Any file.
    File,
    /// The phone's position (one reading, then a preview with «Send»).
    Location,
    Poll,
}

impl SheetRow {
    pub fn label(self) -> &'static str {
        match self {
            Self::Emoji => i18n::t("Emoji"),
            Self::Sticker => i18n::t("Sticker"),
            Self::Media => i18n::t("Photo or video"),
            Self::File => i18n::t("Document"),
            Self::Location => i18n::t("Location"),
            Self::Poll => i18n::t("Poll"),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Emoji => Icon::Smiley,
            Self::Sticker => Icon::Sticker,
            Self::Media => Icon::Image,
            Self::File => Icon::File,
            Self::Location => Icon::MapPin,
            Self::Poll => Icon::ChartBarHorizontal,
        }
    }

    /// The button of the row: at least 44 pt tall on touch.
    pub fn button(self) -> egui::Button<'static> {
        egui::Button::new(crate::icons::with_label(self.icon(), self.label())).min_size(egui::vec2(0., crate::mobile::target(0.)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_files_share_an_album_and_one_alone_has_none() {
        let mut p = Pending::single("a.png".into(), vec![1], None);
        assert!(p.push("b.png".into(), vec![2]));
        assert!(p.push("c.mp4".into(), vec![3]));
        let out = p.into_attachments();
        let albums: Vec<_> = out.iter().map(|a| a.album.clone().unwrap()).collect();
        assert!(albums.iter().all(|a| a.id == albums[0].id && a.count == 3));
        assert_eq!(albums.iter().map(|a| a.index).collect::<Vec<_>>(), [0, 1, 2]);
        assert!(out.iter().all(|a| a.delivery == Delivery::Compressed));
        let one = Pending::single("a.png".into(), vec![1], None).into_attachments();
        assert!(one[0].album.is_none());
    }

    #[test]
    fn as_file_sends_every_item_as_file_and_the_album_is_capped() {
        let mut p = Pending::single("a.png".into(), vec![1], None);
        p.as_file = true;
        for i in 1..MAX_ITEMS {
            assert!(p.push(format!("{i}.png"), vec![0]));
        }
        assert!(!p.push("one-too-many.png".into(), vec![0]));
        assert!(p.into_attachments().iter().all(|a| a.delivery == Delivery::File));
    }

    #[test]
    fn a_voice_note_stays_alone_and_original() {
        let voice = Voice { duration_ms: 1, waveform: vec![0.5] };
        let mut p = Pending::single("n.wav".into(), vec![1], Some(voice));
        assert!(!p.push("x.png".into(), vec![1]));
        let out = p.into_attachments();
        assert!(out[0].voice.is_some() && out[0].album.is_none() && out[0].delivery == Delivery::Original);
    }

    #[test]
    fn a_click_on_a_pending_text_file_shows_its_content() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = matrix_desktop::Theme::Dark.tokens();
        let mut p = Pending::single("gnobbi-log.txt".into(), b"first line\nsecond line".to_vec(), None);
        let frame = |p: &mut Pending, events| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { card(ui, p, &t, false); });
            out.textures_delta.clear();
            out
        };
        let texts = |out: &egui::FullOutput| out.shapes.iter().filter_map(|c| match &c.shape { egui::Shape::Text(t) => Some(t.galley.text().to_owned()), _ => None }).collect::<Vec<_>>();
        frame(&mut p, vec![]);
        let out = frame(&mut p, vec![]);
        assert!(!texts(&out).iter().any(|s| s == "second line"));
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let b = nodes.iter().find(|(_, n)| n.label() == Some("gnobbi-log.txt") && n.role() == egui::accesskit::Role::Button).and_then(|(_, n)| n.bounds()).expect("the file box is a button");
        let pos = egui::pos2((b.x0 + b.x1) as f32 / 2., (b.y0 + b.y1) as f32 / 2.);
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(&mut p, vec![egui::Event::PointerMoved(pos), button(true)]);
        frame(&mut p, vec![button(false)]);
        frame(&mut p, vec![]);
        let out = frame(&mut p, vec![]);
        assert!(texts(&out).iter().any(|s| s == "second line"), "{:?}", texts(&out));
    }

    #[test]
    fn the_preview_stays_in_its_room_and_a_late_file_joins_its_own() {
        let mut shelf = Shelf::default();
        let mut open = Some(Pending::single("a.png".into(), vec![1], None));
        shelf.switch(&mut open, Some("cifrata"), Some(&"chiara"));
        assert!(open.is_none(), "the other room starts with no preview");
        assert!(shelf.add("cifrata", "b.png".into(), vec![2]));
        shelf.switch(&mut open, Some("chiara"), Some(&"cifrata"));
        assert_eq!(open.unwrap().items.len(), 2, "back in the room: its files, the late one included");
        let mut none = None;
        shelf.switch(&mut none, Some("cifrata"), Some(&"cifrata"));
        assert!(none.is_none(), "a sent or removed preview is not parked again");
    }
}
