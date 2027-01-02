//! Stickers: the «Sticker» tab of the emoji popup (packs, recent, favourites, search), the editor that turns a picture
//! into a sticker and the window that manages the packs. Packs are Matrix image packs; recent, favourites and the pack order are local.
use crate::list::rgb;
use crate::avatar::{Avatar, Avatars};
use crate::icons::Icon;
use eframe::egui::{self, Color32, RichText, Sense, Vec2};
use matrix_desktop::{DesignTokens, i18n};
use matrix_engine::sticker_anim::{AnimatedSticker, StickerPrep};
use matrix_engine::stickers::{PackEdit, Prepared, Sticker, StickerPack};
use serde_json::{Value, json};

pub const TAB_ID: &str = "emoji-tab-sticker";
/// Set (with `TAB_ID`) while the popup shows the GIF tab instead of the Sticker one.
pub const GIF_ID: &str = "emoji-tab-gif";
pub const MIN_CELL: f32 = 64.;
pub const GAP: f32 = 4.;
pub const ROWS: f32 = 3.5;
const RECENT: usize = 30;
/// A second tap on the same picture sooner than this is the same send.
const AGAIN: std::time::Duration = std::time::Duration::from_secs(1);

/// Columns and cell side that fill `width` exactly with cells of at least `MIN_CELL` (one column when narrower).
pub fn grid(width: f32) -> (usize, f32) {
    let cols = (((width + GAP) / (MIN_CELL + GAP)).floor() as usize).max(1);
    (cols, (width - (cols - 1) as f32 * GAP) / cols as f32)
}

/// Width of the tab in a window `window` wide: what the popup's margins leave, never more than five roomy columns.
pub fn width(window: f32) -> f32 {
    (window - 40.).clamp(200., 372.)
}

/// Height of the tab under its tab row: search row, grid, pack bar; the emoji tab uses it too so the popup keeps one size.
pub fn body_height(w: f32, rows: f32, spacing: f32) -> f32 {
    let (_, side) = grid(w);
    crate::metrics::button() + rows * side + 3. * GAP + GAP + bar_slot() + 2. * spacing
}

/// Side of a pack-bar slot: the scale's button, never under the 44 pt touch target.
pub fn bar_slot() -> f32 {
    crate::metrics::button().max(44.)
}

/// `recent` (newest use first) followed by everything else of `all` (pack order), each url only once.
pub fn recent_first<T>(recent: impl IntoIterator<Item = T>, all: impl IntoIterator<Item = T>, url: impl Fn(&T) -> &str) -> Vec<T> {
    let mut seen = std::collections::HashSet::new();
    recent.into_iter().chain(all).filter(|item| seen.insert(url(item).to_owned())).collect()
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Section {
    Recent,
    Favourites,
    Pack(String),
}

/// What stays on this device: the last stickers sent, the favourites, the order of the packs.
#[derive(Default)]
pub struct Local {
    file: Option<std::path::PathBuf>,
    pub recent: Vec<Sticker>,
    pub favourites: Vec<Sticker>,
    /// The same two lists for the GIF tab (older files have none).
    pub gif_recent: Vec<Sticker>,
    pub gif_favourites: Vec<Sticker>,
    pub order: Vec<String>,
    /// «Fill the square» as last chosen in the editor; none yet means on.
    pub fill: Option<bool>,
}

fn to_json(s: &Sticker) -> Value {
    json!({"shortcode": s.shortcode, "body": s.body, "url": s.url, "mimetype": s.mimetype, "w": s.width, "h": s.height, "size": s.size})
}

fn from_json(v: &Value) -> Option<Sticker> {
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    let number = |k: &str| v.get(k).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
    Some(Sticker { shortcode: text("shortcode")?, body: text("body")?, url: text("url").filter(|u| u.starts_with("mxc://"))?, mimetype: text("mimetype"), width: number("w"), height: number("h"), size: number("size") })
}

impl Local {
    pub fn load(file: std::path::PathBuf) -> Self {
        let v: Value = std::fs::read(&file).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
        let list = |k: &str| v.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(from_json).collect::<Vec<_>>();
        let order = v.get("order").and_then(Value::as_array).into_iter().flatten().filter_map(|s| s.as_str().map(str::to_owned)).collect();
        let mut recent = list("recent");
        recent.truncate(RECENT);
        let mut gif_recent = list("gif_recent");
        gif_recent.truncate(RECENT);
        Self { file: Some(file), recent, favourites: list("favourites"), gif_recent, gif_favourites: list("gif_favourites"), order, fill: v.get("fill").and_then(Value::as_bool) }
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let all = |l: &[Sticker]| l.iter().map(to_json).collect::<Vec<_>>();
        let _ = std::fs::write(file, json!({"recent": all(&self.recent), "favourites": all(&self.favourites), "gif_recent": all(&self.gif_recent), "gif_favourites": all(&self.gif_favourites), "order": self.order, "fill": self.fill}).to_string());
    }

    /// The recent and favourite lists of the Sticker tab (`gif == false`) or of the GIF tab.
    fn lists(&mut self, gif: bool) -> (&mut Vec<Sticker>, &mut Vec<Sticker>) {
        if gif { (&mut self.gif_recent, &mut self.gif_favourites) } else { (&mut self.recent, &mut self.favourites) }
    }

    /// The entries of a recent or favourite list that still exist. The others stay saved: their pack may come back.
    pub fn shown<'a>(list: &'a [Sticker], packs: &'a [StickerPack]) -> impl Iterator<Item = &'a Sticker> {
        list.iter().filter(move |s| packs.iter().any(|p| p.stickers.iter().any(|x| x.url == s.url)))
    }

    /// `s` was sent from a tab: first of that tab's recent ones, which stay at most `RECENT`.
    pub fn used(&mut self, s: &Sticker, gif: bool) {
        let recent = self.lists(gif).0;
        recent.retain(|r| r.url != s.url);
        recent.insert(0, s.clone());
        recent.truncate(RECENT);
        self.save();
    }

    pub fn is_favourite(&self, s: &Sticker, gif: bool) -> bool {
        let list = if gif { &self.gif_favourites } else { &self.favourites };
        list.iter().any(|f| f.url == s.url)
    }

    pub fn toggle_favourite(&mut self, s: &Sticker, gif: bool) {
        let on = self.is_favourite(s, gif);
        let favourites = self.lists(gif).1;
        if on { favourites.retain(|f| f.url != s.url) } else { favourites.insert(0, s.clone()) }
        self.save();
    }

    /// The packs in the user's order; those never moved keep the server's order, after the others.
    pub fn sorted(&self, packs: &[StickerPack]) -> Vec<StickerPack> {
        let mut out = packs.to_vec();
        out.sort_by_key(|p| self.order.iter().position(|id| *id == p.id).unwrap_or(usize::MAX));
        out
    }

    /// Moves pack `id` one place up or down among `packs`.
    pub fn shift(&mut self, packs: &[StickerPack], id: &str, up: bool) {
        let mut ids: Vec<String> = self.sorted(packs).into_iter().map(|p| p.id).collect();
        let Some(at) = ids.iter().position(|p| p == id) else { return };
        let to = if up { at.checked_sub(1) } else { Some(at + 1).filter(|n| *n < ids.len()) };
        if let Some(to) = to {
            ids.swap(at, to);
            self.order = ids;
            self.save();
        }
    }
}

/// A picture on its way to become a sticker.
pub struct Editor {
    size: (u32, u32),
    rgba: Vec<u8>,
    fill: bool,
    ready: Option<Result<Prepared, ()>>,
    texture: Option<egui::TextureHandle>,
    /// An animated file: uploaded as it is, played by `preview`; crop and fill do not apply.
    animated: Option<AnimatedSticker>,
    /// The pictures of a video, decoded while it was prepared (seconds of work: never on the UI thread).
    frames: Option<matrix_engine::anim::Frames>,
    /// The player of the animation; frames dropped for memory are decoded again off the UI thread.
    preview: Option<crate::animation::Owned>,
    /// Why an animation was not kept (shown in the dialog).
    warning: Option<&'static str>,
    code: String,
    /// The user typed in the name: it no longer follows the first free `stickerN` of the pack.
    edited: bool,
    /// The name field got its focus and selection (the first frame).
    focused: bool,
    pack: Option<String>,
}

enum Loaded {
    Animated(AnimatedSticker, Option<matrix_engine::anim::Frames>),
    Still(u32, u32, Vec<u8>, Option<&'static str>),
    /// With the line that says why.
    Unusable(&'static str),
}

fn load_picture(data: &[u8]) -> Loaded {
    use matrix_engine::clip;
    if clip::is_clip(data) {
        let clip = match clip::prepare(data) {
            Ok(clip) => clip,
            Err(refused) => return Loaded::Unusable(refused.line()),
        };
        let Some(frames) = clip::frames(&clip.bytes) else { return Loaded::Unusable(clip::Refused::Unusable.line()) };
        return Loaded::Animated(AnimatedSticker { bytes: clip.bytes, mimetype: clip.mimetype, width: clip.width, height: clip.height, reencoded: false }, Some(frames));
    }
    let warning = match matrix_engine::sticker_anim::prepare(data) {
        StickerPrep::Animated(a) => return Loaded::Animated(a, None),
        StickerPrep::Static { warning } => warning,
    };
    matrix_engine::stickers::decode(data).map_or(Loaded::Unusable("Image cannot be used"), |(w, h, rgba)| Loaded::Still(w, h, rgba, warning))
}

const LOADING_ID: &str = "sticker-loading";

/// State of the «Stickers» window.
#[derive(Default)]
pub struct Manage {
    open: Option<String>,
    rename: Option<(String, String)>,
    delete: Option<String>,
    /// The pack whose «Share pack» confirmation is open.
    share: Option<String>,
    new_name: String,
    import: String,
    picked: Option<(Sticker, bool)>,
    /// The new shortcode being typed for the picked sticker, and whether its field still has to take the focus.
    renaming: Option<(String, bool)>,
}

/// The sheet of a pack link tapped in a chat: the pack (read before joining), then «Add pack».
pub struct LinkSheet {
    url: matrix_desktop::SafeWebUrl,
    /// The preview was asked.
    pub asked: bool,
    preview: Option<StickerPack>,
    adding: bool,
    error: Option<&'static str>,
}

/// Reads of one room's packs in all while the server keeps failing transiently (the wait is `RETRY_AFTER` times the read: 5 s, 10 s).
const RETRIES: u8 = 3;

/// One room's read of its unenabled packs. The count is the reads sent so far, retries included.
pub enum RoomPacks {
    /// A read is in flight: its answer is the only one taken.
    Asking(u8),
    /// Asking when a failed edit reset the rooms: the answer is dropped, then the room is read once more.
    Stale,
    /// A transient failure: the next read starts at the instant.
    Waiting(u8, std::time::Instant),
    Ready(Vec<StickerPack>),
    /// Permanent error or no budget left: only shown in the tab, read again when the tab opens.
    Failed,
}

/// Lives in the session; the composer fills `open`/`chosen`, the session fills `packs` and sends `edits`.
#[derive(Default)]
pub struct Panel {
    /// The tab was drawn this frame (the session asks for the packs and the pictures, then clears it).
    pub open: bool,
    pub chosen: Option<Sticker>,
    /// Pictures just tapped, by url: when, and the message not yet confirmed or failed (`true`: its echo is shown).
    // shortcut: by picture, not by chat, and freed only by the queue's word; key it by destination if a slow send is felt in another chat.
    sending: std::collections::HashMap<String, (std::time::Instant, Option<(matrix_domain::TransactionId, bool)>)>,
    pub packs: Option<Result<Vec<StickerPack>, ()>>,
    pub scope: Option<matrix_domain::RoomScope>,
    pub fetched: Option<std::time::Instant>,
    /// Rooms whose state is read for unenabled packs (once per session, again while it keeps failing transiently): where each read stands.
    pub room_packs: std::collections::HashMap<matrix_domain::RoomScope, RoomPacks>,
    /// The tab was drawn on the previous frame (for the opening edge).
    was_open: bool,
    pub local: Local,
    section: Option<Section>,
    /// `section` is only held still after a send: a reopened tab chooses again.
    held: bool,
    /// Pass of the last drawn frame of each window: a gap means the drawer was closed and is opening again.
    drawn: std::collections::HashMap<egui::ViewportId, u64>,
    /// Recent as it was before the first send of this opening (window, GIF tab): nothing moves under the finger.
    frozen: std::collections::HashMap<(egui::ViewportId, bool), Vec<Sticker>>,
    /// The first sticker went into a pack that did not exist yet: show it once it arrives.
    new_pack: bool,
    query: String,
    /// Changes asked by the user, taken by the session.
    pub edits: Vec<PackEdit>,
    /// A shared pack's link to send in a chat: the session opens the chat picker for it.
    pub send_link: Option<String>,
    pub busy: bool,
    pub error: Option<&'static str>,
    pub editor: Option<Editor>,
    /// A picture being prepared on a thread.
    loading: Option<std::sync::mpsc::Receiver<Loaded>>,
    pub manage: Option<Manage>,
    pub link: Option<LinkSheet>,
    /// A link that is no pack (or could not be read), to be opened as an ordinary link; and the one already given back.
    pub reopen: Option<matrix_desktop::SafeWebUrl>,
    reopened: Option<matrix_desktop::SafeWebUrl>,
    /// For each edit queued, whether it is an import (its error is worded for a link) and whether it is a GIF saved from a message.
    imports: std::collections::VecDeque<(bool, bool)>,
    /// The sticker whose actions are shown, and whether its «move to» list is.
    picked: Option<(Sticker, bool)>,
}

impl LinkSheet {
    pub fn url_str(&self) -> &str {
        self.url.as_str()
    }
}

impl Panel {
    pub fn load(file: std::path::PathBuf) -> Self {
        Self { local: Local::load(file), ..Default::default() }
    }

    /// Whether `url` was just sent: its cell stays lit and another tap does nothing.
    pub(crate) fn is_sending(&self, url: &str) -> bool {
        self.sending.get(url).is_some_and(|(at, waiting)| waiting.is_some() || at.elapsed() < AGAIN)
    }

    /// Tests: the taps were long ago.
    #[cfg(test)]
    pub(crate) fn age(&mut self) {
        self.sending.values_mut().for_each(|(at, _)| *at -= AGAIN);
    }

    /// The session handed the tapped picture to the send queue as `id`.
    pub fn queued(&mut self, id: matrix_domain::TransactionId, url: &str) {
        self.sending.insert(url.to_owned(), (std::time::Instant::now(), Some((id, false))));
    }

    fn waiting(&mut self, id: &matrix_domain::TransactionId) -> Option<&mut Option<(matrix_domain::TransactionId, bool)>> {
        self.sending.values_mut().map(|(_, w)| w).find(|w| w.as_ref().is_some_and(|(t, _)| t == id))
    }

    /// The echo of `id` is in the room: its picture stays taken, a later failure is said under the message.
    pub fn echoed(&mut self, id: &matrix_domain::TransactionId) {
        if let Some(Some((_, echoed))) = self.waiting(id) { *echoed = true; }
    }

    /// `id` was confirmed, failed or withdrawn: its picture is free. True when it never showed an echo.
    pub fn answered(&mut self, id: &matrix_domain::TransactionId) -> bool {
        self.waiting(id).and_then(Option::take).is_some_and(|(_, echoed)| !echoed)
    }

    fn loaded(&self) -> &[StickerPack] {
        match &self.packs {
            Some(Ok(p)) => p,
            _ => &[],
        }
    }

    /// Something on screen shows the packs: the session keeps them fresh.
    pub fn wants_packs(&mut self) -> bool {
        std::mem::take(&mut self.open) || self.manage.is_some() || self.editor.is_some()
    }

    /// `true` once when the tab goes from hidden to drawn (the flag is not cleared here).
    pub fn tab_opening(&mut self) -> bool {
        let was = std::mem::replace(&mut self.was_open, self.open);
        self.open && !was
    }

    /// Whether a read of `scope`'s packs starts now: the first one, a retry whose wait is over, or one more try of a failed room when the tab `opening`.
    pub fn ask_room_packs(&mut self, scope: &matrix_domain::RoomScope, now: std::time::Instant, opening: bool) -> bool {
        let tries = match self.room_packs.get(scope) {
            None => 0,
            Some(RoomPacks::Waiting(n, at)) if now >= *at => *n,
            Some(RoomPacks::Failed) if opening => 0,
            _ => return false,
        };
        self.room_packs.insert(scope.clone(), RoomPacks::Asking(tries + 1));
        true
    }

    /// When the next read of the open room `scope` is due (the session repaints then, as the media grid does). Only the open room: a waiting room left behind is read again on return, not by repainting every frame.
    pub fn room_packs_retry_in(&self, scope: &matrix_domain::RoomScope, now: std::time::Instant) -> Option<std::time::Duration> {
        if let Some(RoomPacks::Waiting(_, at)) = self.room_packs.get(scope) { Some(at.saturating_duration_since(now)) } else { None }
    }

    /// The answer of a read: taken only if `scope` is waiting for one. Only `Transport` is transient (the engine answers a 429 as permanent).
    pub fn room_packs_answer(&mut self, scope: &matrix_domain::RoomScope, result: &Result<Vec<StickerPack>, matrix_engine::operations::OperationError>, now: std::time::Instant) {
        let n = match self.room_packs.get(scope) {
            Some(RoomPacks::Asking(n)) => *n,
            Some(RoomPacks::Stale) => {
                self.room_packs.remove(scope);
                return;
            }
            _ => return,
        };
        let next = match result {
            Ok(list) => RoomPacks::Ready(list.clone()),
            Err(matrix_engine::operations::OperationError::Transport) if n < RETRIES => RoomPacks::Waiting(n, now + matrix_desktop::RETRY_AFTER * u32::from(n)),
            Err(_) => RoomPacks::Failed,
        };
        self.room_packs.insert(scope.clone(), next);
    }

    pub fn room_failed(&self, scope: &matrix_domain::RoomScope) -> bool {
        matches!(self.room_packs.get(scope), Some(RoomPacks::Failed))
    }

    pub fn edit(&mut self, edit: PackEdit) {
        self.error = None;
        self.busy = true;
        self.imports.push_back((matches!(edit, PackEdit::Import { .. }), matches!(edit, PackEdit::AddMessage { gif: true, .. })));
        self.edits.push(edit);
    }

    /// The answer to an edit: the packs are read again either way. The line to show over the chat, if it has no other sign.
    pub fn edited(&mut self, result: &Result<(), matrix_engine::operations::OperationError>) -> Option<&'static str> {
        self.busy = !self.edits.is_empty();
        self.fetched = None;
        let (import, saved_gif) = self.imports.pop_front().unwrap_or_default();
        if import && let Some(sheet) = self.link.as_mut().filter(|l| l.adding) {
            match result {
                Ok(()) => self.link = None,
                Err(e) => (sheet.adding, sheet.error) = (false, Some(i18n::t(import_error_line(*e)))),
            }
            return None;
        }
        if let Err(e) = result {
            self.error = Some(i18n::t(if import { import_error_line(*e) } else { edit_error_line(*e) }));
            // The pack left the box when asked: read the rooms again so a failed one comes back.
            self.room_packs.retain(|_, r| matches!(r, RoomPacks::Asking(_) | RoomPacks::Stale));
            self.room_packs.values_mut().for_each(|r| *r = RoomPacks::Stale);
        }
        (saved_gif && result.is_ok()).then(|| i18n::t("Added to my GIFs"))
    }

    /// A tap on a `matrix.to/#/!id?via=…` link opens the pack sheet; `false` for any other link, or one already found not to be a pack.
    pub fn open_link(&mut self, url: &matrix_desktop::SafeWebUrl) -> bool {
        use matrix_domain::MatrixLink;
        // Remembered for one tap only: a passing network error must not turn the link into a web link for good.
        if self.reopened.take_if(|r| r == url).is_some() {
            return false;
        }
        match matrix_engine::matrix_link::parse_matrix_link(url.as_str()) {
            Ok(MatrixLink::Room { target, event: None, .. }) if target.starts_with('!') && url.as_str().starts_with("https://matrix.to/") => {
                self.link = Some(LinkSheet { url: url.clone(), asked: false, preview: None, adding: false, error: None });
                true
            }
            _ => false,
        }
    }

    /// The answer to the preview of `link`: shown, or (not a pack, no server) the link opens as any other.
    pub fn previewed(&mut self, link: &str, result: &Result<StickerPack, matrix_engine::operations::OperationError>) {
        let Some(sheet) = self.link.as_mut().filter(|l| l.url.as_str() == link) else { return };
        match result {
            Ok(pack) => sheet.preview = Some(pack.clone()),
            Err(_) => {
                self.reopened = Some(sheet.url.clone());
                self.reopen = self.reopened.clone();
                self.link = None;
            }
        }
    }

    /// «Add pack» on a pack of the open room's box: only this one is enabled, and it leaves the box.
    fn add_room_pack(&mut self, scope: &matrix_domain::RoomScope, id: &str) {
        if let Some(RoomPacks::Ready(list)) = self.room_packs.get_mut(scope) {
            list.retain(|p| p.id != id);
        }
        self.edit(PackEdit::Enable { pack: id.to_owned(), on: true });
    }

    /// [`Self::add_picture`] on a file (picked or pasted); too big or unreadable shows one line. A picker's copy is deleted.
    pub fn add_file(&mut self, path: &std::path::Path) {
        let small = std::fs::metadata(path).is_ok_and(|m| m.len() <= matrix_engine::media::MAX_MEDIA_BYTES as u64);
        match small.then(|| std::fs::read(path).ok()).flatten() {
            Some(data) => self.add_picture(&data),
            None => {
                let mut head = [0u8; 12];
                let video = std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && matrix_engine::clip::is_clip(&head);
                self.error = Some(i18n::t(if video { "Video too large" } else { "Image cannot be used" }));
            }
        }
        crate::pick::discard(path);
    }

    /// Opens the editor on an encoded picture (a file, a pasted or inserted image). The decoding, shrinking and
    /// re-encoding of an animation take up to seconds: they run on a thread and `windows` opens the editor when done.
    pub fn add_picture(&mut self, data: &[u8]) {
        // One preparation at a time (each peaks at ~120 MB): a picture chosen meanwhile is dropped.
        if self.loading.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let data = data.to_vec();
        std::thread::spawn(move || drop(tx.send(load_picture(&data))));
        self.loading = Some(rx);
    }

    fn poll_loading(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.loading else { return };
        let done = match rx.try_recv() {
            Ok(l) => Some(Some(l)),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                None
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(None),
        };
        let Some(done) = done else { return };
        self.loading = None;
        match done {
            Some(Loaded::Animated(a, frames)) => {
                self.open_editor((a.width, a.height), Vec::new(), Some(a), None);
                if let Some(editor) = &mut self.editor {
                    editor.frames = frames;
                }
            }
            Some(Loaded::Still(w, h, rgba, warning)) => self.open_editor((w, h), rgba, None, warning),
            Some(Loaded::Unusable(line)) => self.error = Some(i18n::t(line)),
            None => self.error = Some(i18n::t("Image cannot be used")),
        }
    }

    pub fn add_rgba(&mut self, w: u32, h: u32, rgba: Vec<u8>) {
        self.open_editor((w, h), rgba, None, None);
    }

    fn open_editor(&mut self, size: (u32, u32), rgba: Vec<u8>, animated: Option<AnimatedSticker>, warning: Option<&'static str>) {
        self.error = None;
        self.editor = Some(Editor { size, rgba, fill: self.local.fill.unwrap_or(true), ready: None, texture: None, animated, frames: None, preview: None, warning, code: String::new(), edited: false, focused: false, pack: None });
    }
}

/// Whether one of the own packs already holds the sticker with this mxc (nothing known yet: no).
pub fn in_packs(packs: &Option<Result<Vec<StickerPack>, ()>>, url: &str) -> bool {
    matches!(packs, Some(Ok(p)) if p.iter().any(|p| p.stickers.iter().any(|s| s.url == url)))
}

/// Every picture the tab and the window show (fetched like avatars).
pub fn urls(panel: &Panel) -> impl Iterator<Item = &str> {
    let room = panel.room_packs.values().filter_map(|r| if let RoomPacks::Ready(l) = r { Some(l) } else { None }).flatten();
    let packs = panel.loaded().iter().chain(room).chain(panel.link.as_ref().and_then(|l| l.preview.as_ref()));
    packs.clone().filter_map(|p| p.avatar.as_deref()).chain(packs.flat_map(|p| &p.stickers).chain(&panel.local.recent).chain(&panel.local.favourites).chain(&panel.local.gif_recent).chain(&panel.local.gif_favourites).map(|s| s.url.as_str()))
}

/// The unenabled packs of the open room, above the composer; nothing when there are none.
pub fn room_packs_box(ui: &mut egui::Ui, panel: &mut Panel, scope: &matrix_domain::RoomScope) {
    let mut add = None;
    match panel.room_packs.get(scope) {
        Some(RoomPacks::Ready(list)) if !list.is_empty() => {
            ui.add_space(4.);
            for p in list {
                egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 0)).show(ui, |ui| {
                    let mut text = egui::text::LayoutJob::default();
                    RichText::new(&p.name).strong().append_to(&mut text, ui.style(), egui::FontSelection::Default, egui::Align::Center);
                    let count = i18n::plural(p.stickers.len() as u64, "{n} image", "{n} images");
                    RichText::new(count).color(ui.visuals().weak_text_color()).append_to(&mut text, ui.style(), egui::FontSelection::Default, egui::Align::Center);
                    text.sections.last_mut().expect("count").leading_space = ui.spacing().item_spacing.x;
                    let label = i18n::t("Add pack");
                    let width = crate::metrics::button_width(ui, label);
                    if crate::metrics::action_row(ui, text, width, |ui| ui.add_enabled(!panel.busy, egui::Button::new(label).min_size(Vec2::new(0., crate::metrics::button()))).clicked()) {
                        add = Some(p.id.clone());
                    }
                });
            }
            ui.add_space(4.);
        }
        _ => {}
    }
    if let Some(id) = add {
        panel.add_room_pack(scope, &id);
    }
}

enum Act {
    Send(Sticker),
    Favourite(Sticker),
    Edit(PackEdit),
}

#[cfg(test)]
thread_local!(static RECTS: std::cell::RefCell<(Vec<egui::Rect>, Vec<egui::Rect>)> = Default::default());

fn focus_ring(ui: &egui::Ui, rect: egui::Rect, resp: &egui::Response) {
    if resp.has_focus() {
        ui.painter().rect_stroke(rect, 8., ui.visuals().selection.stroke, egui::StrokeKind::Inside);
    }
}

/// One sticker of `side`: the picture whole, never stretched; its description for the screen reader.
///
/// `play` (the GIF tab): it moves while painted, asking its frames in turn; otherwise only under the pointer.
fn cell(ui: &mut egui::Ui, side: f32, s: &Sticker, textures: &Avatars, play: bool, sending: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    #[cfg(test)]
    RECTS.with_borrow_mut(|r| r.0.push(rect));
    if sending || resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 8., ui.visuals().selection.bg_fill);
        ui.ctx().request_repaint_after(AGAIN);
    } else if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(rect, 8., ui.visuals().widgets.hovered.weak_bg_fill);
    }
    focus_ring(ui, rect, &resp);
    match textures.get(&s.url) {
        Some(Avatar::Ready(tex)) => {
            let size = tex.size_vec2();
            let fit = size * ((side - 8.) / size.x.max(size.y));
            // Desktop only: a phone keeps the still frame.
            let hover = if play { ui.is_rect_visible(rect) } else { resp.hovered() && crate::mobile::hover(ui.ctx()) };
            if hover {
                if !play { crate::animation::hover(&s.url) } else if crate::animation::want(&s.url) { ui.ctx().request_repaint() }
            }
            crate::animation::step(ui.ctx(), &s.url, tex, hover);
            egui::Image::new(tex).paint_at(ui, egui::Rect::from_center_size(rect.center(), fit));
        }
        Some(Avatar::Missing) => {
            // A server makes no thumbnail of a video: its pictures are asked for, still or moving.
            if matrix_engine::clip::is_video_mime(s.mimetype.as_deref()) && crate::animation::fetch(&s.url) {
                ui.ctx().request_repaint();
            }
            crate::icons::paint(ui.painter(), rect.center(), Icon::Sticker, false, side * 0.4, ui.visuals().weak_text_color());
        }
        _ => drop(ui.painter().rect_filled(rect.shrink(side * 0.2), 8., ui.visuals().widgets.inactive.weak_bg_fill)),
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &s.body));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The actions on the picked sticker (right click or long press in the tab, a tap in the window), as one row of buttons
/// in place: a menu here would be a popup inside the popup, which closes it.
fn actions(ui: &mut egui::Ui, picked: &mut Option<(Sticker, bool)>, mut renaming: Option<&mut Option<(String, bool)>>, pack: Option<&StickerPack>, own: &[(String, String)], favourite: bool, send: bool, textures: &Avatars, act: &mut Option<Act>) {
    let Some((s, moving)) = picked.as_mut() else { return };
    let own_pack = pack.filter(|p| p.own);
    let mut close = false;
    ui.horizontal(|ui| {
        ui.set_min_height(bar_slot());
        if *moving {
            for (id, name) in own.iter().filter(|(id, _)| own_pack.is_some_and(|p| p.id != *id)) {
                if ui.button(name).clicked() && let Some(p) = own_pack {
                    *act = Some(Act::Edit(PackEdit::Move { pack: p.id.clone(), shortcode: s.shortcode.clone(), to: id.clone() }));
                }
            }
        } else if let Some((name, fresh)) = renaming.as_deref_mut().and_then(Option::as_mut) {
            let id = egui::Id::new("sticker-rename");
            *fresh = select_once(ui.ctx(), id, *fresh, name);
            ui.add(crate::metrics::line(name).id(id).hint_text(i18n::t("Name")).desired_width(120.));
            clean_code(name);
            let clash = *name != s.shortcode && pack.is_some_and(|p| !free(&p.stickers.iter().map(|k| k.shortcode.clone()).collect::<Vec<_>>(), name));
            if clash {
                { let c = ui.visuals().error_fg_color; ui.colored_label(c, i18n::t("Name already used")); }
            }
            if ui.add_enabled_ui(!clash && !name.is_empty(), |ui| crate::icons::button(ui, Icon::Check, false, i18n::t("Save"))).inner.clicked() && let Some(p) = own_pack {
                if *name != s.shortcode {
                    *act = Some(Act::Edit(PackEdit::RenameSticker { pack: p.id.clone(), shortcode: s.shortcode.clone(), to: name.clone() }));
                } else {
                    close = true;
                }
            }
        } else {
            ui.spacing_mut().item_spacing.x = 0.;
            cell(ui, bar_slot(), s, textures, false, false);
            if send && crate::icons::button(ui, Icon::PaperPlaneRight, false, i18n::t("Send")).clicked() {
                *act = Some(Act::Send(s.clone()));
            }
            if crate::icons::button(ui, Icon::Star, favourite, if favourite { i18n::t("Remove from favourites") } else { i18n::t("Add to favourites") }).clicked() {
                *act = Some(Act::Favourite(s.clone()));
            }
            if let Some(p) = own_pack {
                if own.len() > 1 && crate::icons::button(ui, Icon::FolderSimple, false, i18n::t("Move to pack")).clicked() {
                    *moving = true;
                }
                // push_id: the pack bar above has a «Rename» button with the same icon and label.
                if let Some(r) = renaming.as_deref_mut() && ui.push_id("sticker-rename-button", |ui| crate::icons::button(ui, Icon::PencilSimple, false, i18n::t("Rename"))).inner.clicked() {
                    *r = Some((s.shortcode.clone(), true));
                }
                if crate::icons::button(ui, Icon::Trash, false, i18n::t("Remove from my pack")).clicked() {
                    *act = Some(Act::Edit(PackEdit::Remove { pack: p.id.clone(), shortcode: s.shortcode.clone() }));
                }
            }
        }
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| close = crate::info::close_icon(ui, i18n::t("Close")).clicked());
    });
    if close || act.is_some() {
        *picked = None;
        if let Some(r) = renaming {
            *r = None;
        }
    }
}

/// A slot of the pack bar: an icon or the pack's picture, marked when it is the section shown.
fn bar_tab(ui: &mut egui::Ui, selected: bool, label: &str, t: &DesignTokens, paint: impl FnOnce(&egui::Ui, egui::Rect)) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(bar_slot()), Sense::click());
    #[cfg(test)]
    RECTS.with_borrow_mut(|r| r.1.push(rect));
    if selected || resp.hovered() {
        ui.painter().rect_filled(rect.shrink(2.), 8., if selected { rgb(t.input) } else { ui.visuals().widgets.hovered.weak_bg_fill });
    }
    focus_ring(ui, rect, &resp);
    paint(ui, rect);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, selected, label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn pack_picture(ui: &egui::Ui, rect: egui::Rect, pack: &StickerPack, textures: &Avatars, t: &DesignTokens) {
    let url = pack.avatar.as_deref().or(pack.stickers.first().map(|s| s.url.as_str()));
    match url.and_then(|u| textures.get(u)) {
        Some(Avatar::Ready(tex)) => {
            let size = tex.size_vec2();
            let side = rect.width().min(rect.height()) - 12.;
            egui::Image::new(tex).paint_at(ui, egui::Rect::from_center_size(rect.center(), size * (side / size.x.max(size.y))));
        }
        _ => {
            let initial: String = pack.name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, initial, egui::FontId::proportional(15.), rgb(t.secondary));
        }
    }
}

/// A pasted picture, or one inserted by the iOS keyboard, while the tab is open goes to the editor.
fn take_paste(ui: &egui::Ui, panel: &mut Panel) {
    let mut pasted = None;
    ui.input_mut(|i| i.events.retain(|e| {
        if let egui::Event::PasteImage(image) = e {
            pasted = Some(image.clone());
            false
        } else {
            true
        }
    }));
    // Only the first file counts (`add_picture` drops the rest): the others are not read.
    if let Some(path) = crate::composer::take_pasted_files(ui, pasted.is_some()).first() {
        panel.add_file(path);
    }
    if let Some(image) = pasted {
        let rgba: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
        panel.add_rgba(image.size[0] as u32, image.size[1] as u32, rgba);
    }
    type Inserted = (Option<egui::Id>, Vec<Result<(Vec<u8>, Option<String>), String>>);
    if let Some((_, mut items)) = ui.data_mut(|d| d.remove_temp::<Inserted>(egui::Id::new("winit_image_insertions")))
        && let Some(Ok((data, _))) = items.pop()
    {
        panel.add_picture(&data);
    }
}

fn error_line(ui: &mut egui::Ui, panel: &mut Panel) {
    if let Some(error) = panel.error {
        let text = egui::RichText::new(error).color(ui.visuals().error_fg_color);
        if crate::metrics::action_row(ui, text, crate::metrics::button(), |ui| crate::info::close_icon(ui, i18n::t("Close")).clicked()) {
            panel.error = None;
        }
    }
}

/// The tab a panel opens on: Recent when it has something, else Favourites, else the first pack.
fn first_section(local: &Local, packs: &[StickerPack], gif: bool) -> Section {
    let (recent, favourites) = if gif { (&local.gif_recent, &local.gif_favourites) } else { (&local.recent, &local.favourites) };
    if Local::shown(recent, packs).next().is_some() {
        Section::Recent
    } else if Local::shown(favourites, packs).next().is_some() {
        Section::Favourites
    } else {
        packs.first().map_or(Section::Recent, |p| Section::Pack(p.id.clone()))
    }
}

/// The tab to show once a sticker is saved: its pack; with no pack yet `None`, until the new pack arrives (`Panel::new_pack`).
fn section_after_save(target: Option<&str>) -> Option<Section> {
    target.map(|id| Section::Pack(id.to_owned()))
}

/// «+» of the tab: a picture for a sticker; for the GIF tab the gallery with pictures and videos.
fn pick_new(ctx: &egui::Context, gif: bool) {
    if gif {
        crate::pick::start_gif(ctx, i18n::t("Add GIF"));
    } else {
        crate::pick::start(ctx, i18n::t("Add sticker"), true);
    }
}

/// The tab: `head` (the Emoji | Sticker tabs), search and the two actions on top, the grid of the chosen section, the bar of the packs fixed at the bottom.
/// `w` is the width of the tab: `width(window)` in the popup, the whole bar in the docked drawer.
pub fn show(ui: &mut egui::Ui, panel: &mut Panel, textures: &Avatars, t: &DesignTokens, w: f32, rows: f32, head: crate::emoji_picker::Head) {
    panel.open = true;
    let gif = ui.data(|d| d.get_temp::<bool>(egui::Id::new(GIF_ID))).unwrap_or(false);
    let (window, pass) = (ui.ctx().viewport_id(), ui.ctx().cumulative_pass_nr());
    let reopened = panel.drawn.insert(window, pass).is_some_and(|last| !(last..=last + 1).contains(&pass));
    if reopened {
        panel.frozen.retain(|(w, _), _| *w != window);
        if std::mem::take(&mut panel.held) { panel.section = None; }
    }
    take_paste(ui, panel);
    ui.set_width(w);
    let slot = crate::metrics::button();
    use crate::emoji_picker::{Head, Search, head as search_row};
    let spare = 2. * (slot + ui.spacing().item_spacing.x);
    let top_actions = |ui: &mut egui::Ui, manage: &mut Option<Manage>| {
        if crate::icons::button(ui, Icon::Plus, false, i18n::t(if gif { "Add GIF" } else { "Add sticker" })).clicked() {
            pick_new(ui.ctx(), gif);
        }
        if crate::icons::button(ui, Icon::GearSix, false, i18n::t("Manage stickers")).clicked() {
            *manage = Some(Manage::default());
            ui.close();
        }
    };
    // Crowded (a phone at zoom 150): the row keeps tabs and lens, the two actions move to the end of the pack bar.
    let crowded = ui.horizontal(|ui| {
        let crowded = matches!(search_row(ui, w, slot, &mut panel.query, Head { actions: spare, ..head }), Search::Crowded);
        if !crowded { top_actions(ui, &mut panel.manage); }
        crowded
    }).inner;
    let above = ui.cursor().top();
    error_line(ui, panel);
    if panel.scope.as_ref().is_some_and(|scope| panel.room_failed(scope)) {
        ui.label(RichText::new(i18n::t("Packs not loaded")).color(ui.visuals().error_fg_color));
    }
    let (cols, side) = grid(w);
    // Half a row shows there is more to scroll. The error lines take their room from the grid: the bar stays put.
    let height = (rows * side + 3. * GAP - (ui.cursor().top() - above)).max(side);
    let packs = match &panel.packs {
        Some(Ok(p)) => matrix_engine::stickers::packs_of_kind(panel.local.sorted(p), gif),
        other => {
            let failed = other.is_some();
            ui.allocate_ui_with_layout(Vec2::new(w, height + GAP + bar_slot()), egui::Layout::centered_and_justified(egui::Direction::TopDown), |ui| {
                if failed { ui.label(i18n::t("Stickers unavailable")); } else { ui.spinner(); }
            });
            return;
        }
    };
    let own: Vec<(String, String)> = packs.iter().filter(|p| p.own).map(|p| (p.id.clone(), p.name.clone())).collect();
    if panel.new_pack && !gif && let Some((id, _)) = own.first() {
        panel.section = Some(Section::Pack(id.clone()));
        panel.new_pack = false;
    }
    if reopened {
        // Reopened: an empty Recent or Favourites chosen by hand does not stay while the opening rule finds content.
        let (recent, favourites) = if gif { (&panel.local.gif_recent, &panel.local.gif_favourites) } else { (&panel.local.recent, &panel.local.favourites) };
        let empty = |list| Local::shown(list, &packs).next().is_none();
        if match panel.section { Some(Section::Recent) => empty(recent), Some(Section::Favourites) => empty(favourites), _ => false } {
            panel.section = None;
        }
    }
    let query = panel.query.trim().to_lowercase();
    let known = |s: &Section| match s {
        Section::Pack(id) => packs.iter().any(|p| p.id == *id),
        _ => true,
    };
    let section = panel.section.clone().filter(known).unwrap_or_else(|| first_section(&panel.local, &packs, gif));
    let home = |s: &Sticker| packs.iter().find(|p| p.stickers.iter().any(|x| x.url == s.url));
    let entries: Vec<(&Sticker, Option<&StickerPack>)> = if !query.is_empty() {
        packs.iter().flat_map(|p| {
            let all = p.name.to_lowercase().contains(&query);
            let query = &query;
            p.stickers.iter().filter(move |s| all || s.shortcode.contains(query) || s.body.to_lowercase().contains(query)).map(move |s| (s, Some(p)))
        }).collect()
    } else {
        match &section {
            // The recent ones, then everything already in memory: the packs of this tab and, for GIFs, the favourites.
            Section::Recent => {
                let (recent, favourites): (_, &[Sticker]) = if gif { (&panel.local.gif_recent, &panel.local.gif_favourites) } else { (&panel.local.recent, &[]) };
                let recent = panel.frozen.get(&(window, gif)).unwrap_or(recent);
                recent_first(
                    Local::shown(recent, &packs).map(|s| (s, home(s))),
                    Local::shown(favourites, &packs).map(|s| (s, home(s))).chain(packs.iter().flat_map(|p| p.stickers.iter().map(move |s| (s, Some(p))))),
                    |(s, _)| &s.url,
                )
            }
            Section::Favourites => Local::shown(if gif { &panel.local.gif_favourites } else { &panel.local.favourites }, &packs).map(|s| (s, home(s))).collect(),
            Section::Pack(id) => packs.iter().filter(|p| p.id == *id).flat_map(|p| p.stickers.iter().map(move |s| (s, Some(p)))).collect(),
        }
    };
    let mut act = None;
    let mut pick = None;
    egui::ScrollArea::vertical().id_salt("sticker-grid").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
        if entries.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(side * 0.6);
                ui.label(crate::icons::rich(Icon::Sticker, false, 40.).color(rgb(t.secondary)));
                ui.label(RichText::new(if packs.is_empty() { i18n::t("No sticker packs") } else { i18n::t("No stickers") }).color(rgb(t.secondary)));
                if query.is_empty() && packs.iter().all(|p| p.stickers.is_empty()) && ui.button(crate::icons::with_label(Icon::Plus, i18n::t(if gif { "Add GIF" } else { "Add sticker" }))).clicked() {
                    pick_new(ui.ctx(), gif);
                }
            });
        }
        for row in entries.chunks(cols) {
            ui.horizontal(|ui| {
                for (s, pack) in row {
                    let r = cell(ui, side, s, textures, gif, panel.is_sending(&s.url));
                    if r.clicked() {
                        act = Some(Act::Send(Sticker::clone(s)));
                    }
                    if r.secondary_clicked() {
                        pick = Some((Sticker::clone(s), false));
                    }
                }
            });
        }
    });
    ui.add_space(GAP);
    let mut picked = None;
    let chosen = pick.is_some();
    let on = pick.or(panel.picked.take());
    let (pack, favourite) = on.as_ref().map_or((None, false), |(s, _)| (home(s), panel.local.is_favourite(s, gif)));
    drop(entries);
    panel.picked = on;
    if chosen {
        ui.ctx().request_repaint();
    }
    // The picked sticker's actions take the place of the pack bar, same height.
    actions(ui, &mut panel.picked, None, pack, &own, favourite, true, textures, &mut act);
    if panel.picked.is_none() && act.is_none() {
    let mut bar = |ui: &mut egui::Ui| egui::ScrollArea::horizontal().id_salt("sticker-packs").max_width(w - if crowded { spare } else { 0. }).auto_shrink([!crowded, true]).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            let lit = |s: &Section| query.is_empty() && section == *s;
            for (s, icon, label) in [(Section::Recent, Icon::Clock, i18n::t("Recent")), (Section::Favourites, Icon::Star, i18n::t("Favourites"))] {
                let on = lit(&s);
                if bar_tab(ui, on, label, t, |ui, rect| crate::icons::paint(ui.painter(), rect.center(), icon, on, crate::metrics::get().icon + 4., rgb(if on { t.accent } else { t.secondary }))) {
                    picked = Some(s);
                }
            }
            for p in &packs {
                let s = Section::Pack(p.id.clone());
                if bar_tab(ui, lit(&s), &p.name, t, |ui, rect| pack_picture(ui, rect, p, textures, t)) {
                    picked = Some(s);
                }
            }
        });
    });
    if crowded {
        ui.horizontal(|ui| { bar(ui); top_actions(ui, &mut panel.manage); });
    } else {
        bar(ui);
    }
    }
    if picked.is_some() {
        panel.held = false;
        panel.section = picked;
        panel.new_pack = false;
        panel.query.clear();
    }
    match act {
        Some(Act::Send(s)) if !panel.is_sending(&s.url) => {
            // Marked here too: the session takes `chosen` after this frame.
            panel.sending.insert(s.url.clone(), (std::time::Instant::now(), None));
            // The grid stays where the finger is: the first send must not jump to «Recent» under a second tap.
            panel.held |= panel.section.is_none();
            panel.section = Some(section);
            panel.frozen.entry((window, gif)).or_insert_with(|| panel.local.lists(gif).0.clone());
            panel.local.used(&s, gif);
            panel.chosen = Some(s);
            ui.close();
        }
        Some(Act::Send(_)) => {}
        Some(Act::Favourite(s)) => panel.local.toggle_favourite(&s, gif),
        Some(Act::Edit(e)) => panel.edit(e),
        None => {}
    }
}

/// Lowercase letters, digits and `_` only, as the user types.
fn clean_code(code: &mut String) {
    *code = code.chars().flat_map(char::to_lowercase).map(|c| if c == ' ' || c == '-' { '_' } else { c }).filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_').take(32).collect();
}

fn free(codes: &[String], code: &str) -> bool {
    !codes.iter().any(|k| k == code)
}

/// The first of `sticker1`, `sticker2`, … that the pack does not hold: the name offered for a new sticker.
fn next_code(codes: &[String]) -> String {
    (1..).map(|n| format!("sticker{n}")).find(|c| free(codes, c)).expect("unbounded")
}

/// Focus on the field and its whole text selected, so typing replaces it.
fn select_all(ctx: &egui::Context, id: egui::Id, text: &str) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// `select_all` on every frame until the field really holds the focus (the first frame of a window is only a sizing pass, which drops
/// it); returns whether it is still to be done.
fn select_once(ctx: &egui::Context, id: egui::Id, pending: bool, text: &str) -> bool {
    let pending = pending && !ctx.memory(|m| m.has_focus(id));
    if pending {
        select_all(ctx, id, text);
    }
    pending
}

fn header(ui: &mut egui::Ui, title: &str) -> bool {
    ui.horizontal(|ui| {
        ui.heading(title);
        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| crate::info::close_icon(ui, i18n::t("Close")).clicked()).inner
    })
    .inner
}

fn primary(ui: &mut egui::Ui, enabled: bool, label: &str, width: f32, t: &DesignTokens) -> bool {
    let button = egui::Button::new(RichText::new(label).color(rgb(t.on_accent))).fill(rgb(t.accent));
    ui.add_enabled_ui(enabled, |ui| ui.add_sized([width, crate::metrics::button()], button)).inner.clicked()
}

fn editor(ctx: &egui::Context, panel: &mut Panel, t: &DesignTokens) {
    let own_all: Vec<(String, String, Vec<String>)> = panel.loaded().iter().filter(|p| p.own).map(|p| (p.id.clone(), p.name.clone(), p.stickers.iter().map(|s| s.shortcode.clone()).collect())).collect();
    // A still goes to a pack of the Sticker tab; an animation goes by itself to the GIF pack (names are checked there).
    let is_anim = panel.editor.as_ref().is_some_and(|e| e.animated.is_some());
    let own: Vec<_> = own_all.iter().filter(|(id, ..)| matrix_engine::stickers::is_gif_pack(id) == is_anim).cloned().collect();
    let busy = panel.busy;
    let Some(e) = &mut panel.editor else { return };
    if let Some(a) = &e.animated {
        if e.texture.is_none() {
            let Some(frames) = e.frames.take().or_else(|| matrix_engine::anim::decode(&a.bytes)) else {
                // Not retried every frame, and «Save» is not left on a broken preview.
                panel.editor = None;
                panel.error = Some(i18n::t("Image cannot be used"));
                return;
            };
            e.texture = Some(ctx.load_texture("sticker-editor", egui::ColorImage::from_rgba_unmultiplied([frames.width as usize, frames.height as usize], &frames.rgba[0]), Default::default()));
            e.preview = Some(crate::animation::Owned::new(frames));
        }
    } else if e.ready.is_none() {
        let ready = matrix_engine::stickers::prepare(e.size.0, e.size.1, &e.rgba, e.fill).map_err(drop);
        e.texture = ready.as_ref().ok().map(|r| ctx.load_texture("sticker-editor", egui::ColorImage::from_rgba_unmultiplied([r.side as usize; 2], &r.rgba), Default::default()));
        e.ready = Some(ready);
    }
    let target = e.pack.clone().filter(|id| own.iter().any(|(o, ..)| o == id)).or_else(|| own.first().map(|(id, ..)| id.clone()));
    let codes: &[String] = own.iter().find(|(id, ..)| Some(id) == target.as_ref()).map_or(&[], |(_, _, c)| c.as_slice());
    if !e.edited {
        e.code = next_code(codes);
    }
    let taken = !free(codes, &e.code);
    let (mut close, mut save) = (false, false);
    let modal = egui::Modal::new(egui::Id::new("sticker-editor")).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        let w = (ctx.content_rect().width() - 48.).clamp(200., 320.);
        ui.set_width(w);
        ui.spacing_mut().item_spacing.y = 10.;
        close = header(ui, i18n::t("New sticker"));
        ui.vertical_centered(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(w.min(224.)), Sense::hover());
            ui.painter().rect_filled(rect, 12., rgb(t.input));
            match (&e.texture, &e.ready) {
                (Some(tex), _) if let Some(a) = &e.animated => {
                    let inner = rect.shrink(12.);
                    let fit = tex.size_vec2() * (inner.width() / tex.size_vec2().x.max(tex.size_vec2().y));
                    if let Some(preview) = &mut e.preview {
                        preview.play(ctx, tex, crate::animation::Source::Bytes(&a.bytes));
                    }
                    egui::Image::new(tex).paint_at(ui, egui::Rect::from_center_size(rect.center(), fit));
                    ui.label(RichText::new(format!("{} × {} · {} KB", a.width, a.height, a.bytes.len().div_ceil(1024))).small().color(rgb(t.secondary)));
                }
                (Some(tex), Some(Ok(r))) => {
                    egui::Image::new(tex).paint_at(ui, rect.shrink(12.));
                    ui.label(RichText::new(format!("{0} × {0} · {1} KB", r.side, r.png.len().div_ceil(1024))).small().color(rgb(t.secondary)));
                }
                _ => { ui.colored_label(rgb(t.error), i18n::t("Image cannot be used")); }
            }
        });
        if let Some(w) = e.warning {
            ui.colored_label(rgb(t.error), i18n::t(w));
        }
        // Animations are only fitted in the square (the engine says crop is unavailable): no switch.
        if e.animated.is_none() && crate::settings::switch(ui, i18n::t("Fill the square"), &mut e.fill, t) {
            e.ready = None;
            panel.local.fill = Some(e.fill);
            panel.local.save();
        }
        ui.horizontal(|ui| ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
            let label = ui.label(i18n::t("Name"));
            let id = egui::Id::new("sticker-name");
            e.focused = !select_once(ctx, id, !e.focused, &e.code);
            let field = ui.add(crate::metrics::line(&mut e.code).id(id).hint_text(i18n::t("Name")).desired_width(f32::INFINITY));
            e.edited |= field.changed();
            field.labelled_by(label.id);
        }));
        clean_code(&mut e.code);
        if taken {
            ui.colored_label(rgb(t.error), i18n::t("Name already used"));
        }
        if own.len() > 1 && !is_anim {
            let name = own.iter().find(|(id, ..)| Some(id) == target.as_ref()).map_or("", |(_, n, _)| n.as_str());
            crate::settings::choice(ui, i18n::t("Pack"), name, |ui| {
                for (id, name, _) in &own {
                    crate::choice_sheet::value(ui, &mut e.pack, Some(id.clone()), name);
                }
            });
        }
        let ok = (e.animated.is_some() || matches!(e.ready, Some(Ok(_)))) && matrix_engine::stickers::valid_shortcode(&e.code) && !taken && !busy;
        save = primary(ui, ok, i18n::t("Save"), w, t);
    }));
    if save && let Some(Editor { ready, animated, code, .. }) = panel.editor.take() {
        panel.section = if is_anim { None } else { section_after_save(target.as_deref()) };
        panel.new_pack = !is_anim && target.is_none();
        let default_name = i18n::t("Stickers").to_owned();
        if let Some(a) = animated {
            panel.edit(PackEdit::AddAnimated { pack: target, default_name, shortcode: code, bytes: a.bytes, mimetype: a.mimetype.to_owned(), width: a.width, height: a.height });
        } else if let Some(Ok(ready)) = ready {
            panel.edit(PackEdit::Add { pack: target, default_name, shortcode: code, png: ready.png, side: ready.side });
        }
    } else if close || modal.should_close() {
        panel.editor = None;
    }
}

fn manage(ctx: &egui::Context, panel: &mut Panel, textures: &Avatars, t: &DesignTokens) {
    let Some(mut m) = panel.manage.take() else { return };
    let packs = panel.local.sorted(panel.loaded());
    let own: Vec<(String, String)> = packs.iter().filter(|p| p.own).map(|p| (p.id.clone(), p.name.clone())).collect();
    let (busy, loading) = (panel.busy, panel.packs.is_none());
    let mut act = None;
    let mut shift = None;
    let mut close = false;
    let slot = crate::metrics::button();
    let modal = egui::Modal::new(egui::Id::new("sticker-manage")).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        let w = (ctx.content_rect().width() - 48.).clamp(200., 380.);
        ui.set_width(w);
        close = header(ui, i18n::t("Stickers"));
        error_line(ui, panel);
        egui::ScrollArea::vertical().id_salt("sticker-manage-list").max_height((ctx.content_rect().height() - 5. * slot - 96.).max(2. * slot)).show(ui, |ui| {
            ui.set_width(w);
            if loading {
                ui.spinner();
            }
            for p in &packs {
                let open = m.open.as_deref() == Some(p.id.as_str());
                let row = crate::settings::clickable_row(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(slot), Sense::hover());
                        pack_picture(ui, rect, p, textures, t);
                        ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                            let mut on = p.enabled;
                            if crate::settings::toggle(ui, &i18n::t("Show {name}").replace("{name}", &p.name), &mut on, t) && !busy {
                                act = Some(Act::Edit(PackEdit::Enable { pack: p.id.clone(), on }));
                            }
                            if crate::icons::button(ui, if open { Icon::CaretUp } else { Icon::CaretDown }, false, &p.name).clicked() {
                                m.open = (!open).then(|| p.id.clone());
                                (m.rename, m.delete, m.share, m.picked, m.renaming) = (None, None, None, None, None);
                            }
                            ui.label(RichText::new(p.stickers.len().to_string()).small().color(rgb(t.secondary)));
                            ui.with_layout(crate::dir::row(egui::Align::Center), |ui| ui.add(egui::Label::new(&p.name).truncate()));
                        });
                    });
                });
                if row.response.clicked() && !busy {
                    act = Some(Act::Edit(PackEdit::Enable { pack: p.id.clone(), on: !p.enabled }));
                }
                if !open {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    if crate::icons::button(ui, Icon::ArrowUp, false, i18n::t("Move up")).clicked() { shift = Some((p.id.clone(), true)); }
                    if crate::icons::button(ui, Icon::ArrowDown, false, i18n::t("Move down")).clicked() { shift = Some((p.id.clone(), false)); }
                    if !p.own && crate::icons::button(ui, Icon::Trash, false, i18n::t("Remove pack")).clicked() && !busy {
                        act = Some(Act::Edit(PackEdit::Leave { pack: p.id.clone() }));
                        m.open = None;
                    }
                    if p.own {
                        if crate::icons::button(ui, Icon::PencilSimple, false, i18n::t("Rename")).clicked() { (m.rename, m.delete) = (Some((p.id.clone(), p.name.clone())), None); }
                        if crate::icons::button(ui, Icon::Trash, false, i18n::t("Delete pack")).clicked() { (m.delete, m.rename) = (Some(p.id.clone()), None); }
                    }
                });
                if let Some((id, name)) = m.rename.as_mut().filter(|(id, _)| *id == p.id) {
                    let mut done = false;
                    ui.horizontal(|ui| {
                        ui.add_sized([w - slot - ui.spacing().item_spacing.x, slot], crate::metrics::line(name).hint_text(i18n::t("Name")));
                        done = crate::icons::button(ui, Icon::Check, false, i18n::t("Save")).clicked() && !name.trim().is_empty() && !busy;
                    });
                    if done {
                        act = Some(Act::Edit(PackEdit::Rename { pack: id.clone(), name: name.trim().to_owned() }));
                        m.rename = None;
                    }
                }
                if m.delete.as_deref() == Some(p.id.as_str()) {
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!busy, egui::Button::new(RichText::new(i18n::t("Confirm deletion")).color(rgb(t.error)))).clicked() {
                            act = Some(Act::Edit(PackEdit::Delete { pack: p.id.clone() }));
                            (m.delete, m.open) = (None, None);
                        }
                        if crate::info::close_icon(ui, i18n::t("Cancel")).clicked() {
                            m.delete = None;
                        }
                    });
                }
                if let Some(on) = p.shared {
                    let width = |ui: &egui::Ui, labels: &[&str]| labels.iter().map(|l| crate::metrics::button_width(ui, *l)).sum::<f32>() + labels.len().saturating_sub(1) as f32 * ui.spacing().item_spacing.x;
                    // Buttons come from the far end inwards: the last in reading order first.
                    if !on {
                        let w = width(ui, &[i18n::t("Share pack")]);
                        if crate::metrics::action_row(ui, "", w, |ui| ui.add_enabled(!busy, egui::Button::new(i18n::t("Share pack"))).clicked()) {
                            m.share = Some(p.id.clone());
                        }
                    } else {
                        let link = p.link.clone();
                        let labels = [i18n::t("Copy link"), i18n::t("Send in a chat"), i18n::t("Stop sharing")];
                        let w = width(ui, &labels[if link.is_some() { 0 } else { 2 }..]);
                        crate::metrics::action_row(ui, RichText::new(i18n::t("Shared")).color(rgb(t.secondary)), w, |ui| {
                            if ui.add_enabled(!busy, egui::Button::new(i18n::t("Stop sharing"))).clicked() {
                                act = Some(Act::Edit(PackEdit::Share { pack: p.id.clone(), on: false }));
                            }
                            if let Some(link) = link {
                                if ui.button(i18n::t("Send in a chat")).clicked() {
                                    panel.send_link = Some(link.clone());
                                }
                                if ui.button(i18n::t("Copy link")).clicked() {
                                    crate::touch_menu::note_copy();
                                    ctx.copy_text(link);
                                }
                            }
                        });
                    }
                    if !on && m.share.as_deref() == Some(p.id.as_str()) {
                        ui.label(i18n::t("Anyone with the link will be able to see and use all the stickers in this pack and receive the ones you add. Copies already downloaded cannot be taken back."));
                        ui.horizontal(|ui| ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                            if ui.button(i18n::t("Cancel")).clicked() {
                                m.share = None;
                            }
                            if ui.add_enabled(!busy, egui::Button::new(i18n::t("Share"))).clicked() {
                                act = Some(Act::Edit(PackEdit::Share { pack: p.id.clone(), on: true }));
                                m.share = None;
                            }
                        }));
                    }
                }
                let favourite = m.picked.as_ref().is_some_and(|(s, _)| panel.local.is_favourite(s, matrix_engine::stickers::is_gif_pack(&p.id)));
                actions(ui, &mut m.picked, Some(&mut m.renaming), Some(p), &own, favourite, false, textures, &mut act);
                let (cols, side) = grid(w);
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(GAP);
                    for row in p.stickers.chunks(cols) {
                        ui.horizontal(|ui| {
                            for s in row {
                                if cell(ui, side, s, textures, false, false).clicked() {
                                    (m.picked, m.renaming) = (Some((s.clone(), false)), None);
                                }
                            }
                        });
                    }
                });
            }
        });
        ui.add_space(8.);
        let field = w - slot - ui.spacing().item_spacing.x;
        ui.horizontal(|ui| {
            ui.add_sized([field, slot], crate::metrics::line(&mut m.new_name).hint_text(i18n::t("New pack")));
            if ui.add_enabled_ui(!busy && !m.new_name.trim().is_empty(), |ui| crate::icons::button(ui, Icon::Plus, false, i18n::t("Create pack"))).inner.clicked() {
                act = Some(Act::Edit(PackEdit::Create { name: std::mem::take(&mut m.new_name).trim().to_owned() }));
            }
        });
        ui.horizontal(|ui| {
            ui.add_sized([field, slot], crate::metrics::line(&mut m.import).raw_input(true).hint_text(i18n::t("Room address or link")));
            if ui.add_enabled_ui(!busy && !m.import.trim().is_empty(), |ui| crate::icons::button(ui, Icon::DownloadSimple, false, i18n::t("Add pack from link"))).inner.clicked() {
                act = Some(Act::Edit(PackEdit::Import { room: std::mem::take(&mut m.import).trim().to_owned() }));
            }
        });
        if busy {
            ui.spinner();
        }
    }));
    if let Some((id, up)) = shift {
        let loaded = panel.loaded().to_vec();
        panel.local.shift(&loaded, &id, up);
    }
    match act {
        Some(Act::Favourite(s)) => panel.local.toggle_favourite(&s, m.open.as_deref().is_some_and(matrix_engine::stickers::is_gif_pack)),
        Some(Act::Edit(e)) => panel.edit(e),
        _ => {}
    }
    if !(close || modal.should_close()) {
        panel.manage = Some(m);
    }
}

/// The sheet of a pack link: name, the first pictures and «Add pack».
fn link_sheet(ctx: &egui::Context, panel: &mut Panel, textures: &Avatars, t: &DesignTokens) {
    let Some(sheet) = panel.link.as_ref() else { return };
    let (pack, adding, error) = (sheet.preview.clone(), sheet.adding, sheet.error);
    let (mut add, mut close) = (false, false);
    let modal = egui::Modal::new(egui::Id::new("sticker-link")).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        let w = (ctx.content_rect().width() - 48.).clamp(200., 380.);
        ui.set_width(w);
        close = header(ui, pack.as_ref().map_or(i18n::t("Sticker pack"), |p| p.name.as_str()));
        match &pack {
            None => drop(ui.spinner()),
            Some(p) => {
                ui.label(RichText::new(i18n::plural(p.stickers.len() as u64, "{n} image", "{n} images")).small().color(rgb(t.secondary)));
                let (cols, side) = grid(w);
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::splat(GAP);
                    for row in p.stickers.iter().take(2 * cols).collect::<Vec<_>>().chunks(cols) {
                        ui.horizontal(|ui| row.iter().for_each(|s| drop(cell(ui, side, s, textures, false, false))));
                    }
                });
            }
        }
        if let Some(e) = error {
            ui.colored_label(ui.visuals().error_fg_color, i18n::t(e));
        }
        ui.add_space(8.);
        ui.horizontal(|ui| {
            add = ui.add_enabled(!adding, egui::Button::new(i18n::t("Add pack")).min_size(Vec2::new(0., crate::metrics::button()))).clicked();
            if adding {
                ui.spinner();
            }
        });
    }));
    if add && let Some(sheet) = panel.link.as_mut() {
        let room = sheet.url.as_str().to_owned();
        (sheet.adding, sheet.error) = (true, None);
        panel.edit(PackEdit::Import { room });
    }
    if close || modal.should_close() {
        panel.link = None;
    }
}

/// The editor and the «Stickers» window, over everything; also takes the picture picked with «Add sticker».
pub fn windows(ctx: &egui::Context, panel: &mut Panel, textures: &Avatars, t: &DesignTokens) {
    panel.poll_loading(ctx);
    if let Some(path) = crate::pick::done(i18n::t("Add sticker")) {
        panel.add_file(&path);
    }
    if let Some(path) = crate::pick::done(i18n::t("Add GIF")) {
        panel.add_file(&path);
    }
    manage(ctx, panel, textures, t);
    link_sheet(ctx, panel, textures, t);
    editor(ctx, panel, t);
    if panel.loading.is_some() {
        egui::Area::new(egui::Id::new(LOADING_ID)).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_CENTER, [0., 0.]).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| ui.horizontal(|ui| {
                ui.spinner();
                // The thread finishes on its own and its answer goes nowhere: nothing was written.
                if crate::info::close_icon(ui, i18n::t("Cancel")).clicked() {
                    panel.loading = None;
                }
            }));
        });
    }
    // An error with no surface of its own (a failed pick or save after the windows closed) still has to be seen.
    if panel.error.is_some() && panel.manage.is_none() && panel.editor.is_none() && !panel.open {
        egui::Area::new(egui::Id::new("sticker-error")).order(egui::Order::Foreground).anchor(egui::Align2::CENTER_BOTTOM, [0., -96.]).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| error_line(ui, panel));
        });
    }
}

/// Debug builds, GNOBBI_DEBUG_STICKER_FIXTURE=<packs>: that many packs (0 = the empty state) with painted pictures, no server;
/// GNOBBI_DEBUG_STICKER_QUERY=<text> starts with that search.
#[cfg(debug_assertions)]
pub fn fixture(ctx: &egui::Context, panel: &mut Panel, textures: &mut Avatars) -> bool {
    let Some(count) = matrix_desktop::hooks::var("GNOBBI_DEBUG_STICKER_FIXTURE").ok().and_then(|v| v.parse::<usize>().ok()) else { return false };
    if panel.packs.is_some() {
        return true;
    }
    let names = ["Gatti", "Lavoro", "Estate", "Famiglia"];
    let mut packs = Vec::new();
    for (p, name) in names.iter().enumerate().take(count) {
        let stickers = (0..[11, 4, 7, 2][p]).map(|i| {
            let url = format!("mxc://fixture/{p}-{i}");
            // A disc, a wide bar or a tall bar on transparent: square, landscape and portrait pictures.
            let (w, h) = [(96, 96), (96, 56), (56, 96)][i % 3];
            let hue = egui::ecolor::Hsva::new((p * 5 + i) as f32 / 16., 0.65, 0.9, 1.);
            let mut image = egui::ColorImage::filled([w, h], Color32::TRANSPARENT);
            for y in 0..h {
                for x in 0..w {
                    let (dx, dy) = ((x as f32 + 0.5) / w as f32 - 0.5, (y as f32 + 0.5) / h as f32 - 0.5);
                    if dx * dx + dy * dy < 0.24 {
                        image.pixels[y * w + x] = hue.into();
                    }
                }
            }
            textures.insert(url.clone(), Avatar::Ready(ctx.load_texture(&url, image, Default::default())));
            Sticker { shortcode: format!("s{i}"), body: format!("{name} {i}"), url, mimetype: Some("image/png".into()), width: Some(w as u32), height: Some(h as u32), size: None }
        }).collect();
        packs.push(StickerPack { id: format!("!fixture:x/p{p}"), name: (*name).to_owned(), avatar: None, own: p != 1, enabled: p != 3, shared: match p { 0 => Some(false), 2 => Some(true), _ => None }, link: (p == 2).then(|| matrix_engine::stickers::share_link("!fixture", "x")), stickers });
    }
    panel.packs = Some(Ok(packs));
    panel.query = matrix_desktop::hooks::var("GNOBBI_DEBUG_STICKER_QUERY").unwrap_or_default();
    true
}

/// Debug builds, GNOBBI_EGUI_VIEW=stickers | stickers-manage | stickers-editor: the tab (in a popup frame at the bottom), the window
/// or the editor alone on the sign-in screen, fed by the fixture; for screenshots without an account.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    thread_local!(static DEMO: std::cell::RefCell<(Panel, Avatars)> = Default::default());
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    if !view.starts_with("stickers") {
        return;
    }
    DEMO.with_borrow_mut(|(panel, textures)| {
        if panel.packs.is_none() {
            if !fixture(ctx, panel, textures) {
                panel.packs = Some(Ok(Vec::new()));
            }
            let first = panel.loaded().first().cloned();
            match view.as_str() {
                "stickers-manage" | "stickers-rename" => {
                    let picked = first.as_ref().and_then(|p| p.stickers.first().cloned()).map(|s| (s, false));
                    let renaming = picked.as_ref().filter(|_| view == "stickers-rename").map(|(s, _)| (s.shortcode.clone(), true));
                    panel.manage = Some(Manage { open: first.map(|p| p.id), picked, renaming, ..Default::default() });
                }
                "stickers-editor" => {
                    let rgba: Vec<u8> = (0..300 * 200).flat_map(|i| [(i % 300) as u8, (i / 300) as u8, 160, 255]).collect();
                    panel.add_rgba(300, 200, rgba);
                }
                _ => panel.section = first.map(|p| Section::Pack(p.id)),
            }
        }
        if view == "stickers" {
            egui::Area::new(egui::Id::new("sticker-demo")).order(egui::Order::Foreground).anchor(egui::Align2::LEFT_BOTTOM, [8., -8.]).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).fill(rgb(t.surface)).show(ui, |ui| crate::dir::scope(ui, |ui| show(ui, panel, textures, t, width(ctx.content_rect().width()), ROWS, Default::default())));
            });
        }
        windows(ctx, panel, textures, t);
    });
}

/// The one line saying why a pack change failed.
pub fn edit_error_line(error: matrix_engine::operations::OperationError) -> &'static str {
    use matrix_engine::operations::OperationError as E;
    match error {
        E::TooLarge => "File too large for a sticker",
        E::TooLong => "Video too long",
        E::Unsupported => "This file cannot be a sticker",
        E::Forbidden => "Not allowed by the server",
        E::Unavailable | E::NotFound => "Message or pack not found",
        E::Transport => "Server error, stickers not saved",
        E::Empty => "Pack empty",
        E::WrongScope | E::InvalidInput => "Stickers not saved",
    }
}

/// The one line saying why a pack could not be added from a link or an address.
pub fn import_error_line(error: matrix_engine::operations::OperationError) -> &'static str {
    use matrix_engine::operations::OperationError as E;
    match error {
        E::Forbidden | E::Unavailable | E::NotFound => "Pack no longer shared",
        E::Transport => "Server not reachable",
        E::Empty => "Pack empty",
        E::InvalidInput | E::WrongScope => "Pack address not valid",
        E::TooLarge | E::TooLong | E::Unsupported => "Stickers not saved",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_pasted_file_path_goes_to_the_editor_and_text_or_a_missing_path_does_not() {
        let dir = std::env::temp_dir().join(format!("gnobbi-paste-sticker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("s.png");
        std::fs::write(&file, b"x").unwrap();
        let ctx = crate::icons::test_context();
        let run = |text: String| {
            let (mut panel, mut left) = (Panel::default(), 0);
            let mut output = ctx.run_ui(egui::RawInput { events: vec![egui::Event::Paste(text)], ..Default::default() }, |ui| {
                take_paste(ui, &mut panel);
                left = ui.input(|i| i.events.len());
            });
            output.textures_delta.clear();
            (panel.loading.is_some(), left)
        };
        assert_eq!(run(file.to_string_lossy().into_owned()), (true, 0));
        assert_eq!(run(format!("file://{}", file.display())), (true, 0));
        assert_eq!(run("hello".into()), (false, 1));
        assert_eq!(run(dir.join("nope.png").to_string_lossy().into_owned()), (false, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Linux decodes in a helper process that tests do not have: two pictures instead, counted on the thread that asks.
    fn fake_decoder() {
        #[cfg(target_os = "linux")]
        matrix_engine::clip::set_linux_decoder(|_| {
            DECODED_HERE.with(|n| n.set(n.get() + 1));
            [0, 255].map(|c| matrix_engine::video_play::Frame { width: 64, height: 48, rgba: vec![c; 64 * 48 * 4] }).into()
        });
    }

    #[cfg(target_os = "linux")]
    thread_local!(static DECODED_HERE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

    #[cfg(target_os = "linux")]
    #[test]
    fn a_video_preview_dropped_for_memory_is_not_decoded_on_the_ui_thread() {
        fake_decoder();
        let ctx = crate::icons::test_context();
        let t = matrix_desktop::Theme::Classic.tokens();
        let mut panel = Panel::default();
        panel.add_picture(include_bytes!("../../../../matrix-engine/tests/fixtures/gif_sound.mp4"));
        wait(&mut panel);
        let draw = |panel: &mut Panel| ctx.run_ui(egui::RawInput::default(), |ui| windows(ui.ctx(), panel, &Avatars::default(), &t)).textures_delta.clear();
        draw(&mut panel);
        // Long enough unseen, then pictures over the hard cap: the preview's frames go.
        crate::animation::advance(3000);
        for key in ["$a", "$b", "$c"] {
            crate::animation::insert(key.into(), matrix_engine::anim::Frames { width: 5000, height: 5000, rgba: vec![vec![0; 100_000_000]], delays_ms: vec![20], scaled: false });
        }
        for _ in 0..40 {
            draw(&mut panel);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(DECODED_HERE.get(), 0);
        assert!(panel.editor.is_some() && panel.error.is_none());
        crate::animation::clear();
    }

    #[test]
    fn cancel_on_the_preparation_spinner_drops_the_answer() {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let t = matrix_desktop::Theme::Classic.tokens();
        let mut panel = Panel::default();
        let (tx, rx) = std::sync::mpsc::channel();
        panel.loading = Some(rx);
        let mut draw = |panel: &mut Panel, events| {
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| windows(ui.ctx(), panel, &Avatars::default(), &t));
            out.textures_delta.clear();
            out.platform_output.accesskit_update
        };
        draw(&mut panel, Vec::new());
        let update = draw(&mut panel, Vec::new()).expect("accesskit");
        let at = update.nodes.iter().find(|(_, n)| n.label() == Some(i18n::t("Cancel"))).and_then(|(_, n)| n.bounds()).expect("the cancel button");
        let pos = egui::pos2(((at.x0 + at.x1) / 2.) as f32, ((at.y0 + at.y1) / 2.) as f32);
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)]] {
            draw(&mut panel, events);
        }
        assert!(panel.loading.is_none());
        assert!(tx.send(Loaded::Unusable("x")).is_err(), "nobody listens any more");
        assert!(panel.editor.is_none() && panel.error.is_none());
    }

    /// A video picked for the GIF pack stays a video, silent; the picker's copy is removed, the user's own file is not.
    #[test]
    fn a_picked_video_becomes_a_gif_and_the_picker_copy_is_removed() {
        fake_decoder();
        let fixture = include_bytes!("../../../../matrix-engine/tests/fixtures/gif_sound.mp4");
        let copy = std::env::temp_dir().join(format!("robius-file-picker-test-{}", std::process::id()));
        let own = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(&copy).unwrap();
        for file in [copy.join("clip.mp4"), own.path().join("clip.mp4")] {
            std::fs::write(&file, fixture).unwrap();
            let ctx = crate::icons::test_context();
            let mut panel = Panel::default();
            panel.add_file(&file);
            while panel.loading.is_some() {
                panel.poll_loading(&ctx);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(panel.error, None);
            let kept = panel.editor.as_ref().and_then(|e| e.animated.as_ref()).expect("the editor of a moving picture");
            assert_eq!((kept.mimetype, kept.width, kept.height), ("video/mp4", 64, 48));
            assert!(!kept.bytes.windows(4).any(|w| w == b"soun"), "no sound is uploaded");
        }
        assert!(!copy.join("clip.mp4").exists(), "no plaintext copy stays");
        assert!(own.path().join("clip.mp4").exists());
        let _ = std::fs::remove_dir_all(copy);
    }

    fn room(id: &str, account: u64) -> matrix_domain::RoomScope {
        matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(account), room_id: matrix_domain::RoomId::new(id) }
    }

    fn named(name: &str) -> StickerPack {
        StickerPack { id: format!("!r:x/{name}"), name: name.to_owned(), avatar: None, own: false, enabled: false, shared: None, link: None, stickers: Vec::new() }
    }

    /// The reads of `scope` the app would send over `seconds` with every answer `answer`, polled once a second.
    fn reads(panel: &mut Panel, scope: &matrix_domain::RoomScope, answer: Result<Vec<StickerPack>, matrix_engine::operations::OperationError>, seconds: u64) -> Vec<u64> {
        let t0 = std::time::Instant::now();
        let mut sent = Vec::new();
        for s in 0..=seconds {
            let now = t0 + std::time::Duration::from_secs(s);
            if panel.ask_room_packs(scope, now, false) {
                sent.push(s);
                panel.room_packs_answer(scope, &answer, now);
            }
        }
        sent
    }

    #[test]
    fn a_transient_room_packs_error_is_read_again_and_an_empty_list_clears_it() {
        use matrix_engine::operations::OperationError as E;
        let (mut panel, scope) = (Panel::default(), room("!a:x", 1));
        let now = std::time::Instant::now();
        assert!(panel.ask_room_packs(&scope, now, false));
        panel.room_packs_answer(&scope, &Err(E::Transport), now);
        assert!(!panel.room_failed(&scope), "one transient failure shows nothing");
        assert!(!panel.ask_room_packs(&scope, now + std::time::Duration::from_secs(4), false), "not before the wait is over");
        let later = now + matrix_desktop::RETRY_AFTER;
        assert!(panel.ask_room_packs(&scope, later, false));
        panel.room_packs_answer(&scope, &Ok(Vec::new()), later);
        assert!(!panel.room_failed(&scope));
        assert!(!panel.ask_room_packs(&scope, later + std::time::Duration::from_secs(60), false), "an empty list is an answer");
    }

    #[test]
    fn a_permanent_room_packs_error_is_not_read_again_until_the_tab_opens_again() {
        use matrix_engine::operations::OperationError as E;
        for e in [E::Forbidden, E::Unavailable, E::InvalidInput, E::WrongScope] {
            let (mut panel, scope) = (Panel::default(), room("!a:x", 1));
            assert_eq!(reads(&mut panel, &scope, Err(e), 120).len(), 1, "{e:?}");
            assert!(panel.room_failed(&scope));
        }
    }

    #[test]
    fn a_room_packs_error_that_keeps_coming_stops_after_the_budget_and_shows_only_in_the_tab() {
        use matrix_engine::operations::OperationError as E;
        let (mut panel, scope) = (Panel::default(), room("!a:x", 1));
        // Three reads in all (two retries), the waits of live media: 5 s, then 10 s.
        assert_eq!(reads(&mut panel, &scope, Err(E::Transport), 120), [0, 5, 15]);
        assert!(panel.room_failed(&scope));
        // Above the composer nothing is drawn for it: no rows, no «Packs not loaded».
        let ctx = crate::icons::test_context();
        let mut drawn = None;
        let mut output = ctx.run_ui(Default::default(), |ui| drawn = Some(ui.scope(|ui| room_packs_box(ui, &mut panel, &scope)).response.rect.height()));
        output.textures_delta.clear();
        assert_eq!(drawn, Some(0.));
    }

    #[test]
    fn a_waiting_read_tells_the_session_when_to_repaint() {
        use matrix_engine::operations::OperationError as E;
        let (mut panel, scope) = (Panel::default(), room("!a:x", 1));
        let now = std::time::Instant::now();
        assert_eq!(panel.room_packs_retry_in(&scope, now), None, "nothing waits");
        assert!(panel.ask_room_packs(&scope, now, false));
        assert_eq!(panel.room_packs_retry_in(&scope, now), None, "a read in flight has its answer to wake the app");
        panel.room_packs_answer(&scope, &Err(E::Transport), now);
        assert_eq!(panel.room_packs_retry_in(&scope, now), Some(matrix_desktop::RETRY_AFTER));
        assert_eq!(panel.room_packs_retry_in(&scope, now + std::time::Duration::from_secs(2)), Some(matrix_desktop::RETRY_AFTER - std::time::Duration::from_secs(2)));
        assert_eq!(panel.room_packs_retry_in(&scope, now + std::time::Duration::from_secs(60)), Some(std::time::Duration::ZERO), "due: repaint now");
        assert!(panel.ask_room_packs(&scope, now + matrix_desktop::RETRY_AFTER, false));
        panel.room_packs_answer(&scope, &Err(E::Forbidden), now);
        assert_eq!(panel.room_packs_retry_in(&scope, now), None, "failed: no timer");
    }

    #[test]
    fn a_failed_edit_during_a_read_neither_doubles_it_nor_lets_the_old_answer_win() {
        use matrix_engine::operations::OperationError as E;
        let (mut panel, scope, other) = (Panel::default(), room("!a:x", 1), room("!b:x", 1));
        let now = std::time::Instant::now();
        assert!(panel.ask_room_packs(&scope, now, false));
        assert!(panel.ask_room_packs(&other, now, false));
        panel.room_packs_answer(&other, &Err(E::Forbidden), now);
        panel.edited(&Err(E::Transport));
        panel.edited(&Err(E::Transport)); // a second failed edit keeps the stale read, it does not forget it
        assert!(!panel.ask_room_packs(&scope, now, false), "the first read is still in flight: no second request");
        assert!(panel.ask_room_packs(&other, now, false), "a failed room comes back");
        panel.room_packs_answer(&scope, &Ok(vec![named("old")]), now);
        assert!(!matches!(panel.room_packs.get(&scope), Some(RoomPacks::Ready(_))), "the old answer is dropped");
        assert!(panel.ask_room_packs(&scope, now, false), "then one new read");
        panel.room_packs_answer(&scope, &Ok(vec![named("new")]), now);
        assert!(matches!(panel.room_packs.get(&scope), Some(RoomPacks::Ready(l)) if l[0].name == "new"));
    }

    #[test]
    fn an_answer_for_another_room_or_account_or_a_read_not_asked_is_dropped() {
        use matrix_engine::operations::OperationError as E;
        let (mut panel, a, b, other) = (Panel::default(), room("!a:x", 1), room("!b:x", 1), room("!a:x", 2));
        let now = std::time::Instant::now();
        assert!(panel.ask_room_packs(&a, now, false));
        panel.room_packs_answer(&b, &Ok(vec![named("late")]), now);
        panel.room_packs_answer(&other, &Err(E::Forbidden), now);
        assert!(!panel.room_failed(&b) && !panel.room_failed(&other));
        assert!(panel.ask_room_packs(&b, now, false) && panel.ask_room_packs(&other, now, false), "each scope has its own read");
        panel.room_packs_answer(&a, &Ok(vec![named("one")]), now);
        panel.room_packs_answer(&a, &Ok(vec![named("late")]), now); // the same read answered twice
        assert!(matches!(panel.room_packs.get(&a), Some(RoomPacks::Ready(l)) if l.len() == 1 && l[0].name == "one"));
        // A reset (a failed edit, another account) drops what was asked: the late answer finds nobody.
        panel.room_packs = Default::default();
        panel.room_packs_answer(&b, &Ok(vec![named("late")]), now);
        assert!(panel.room_packs.is_empty());
    }

    #[test]
    fn one_read_per_room_in_flight_and_none_while_waiting() {
        use matrix_engine::operations::OperationError as E;
        let (mut panel, scope) = (Panel::default(), room("!a:x", 1));
        let now = std::time::Instant::now();
        assert!(panel.ask_room_packs(&scope, now, false));
        for i in 0..100 {
            assert!(!panel.ask_room_packs(&scope, now + std::time::Duration::from_millis(i), true), "asking, the answer is awaited (even with the tab opening)");
        }
        panel.room_packs_answer(&scope, &Err(E::Transport), now);
        for i in 0..100 {
            assert!(!panel.ask_room_packs(&scope, now + std::time::Duration::from_millis(i), true), "waiting, the tab opening does not skip the wait");
        }
    }

    #[test]
    fn opening_the_tab_again_reads_a_failed_room_once_not_every_frame() {
        use matrix_engine::operations::OperationError as E;
        let (mut panel, scope) = (Panel::default(), room("!a:x", 1));
        assert_eq!(reads(&mut panel, &scope, Err(E::Forbidden), 10).len(), 1);
        let now = std::time::Instant::now();
        assert!(!panel.ask_room_packs(&scope, now, false), "failed and not opening: left alone");
        assert!(panel.ask_room_packs(&scope, now, true), "the tab opens: one more try");
        panel.room_packs_answer(&scope, &Err(E::Forbidden), now);
        assert!(!panel.ask_room_packs(&scope, now, false), "and again no loop per frame");
        assert!(panel.ask_room_packs(&scope, now, true));
        panel.room_packs_answer(&scope, &Ok(vec![named("ok")]), now);
        assert!(!panel.room_failed(&scope));
        assert!(!panel.ask_room_packs(&scope, now, true), "a loaded room is not read again");
    }

    #[test]
    fn the_tab_opening_is_one_edge_per_opening() {
        let mut panel = Panel::default();
        let mut edges = Vec::new();
        for shown in [false, true, true, true, false, false, true, true] {
            panel.open = shown;
            edges.push(panel.tab_opening());
        }
        assert_eq!(edges, [false, true, false, false, false, false, true, false]);
    }

    #[test]
    fn a_failed_pack_edit_says_why_and_every_line_is_translated() {
        use matrix_engine::operations::OperationError as E;
        let mut panel = Panel::default();
        for e in [E::TooLarge, E::Unsupported, E::Forbidden, E::Unavailable, E::Transport] {
            panel.edited(&Err(e));
            assert_eq!(panel.error, Some(i18n::t(edit_error_line(e))));
            assert_ne!(edit_error_line(e), "Stickers not saved");
        }
        assert_ne!(edit_error_line(E::TooLarge), edit_error_line(E::Unsupported));
        let it = include_str!("../../../locales/it.tsv");
        for key in ["File too large for a sticker", "This file cannot be a sticker", "Message or pack not found", "Server error, stickers not saved"] {
            assert!(it.contains(&format!("\t{key}\t")), "{key}");
        }
    }

    /// Only a «Add to my GIFs» that went through says so; a failed one shows the error alone.
    #[test]
    fn a_saved_gif_message_is_confirmed_and_a_failed_one_is_not() {
        use matrix_engine::operations::OperationError as E;
        let add = |gif| PackEdit::AddMessage { pack: None, default_name: "Stickers".into(), room: "!r:s".into(), event: "$e".into(), gif };
        let mut panel = Panel::default();
        for (edit, result, said) in [(add(true), Ok(()), Some("Added to my GIFs")), (add(true), Err(E::TooLarge), None), (add(false), Ok(()), None), (PackEdit::Create { name: "x".into() }, Ok(()), None)] {
            panel.edit(edit);
            panel.edits.clear();
            assert_eq!(panel.edited(&result), said.map(i18n::t));
            assert_eq!(panel.error.is_some(), result.is_err());
        }
    }

    #[test]
    fn a_pack_link_opens_the_sheet_adds_with_readable_errors_and_other_links_stay_links() {
        use matrix_engine::operations::OperationError as E;
        let url = |s: &str| matrix_desktop::SafeWebUrl::parse(s).unwrap();
        let link = url("https://matrix.to/#/!pack:s.org?via=s.org");
        let mut panel = Panel::default();
        for other in ["https://matrix.to/#/@u:s.org", "https://matrix.to/#/#chat:s.org", "https://matrix.to/#/!r:s.org/$e?via=s.org", "https://example.org/"] {
            assert!(!panel.open_link(&url(other)), "{other}");
        }
        assert!(panel.open_link(&link));
        // Not a pack (or unreadable): the link comes back once, to open as any other.
        panel.previewed(link.as_str(), &Err(E::Forbidden));
        assert!((panel.link.is_none(), panel.reopen.take() == Some(link.clone())) == (true, true));
        assert!(!panel.open_link(&link));
        // A pack: the sheet adds it; each failure has its line; success closes.
        let mut panel = Panel::default();
        assert!(panel.open_link(&link));
        panel.previewed(link.as_str(), &Ok(pack("!pack:s.org/")));
        for (e, line) in [(E::Forbidden, "Pack no longer shared"), (E::Transport, "Server not reachable"), (E::Empty, "Pack empty")] {
            panel.link.as_mut().unwrap().adding = true;
            panel.edit(PackEdit::Import { room: link.as_str().to_owned() });
            panel.edited(&Err(e));
            assert_eq!(panel.link.as_ref().unwrap().error, Some(i18n::t(line)), "{e:?}");
        }
        panel.link.as_mut().unwrap().adding = true;
        panel.edit(PackEdit::Import { room: link.as_str().to_owned() });
        panel.edited(&Ok(()));
        assert!(panel.link.is_none() && panel.error.is_none());
        let it = include_str!("../../../locales/it.tsv");
        for key in ["Pack no longer shared", "Server not reachable", "Pack empty", "Remove pack"] {
            assert!(it.contains(&format!("\t{key}\t")), "{key}");
        }
    }

    fn sticker(n: usize) -> Sticker {
        Sticker { shortcode: format!("s{n}"), body: format!("Sticker {n}"), url: format!("mxc://x/{n}"), mimetype: None, width: Some(64), height: None, size: None }
    }

    fn pack(id: &str) -> StickerPack {
        StickerPack { id: id.into(), name: id.to_uppercase(), avatar: None, own: true, enabled: true, shared: None, link: None, stickers: (0..7).map(sticker).collect() }
    }

    #[test]
    fn the_panel_opens_on_recent_then_favourites_then_the_first_pack() {
        let packs = [pack("a"), pack("b")];
        let mut local = Local::default();
        assert_eq!(first_section(&local, &packs, false), Section::Pack("a".into()));
        assert_eq!(first_section(&local, &[], false), Section::Recent, "nothing anywhere");
        local.favourites.push(sticker(1));
        assert_eq!(first_section(&local, &packs, false), Section::Favourites);
        local.recent.push(sticker(2));
        assert_eq!(first_section(&local, &packs, false), Section::Recent, "recent wins over favourites");
    }

    #[test]
    fn after_saving_the_panel_shows_the_destination_pack() {
        assert_eq!(section_after_save(Some("b")), Some(Section::Pack("b".into())));
        assert_eq!(section_after_save(None), None, "new account: the pack does not exist yet");
    }

    #[test]
    fn grid_fills_the_width_with_touch_sized_cells_from_300_to_600() {
        const _: () = assert!(MIN_CELL >= 44.);
        for window in (300..=600).step_by(7) {
            for zoom in [1., 1.15, 1.34] {
                let w = width(window as f32 / zoom);
                let (cols, side) = grid(w);
                assert!(side >= MIN_CELL, "{window} {zoom}: {side}");
                assert!((cols as f32 * side + (cols - 1) as f32 * GAP - w).abs() < 0.01, "{window} {zoom}: the grid is as wide as the tab");
                assert!(w + 40. <= (window as f32 / zoom).max(240.), "{window} {zoom}: the tab fits the window");
            }
        }
        assert_eq!(grid(372.).0, 5);
        assert_eq!(grid(10.).0, 1);
    }

    /// One frame of the tab in a window `window` wide: its rect, the rects of the sticker cells and of the pack-bar slots.
    fn frame(ctx: &egui::Context, window: f32, panel: &mut Panel, events: Vec<egui::Event>) -> (egui::Rect, Vec<egui::Rect>, Vec<egui::Rect>) {
        let t = matrix_desktop::Theme::Classic.tokens();
        let mut area = egui::Rect::NOTHING;
        RECTS.take();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(window, 700.))), events, ..Default::default() }, |ui| {
            area = ui.scope(|ui| show(ui, panel, &Avatars::new(), &t, width(window), ROWS, Default::default())).response.rect;
        });
        out.textures_delta.clear();
        let (cells, slots) = RECTS.take();
        (area, cells, slots)
    }

    /// A 436 pt phone at zoom 150 leaves 291 pt: tabs, search and the two actions stay inside the tab, in a box as tall as without the tabs.
    #[test]
    fn sticker_and_gif_heads_fit_a_phone_at_zoom_150() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let t = matrix_desktop::Theme::Classic.tokens();
        let w = 291. - 2. * crate::emoji_picker::SIDE_PAD;
        let mut area = |gif: bool, tabs: bool| {
            ctx.data_mut(|d| { d.insert_temp(egui::Id::new(TAB_ID), true); d.insert_temp(egui::Id::new(GIF_ID), gif); });
            let mut panel = Panel { packs: Some(Ok(vec![pack("a")])), ..Default::default() };
            let mut area = egui::Rect::NOTHING;
            for _ in 0..3 {
                let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(291., 700.))), ..Default::default() }, |ui| {
                    area = ui.scope(|ui| show(ui, &mut panel, &Avatars::new(), &t, w, ROWS, crate::emoji_picker::Head { tabs, ..Default::default() })).response.rect;
                });
                out.textures_delta.clear();
            }
            area
        };
        for gif in [false, true] {
            let (plain, tabbed) = (area(gif, false), area(gif, true));
            assert!(tabbed.width() <= w + 0.5, "gif {gif}: {tabbed:?} is wider than {w}");
            assert!((tabbed.height() - plain.height()).abs() < 0.5, "gif {gif}: {tabbed:?} {plain:?}");
        }
        ctx.data_mut(|d| { d.remove_temp::<bool>(egui::Id::new(TAB_ID)); d.remove_temp::<bool>(egui::Id::new(GIF_ID)); });
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn the_pack_link_is_an_exact_field() {
        let ctx = crate::exact_fields_tests::context();
        let mut panel = Panel { packs: Some(Ok(vec![])), manage: Some(Default::default()), ..Default::default() };
        let t = matrix_desktop::Theme::Classic.tokens();
        let found = crate::exact_fields_tests::purposes(&ctx, |ui| manage(ui.ctx(), &mut panel, &Avatars::new(), &t));
        assert!(found.contains(&egui::IMEPurpose::Terminal), "{found:?}");
    }

    fn layout(window: f32, panel: &mut Panel) -> (egui::Rect, Vec<egui::Rect>, Vec<egui::Rect>) {
        let ctx = crate::icons::test_context();
        (0..3).map(|_| frame(&ctx, window, panel, Vec::new())).last().unwrap()
    }

    fn tap(ctx: &egui::Context, panel: &mut Panel, pos: egui::Pos2) {
        press(ctx, panel, pos, egui::PointerButton::Primary);
    }

    fn press(ctx: &egui::Context, panel: &mut Panel, pos: egui::Pos2, which: egui::PointerButton) {
        let button = |pressed| egui::Event::PointerButton { pos, button: which, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)], Vec::new()] {
            frame(ctx, 390., panel, events);
        }
    }

    #[test]
    fn a_tap_sends_the_sticker_and_remembers_it_and_the_bar_changes_the_pack_shown() {
        let ctx = crate::icons::test_context();
        let mut small = pack("b");
        small.stickers.truncate(3);
        let mut panel = Panel { packs: Some(Ok(vec![pack("a"), small])), ..Default::default() };
        let (_, cells, slots) = (0..3).map(|_| frame(&ctx, 390., &mut panel, Vec::new())).last().unwrap();
        tap(&ctx, &mut panel, cells[2].center());
        assert_eq!(panel.chosen.take().map(|s| s.shortcode), Some("s2".to_owned()));
        assert_eq!(panel.local.recent.iter().map(|s| s.shortcode.as_str()).collect::<Vec<_>>(), ["s2"]);
        // With something recent the tab opens there; the fourth slot (after Recent, Favourites and pack a) is pack b.
        assert_eq!(frame(&ctx, 390., &mut panel, Vec::new()).1.len(), 7);
        tap(&ctx, &mut panel, slots[3].center());
        assert_eq!(panel.section, Some(Section::Pack("b".into())));
        let (_, cells, slots) = frame(&ctx, 390., &mut panel, Vec::new());
        assert_eq!((cells.len(), slots.len()), (3, 4));
        // A right click (a long press on touch) puts the sticker's actions where the pack bar was; choosing one brings the bar back.
        press(&ctx, &mut panel, cells[1].center(), egui::PointerButton::Secondary);
        assert_eq!(panel.picked.as_ref().map(|(s, _)| s.shortcode.as_str()), Some("s1"));
        let (_, cells, slots) = frame(&ctx, 390., &mut panel, Vec::new());
        assert_eq!((cells.len(), slots.len()), (4, 0), "the grid plus the picked sticker, no pack bar");
        assert!(panel.chosen.is_none() && cells[3].height() >= 44.);
    }

    #[test]
    fn a_double_tap_on_the_same_sticker_sends_it_once() {
        let ctx = crate::icons::test_context();
        let mut panel = Panel { packs: Some(Ok(vec![pack("a")])), ..Default::default() };
        let (_, cells, _) = (0..3).map(|_| frame(&ctx, 390., &mut panel, Vec::new())).last().unwrap();
        tap(&ctx, &mut panel, cells[2].center());
        assert_eq!(panel.chosen.take().map(|s| s.shortcode), Some("s2".to_owned()));
        tap(&ctx, &mut panel, cells[2].center());
        assert_eq!(panel.chosen.take().map(|s| s.shortcode), None, "the second tap is the same send");
    }

    #[test]
    fn the_picture_is_free_again_once_the_queue_answered_and_a_moment_passed() {
        let mut panel = Panel::default();
        let id = matrix_domain::TransactionId::new("t");
        panel.queued(id.clone(), "mxc://t/a");
        panel.echoed(&id);
        panel.sending.get_mut("mxc://t/a").unwrap().0 -= AGAIN;
        assert!(panel.is_sending("mxc://t/a"), "still being prepared, however long it takes");
        assert!(!panel.answered(&id), "it showed its echo");
        assert!(!panel.is_sending("mxc://t/a"), "a second send on purpose goes");
    }

    // The first tap must not move what is under the second one: Recent keeps its order until the tab reopens.
    #[test]
    fn recent_keeps_its_order_under_the_finger_until_the_tab_reopens() {
        for gif in [false, true] {
            let (ctx, mut panel) = two_packs(gif);
            for n in [2, 1, 0] {
                panel.local.used(&sticker(n), gif);
            }
            panel.section = Some(Section::Recent);
            let (_, cells, _) = (0..3).map(|_| frame(&ctx, 390., &mut panel, Vec::new())).last().unwrap();
            tap(&ctx, &mut panel, cells[2].center());
            assert_eq!(panel.chosen.take().map(|s| s.shortcode), Some("s2".to_owned()), "gif {gif}");
            tap(&ctx, &mut panel, cells[2].center());
            assert_eq!(panel.chosen.take().map(|s| s.shortcode), None, "gif {gif}: the same sticker is still there");
            assert_eq!(grid_numbers(&ctx, &mut panel), [0, 1, 2, 3, 4, 5], "gif {gif}: order held");
            closed(&ctx);
            assert_eq!(grid_numbers(&ctx, &mut panel), [2, 0, 1, 3, 4, 5], "gif {gif}: reopened");
        }
    }

    /// The sticker numbers in the grid, in order: each cell is picked with a right click (keep them within the visible rows).
    fn grid_numbers(ctx: &egui::Context, panel: &mut Panel) -> Vec<usize> {
        let (_, cells, _) = (0..3).map(|_| frame(ctx, 390., panel, Vec::new())).last().unwrap();
        cells.iter().map(|cell| {
            press(ctx, panel, cell.center(), egui::PointerButton::Secondary);
            panel.picked.take().expect("a sticker under the cell").0.shortcode[1..].parse().unwrap()
        }).collect()
    }

    /// A context on the Sticker or GIF tab, with packs `a` (0..3) and `b` (2..6, so 2 is in both).
    fn two_packs(gif: bool) -> (egui::Context, Panel) {
        let ctx = crate::icons::test_context();
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(GIF_ID), gif));
        let named = |n: &str, numbers: std::ops::Range<usize>| {
            let id = if gif { format!("!{n}:x/{}", matrix_engine::stickers::GIF_KEY) } else { n.to_owned() };
            StickerPack { stickers: numbers.map(sticker).collect(), ..pack(&id) }
        };
        (ctx, Panel { packs: Some(Ok(vec![named("a", 0..3), named("b", 2..6)])), ..Default::default() })
    }

    #[test]
    fn the_clock_shows_everything_with_the_recent_ones_first() {
        for gif in [false, true] {
            let (ctx, mut panel) = two_packs(gif);
            // Nothing recent: the tab opens on pack a; a tap on the clock still shows everything.
            let (_, cells, slots) = (0..3).map(|_| frame(&ctx, 390., &mut panel, Vec::new())).last().unwrap();
            assert_eq!(cells.len(), 3, "gif {gif}");
            tap(&ctx, &mut panel, slots[0].center());
            assert_eq!(panel.section, Some(Section::Recent), "gif {gif}");
            assert_eq!(grid_numbers(&ctx, &mut panel), [0, 1, 2, 3, 4, 5], "gif {gif}: no recent");
            // Last used first; 20 is in no pack any more. Using one again moves it up, not doubled.
            for n in [4, 20, 1, 4] {
                panel.local.used(&sticker(n), gif);
            }
            assert_eq!(grid_numbers(&ctx, &mut panel), [4, 1, 0, 2, 3, 5], "gif {gif}: order of use");
            // Favourites follow the recent ones on the GIF tab only.
            panel.local.toggle_favourite(&sticker(3), gif);
            panel.local.toggle_favourite(&sticker(1), gif);
            let expected: &[usize] = if gif { &[4, 1, 3, 0, 2, 5] } else { &[4, 1, 0, 2, 3, 5] };
            assert_eq!(grid_numbers(&ctx, &mut panel), expected, "gif {gif}: favourites");
        }
    }

    #[test]
    fn removed_stickers_and_gifs_leave_recent_and_favourites_without_being_erased() {
        for gif in [false, true] {
            let (ctx, mut panel) = two_packs(gif);
            let file = std::env::temp_dir().join(format!("gnobbi-stickers-removed-{gif}-{}.json", std::process::id()));
            panel.local = Local::load(file.clone());
            for n in [1, 4] {
                panel.local.used(&sticker(n), gif);
                panel.local.toggle_favourite(&sticker(n), gif);
            }
            let saved = |panel: &mut Panel| { let (r, f) = panel.local.lists(gif); (r.len(), f.len()) };
            let full = panel.packs.clone().unwrap().unwrap();
            // Still loading, then a network error: nothing is shown, nothing is forgotten.
            for packs in [None, Some(Err(()))] {
                panel.packs = packs;
                frame(&ctx, 390., &mut panel, Vec::new());
                assert_eq!(saved(&mut panel), (2, 2), "gif {gif}");
            }
            let grid = |panel: &mut Panel, section| { panel.section = Some(section); grid_numbers(&ctx, panel) };
            // 1 removed from its pack `a`.
            let mut packs = full.clone();
            packs[0].stickers.retain(|s| s.shortcode != "s1");
            panel.packs = Some(Ok(packs));
            assert_eq!(grid(&mut panel, Section::Recent), [4, 0, 2, 3, 5], "gif {gif}: removed from the pack");
            assert_eq!(grid(&mut panel, Section::Favourites), [4], "gif {gif}: removed from the pack");
            // Pack `b` deleted or disabled: it is no longer listed. Also after a restart.
            panel.local = Local::load(file.clone());
            panel.packs = Some(Ok(full[..1].to_vec()));
            assert_eq!(grid(&mut panel, Section::Recent), [1, 0, 2], "gif {gif}: pack gone");
            assert_eq!(grid(&mut panel, Section::Favourites), [1], "gif {gif}: pack gone");
            // No pack left: the tab does not open on an empty list, and the entries are still saved.
            assert_eq!(first_section(&panel.local, &[], gif), Section::Recent);
            panel.packs = Some(Ok(Vec::new()));
            assert_eq!(grid(&mut panel, Section::Recent), [0usize; 0], "gif {gif}: no packs");
            assert_eq!(saved(&mut panel), (2, 2), "gif {gif}");
            panel.packs = Some(Ok(full));
            assert_eq!(grid(&mut panel, Section::Favourites), [4, 1], "gif {gif}: enabled again");
            let _ = std::fs::remove_file(file);
        }
    }

    #[test]
    fn favourites_pack_tabs_and_search_do_not_take_what_the_clock_shows() {
        for gif in [false, true] {
            let (ctx, mut panel) = two_packs(gif);
            panel.local.used(&sticker(20), gif);
            panel.local.used(&sticker(4), gif);
            panel.local.toggle_favourite(&sticker(1), gif);
            panel.local.toggle_favourite(&sticker(3), gif);
            panel.section = Some(Section::Favourites);
            assert_eq!(grid_numbers(&ctx, &mut panel), [3, 1], "gif {gif}: favourites only");
            panel.section = Some(Section::Pack(panel.loaded()[1].id.clone()));
            assert_eq!(grid_numbers(&ctx, &mut panel), [2, 3, 4, 5], "gif {gif}: that pack only, in its order");
            // Search looks in the packs only, from the clock too; a tap on the clock ends it.
            panel.section = Some(Section::Recent);
            panel.query = "s4".into();
            assert_eq!(grid_numbers(&ctx, &mut panel), [4], "gif {gif}: search");
            panel.query = "s20".into();
            assert_eq!(grid_numbers(&ctx, &mut panel), [0usize; 0], "gif {gif}: a recent one outside the packs is not searched");
            let (_, _, slots) = frame(&ctx, 390., &mut panel, Vec::new());
            tap(&ctx, &mut panel, slots[0].center());
            assert!(panel.query.is_empty(), "gif {gif}");
            assert_eq!(grid_numbers(&ctx, &mut panel)[0], 4, "gif {gif}");
        }
    }

    #[test]
    fn cells_stay_inside_the_tab_and_the_pack_bar_is_fixed_with_touch_sized_slots() {
        for window in [300., 390., 600.] {
            let mut full = Panel { packs: Some(Ok(vec![pack("a"), pack("b")])), ..Default::default() };
            let mut empty = Panel { packs: Some(Ok(Vec::new())), ..Default::default() };
            let (a, cells, slots) = layout(window, &mut full);
            let (b, none, empty_slots) = layout(window, &mut empty);
            assert!((a.width() - width(window)).abs() < 1. && a.right() <= window, "{window}: {a:?}");
            assert_eq!((cells.len(), none.len(), slots.len(), empty_slots.len()), (7, 0, 4, 2), "{window}");
            assert!(cells.iter().all(|c| c.left() >= a.left() - 0.01 && c.right() <= a.right() + 0.01 && c.width() >= MIN_CELL), "{window}: {cells:?}");
            for pair in cells.windows(2) {
                assert!(pair[0].right() <= pair[1].left() + 0.01 || pair[0].bottom() <= pair[1].top() + 0.01, "{window}: cells do not overlap");
            }
            assert!(slots.iter().all(|s| s.width() >= 44. && s.height() >= 44.), "{window}: {slots:?}");
            // Same place with and without stickers, under the grid, inside the tab.
            assert!((slots[0].top() - empty_slots[0].top()).abs() < 0.5 && (a.height() - b.height()).abs() < 0.5, "{window}: {slots:?} {empty_slots:?}");
            assert!(slots[0].top() >= cells[0].bottom() && slots[0].bottom() <= a.bottom() + 0.5, "{window}: {a:?} {:?} {:?}", cells[0], slots[0]);
        }
    }

    #[test]
    fn an_error_line_takes_its_room_from_the_grid_not_from_the_pack_bar() {
        let mut fine = Panel { packs: Some(Ok(vec![pack("a")])), ..Default::default() };
        let mut failed = Panel { packs: Some(Ok(vec![pack("a")])), error: Some("Video too long"), ..Default::default() };
        let ((a, _, slots), (b, _, failed_slots)) = (layout(390., &mut fine), layout(390., &mut failed));
        assert!((a.height() - b.height()).abs() < 0.5 && (slots[0].top() - failed_slots[0].top()).abs() < 0.5, "{a:?} {b:?}");
    }

    #[test]
    fn a_sticker_already_in_a_pack_is_known_by_its_mxc() {
        let mut mine = pack("!a:t.invalid/x");
        mine.stickers = vec![sticker(1)];
        let url = mine.stickers[0].url.clone();
        assert!(in_packs(&Some(Ok(vec![mine.clone()])), &url));
        assert!(!in_packs(&Some(Ok(vec![mine])), "mxc://t/other"));
        assert!(!in_packs(&None, &url) && !in_packs(&Some(Err(())), &url), "nothing known yet: offered");
    }

    #[test]
    fn recent_first_then_the_rest_of_the_packs_each_url_once() {
        let run = |recent: &[usize], all: &[usize]| {
            let (recent, all): (Vec<_>, Vec<_>) = (recent.iter().map(|&n| sticker(n)).collect(), all.iter().map(|&n| sticker(n)).collect());
            recent_first(&recent, &all, |s| &s.url).iter().map(|s| s.url.clone()).collect::<Vec<_>>()
        };
        let urls = |n: &[usize]| n.iter().map(|&n| sticker(n).url).collect::<Vec<_>>();
        assert_eq!(run(&[], &[1, 2, 3]), urls(&[1, 2, 3]), "no recent");
        assert_eq!(run(&[3, 1], &[1, 2, 3]), urls(&[3, 1, 2]), "order of use, then pack order");
        assert_eq!(run(&[9, 2], &[1, 2]), urls(&[9, 2, 1]), "a recent one outside the packs stays in front");
        assert_eq!(run(&[2, 2], &[1, 2, 1, 3]), urls(&[2, 1, 3]), "duplicates");
        assert_eq!(run(&[2, 1], &[]), urls(&[2, 1]), "no packs");
        assert!(run(&[], &[]).is_empty());
    }

    #[test]
    fn recent_keeps_thirty_newest_first_and_favourites_toggle() {
        let dir = std::env::temp_dir().join(format!("gnobbi-stickers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("stickers.json");
        let mut local = Local::load(file.clone());
        for n in 0..40 {
            local.used(&sticker(n), false);
        }
        local.used(&sticker(35), false);
        assert_eq!((local.recent.len(), local.recent[0].shortcode.as_str(), local.recent[1].shortcode.as_str()), (30, "s35", "s39"));
        local.toggle_favourite(&sticker(1), false);
        local.toggle_favourite(&sticker(2), false);
        local.toggle_favourite(&sticker(1), false);
        let packs = [pack("a"), pack("b"), pack("c")];
        local.shift(&packs, "c", true);
        local.shift(&packs, "a", true); // already first
        let back = Local::load(file);
        assert_eq!((back.recent.len(), back.favourites.len(), back.is_favourite(&sticker(2), false), back.is_favourite(&sticker(1), false)), (30, 1, true, false));
        assert_eq!(back.sorted(&packs).iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["a", "c", "b"]);
        let _ = std::fs::write(dir.join("bad.json"), "{\"recent\": [3, {\"url\": \"https://x\"}], \"order\": 7}");
        assert!(Local::load(dir.join("bad.json")).recent.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recent_and_favourites_are_separate_per_tab_and_old_files_still_load() {
        let dir = std::env::temp_dir().join(format!("gnobbi-stickers-gif-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("old.json");
        let _ = std::fs::write(&old, r#"{"recent": [{"shortcode": "a", "body": "a", "url": "mxc://x/a"}], "order": ["p"]}"#);
        let mut local = Local::load(old);
        assert_eq!((local.recent.len(), local.gif_recent.len(), local.gif_favourites.len()), (1, 0, 0));
        local.used(&sticker(1), true);
        local.toggle_favourite(&sticker(2), true);
        assert_eq!((local.recent.len(), local.gif_recent.len(), local.is_favourite(&sticker(2), true), local.is_favourite(&sticker(2), false)), (1, 1, true, false));
        assert_eq!(first_section(&local, &[pack("a")], true), Section::Recent);
        local.gif_recent.clear();
        assert_eq!(first_section(&local, &[pack("a")], true), Section::Favourites);
        let file = dir.join("new.json");
        let mut local = Local::load(file.clone());
        local.used(&sticker(3), true);
        let back = Local::load(file);
        assert_eq!((back.gif_recent.len(), back.recent.len()), (1, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_gif_tab_shows_only_the_gif_pack_and_the_sticker_tab_the_others() {
        use matrix_engine::stickers::{GIF_KEY, packs_of_kind};
        let packs = vec![pack("!r:x/"), pack(&format!("!g:x/{GIF_KEY}"))];
        assert_eq!(packs_of_kind(packs.clone(), true).len(), 1);
        assert_eq!(packs_of_kind(packs, false)[0].id, "!r:x/");
    }

    #[test]
    fn editor_fill_defaults_on_and_remembers_the_last_choice() {
        let dir = std::env::temp_dir().join(format!("gnobbi-stickers-fill-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("stickers.json");
        let mut panel = Panel::load(file.clone());
        panel.add_rgba(2, 2, vec![0; 16]);
        assert!(panel.editor.as_ref().unwrap().fill);
        panel.local.fill = Some(false);
        panel.local.save();
        let mut panel = Panel::load(file);
        panel.add_rgba(2, 2, vec![0; 16]);
        assert!(!panel.editor.as_ref().unwrap().fill);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `add_picture` works on a thread: wait for it and let the panel take the result.
    fn wait(panel: &mut Panel) {
        let ctx = egui::Context::default();
        while panel.loading.is_some() {
            panel.poll_loading(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn while_a_picture_is_prepared_the_spinner_is_drawn_and_a_second_pick_starts_nothing() {
        let ctx = crate::icons::test_context();
        let t = matrix_desktop::Theme::Classic.tokens();
        let mut panel = Panel::default();
        let (tx, rx) = std::sync::mpsc::channel();
        panel.loading = Some(rx);
        panel.add_picture(b"second");
        tx.send(Loaded::Unusable("x")).unwrap();
        assert!(matches!(panel.loading.as_ref().unwrap().try_recv(), Ok(Loaded::Unusable(_))), "the receiver is still the first one");
        let tex = Avatars::default();
        ctx.run_ui(egui::RawInput::default(), |ui| windows(ui.ctx(), &mut panel, &tex, &t)).textures_delta.clear();
        assert!(ctx.memory(|m| m.area_rect(egui::Id::new(LOADING_ID))).is_some());
        drop(tx);
    }

    #[test]
    fn an_animation_that_cannot_be_decoded_closes_the_editor_with_an_error() {
        let ctx = crate::icons::test_context();
        let t = matrix_desktop::Theme::Classic.tokens();
        let mut panel = Panel::default();
        let a = AnimatedSticker { bytes: b"GIF89a junk".to_vec(), mimetype: "image/gif", width: 8, height: 6, reencoded: false };
        panel.open_editor((8, 6), Vec::new(), Some(a), None);
        ctx.run_ui(egui::RawInput::default(), |ui| editor(ui.ctx(), &mut panel, &t)).textures_delta.clear();
        assert!(panel.editor.is_none() && panel.error.is_some());
    }

    #[test]
    fn animated_file_opens_an_animated_editor_and_a_static_one_does_not() {
        use image::{Delay, Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};
        let mut gif = Vec::new();
        {
            let mut e = GifEncoder::new(&mut gif);
            for c in [10u8, 200] {
                e.encode_frame(Frame::from_parts(RgbaImage::from_pixel(8, 6, Rgba([c, 0, 0, 255])), 0, 0, Delay::from_numer_denom_ms(40, 1))).unwrap();
            }
        }
        let mut panel = Panel::default();
        panel.add_picture(&gif);
        wait(&mut panel);
        let a = panel.editor.as_ref().unwrap().animated.as_ref().unwrap();
        assert_eq!((a.mimetype, a.width, a.height, a.reencoded), ("image/gif", 8, 6, false));
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::new(4, 4).write_to(&mut png, image::ImageFormat::Png).unwrap();
        panel.add_picture(png.get_ref());
        wait(&mut panel);
        assert!(panel.editor.as_ref().unwrap().animated.is_none());
    }

    #[test]
    fn animated_editor_plays_its_preview_and_hides_fill() {
        use image::{Delay, Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};
        let mut gif = Vec::new();
        {
            let mut e = GifEncoder::new(&mut gif);
            for c in [10u8, 200] {
                e.encode_frame(Frame::from_parts(RgbaImage::from_pixel(8, 6, Rgba([c, 0, 0, 255])), 0, 0, Delay::from_numer_denom_ms(40, 1))).unwrap();
            }
        }
        let ctx = crate::icons::test_context();
        let t = matrix_desktop::Theme::Classic.tokens();
        let mut panel = Panel::default();
        panel.add_picture(&gif);
        wait(&mut panel);
        let out = (0..2).map(|_| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| editor(ui.ctx(), &mut panel, &t));
            out.textures_delta.clear();
            out
        }).last().unwrap();
        assert!(panel.editor.as_ref().unwrap().texture.is_some());
        let drawn = |out: &egui::FullOutput| format!("{:?}", out.shapes).contains(i18n::t("Fill the square"));
        assert!(!drawn(&out), "fill switch must be hidden for an animation");
        let mut still = Panel::default();
        still.add_picture(&{
            let mut png = std::io::Cursor::new(Vec::new());
            RgbaImage::new(4, 4).write_to(&mut png, image::ImageFormat::Png).unwrap();
            png.into_inner()
        });
        wait(&mut still);
        let out = (0..2).map(|_| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| editor(ui.ctx(), &mut still, &t));
            out.textures_delta.clear();
            out
        }).last().unwrap();
        assert!(drawn(&out), "control: a still picture shows the fill switch");
        // The preview asked for the next frame: the repaint is due within the frame delay, not "never".
        assert!(out.viewport_output.values().any(|v| v.repaint_delay < std::time::Duration::from_secs(1)));
        crate::animation::clear();
    }

    #[test]
    fn shortcode_field_keeps_only_valid_characters() {
        let mut code = "Gatto Felice-2!è".to_owned();
        clean_code(&mut code);
        assert_eq!(code, "gatto_felice_2");
        assert!(matrix_engine::stickers::valid_shortcode(&code));
    }

    fn with_codes(id: &str, codes: &[&str]) -> StickerPack {
        StickerPack { stickers: codes.iter().map(|c| Sticker { shortcode: (*c).into(), ..sticker(0) }).collect(), ..pack(id) }
    }

    fn draw_editor(ctx: &egui::Context, panel: &mut Panel, events: Vec<egui::Event>) -> egui::FullOutput {
        let t = matrix_desktop::Theme::Classic.tokens();
        let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| editor(ui.ctx(), panel, &t));
        out.textures_delta.clear();
        out
    }

    #[test]
    fn the_name_offered_is_the_first_free_sticker_number_even_with_gaps() {
        let codes = |v: &[&str]| v.iter().map(|c| (*c).to_owned()).collect::<Vec<_>>();
        assert_eq!(next_code(&[]), "sticker1");
        assert_eq!(next_code(&codes(&["sticker1", "sticker2"])), "sticker3");
        assert_eq!(next_code(&codes(&["sticker1", "sticker3", "sticker", "s2"])), "sticker2");
        assert_eq!(next_code(&codes(&["sticker2"])), "sticker1");
        assert!(matrix_engine::stickers::valid_shortcode(&next_code(&[])));
    }

    #[test]
    fn the_name_follows_the_pack_until_the_user_types_one() {
        let ctx = crate::icons::test_context();
        let mut panel = Panel::default();
        panel.packs = Some(Ok(vec![with_codes("a", &["sticker1"]), with_codes("b", &[])]));
        panel.add_rgba(8, 8, vec![255; 8 * 8 * 4]);
        draw_editor(&ctx, &mut panel, Vec::new());
        assert_eq!(panel.editor.as_ref().unwrap().code, "sticker2", "opens on the first pack");
        panel.editor.as_mut().unwrap().pack = Some("b".into());
        draw_editor(&ctx, &mut panel, Vec::new());
        assert_eq!(panel.editor.as_ref().unwrap().code, "sticker1", "the other pack, the other first free name");
        // Typed by the user: the pack no longer changes it, and a name the pack holds is refused.
        let e = panel.editor.as_mut().unwrap();
        (e.edited, e.code, e.pack) = (true, "gatto".into(), Some("a".into()));
        draw_editor(&ctx, &mut panel, Vec::new());
        assert_eq!(panel.editor.as_ref().unwrap().code, "gatto");
        panel.editor.as_mut().unwrap().code = "sticker1".into();
        draw_editor(&ctx, &mut panel, Vec::new());
        assert!(!free(&["sticker1".to_owned()], &panel.editor.as_ref().unwrap().code));
    }

    #[test]
    fn the_name_field_opens_focused_with_all_its_text_selected() {
        let ctx = crate::icons::test_context();
        let mut panel = Panel::default();
        panel.packs = Some(Ok(vec![with_codes("a", &["sticker1"])]));
        panel.add_rgba(8, 8, vec![255; 8 * 8 * 4]);
        for _ in 0..2 {
            draw_editor(&ctx, &mut panel, Vec::new());
        }
        let id = egui::Id::new("sticker-name");
        assert!(ctx.memory(|m| m.has_focus(id)));
        let range = egui::TextEdit::load_state(&ctx, id).and_then(|s| s.cursor.char_range()).expect("a selection");
        assert_eq!((range.sorted_cursors()[0].index.0, range.sorted_cursors()[1].index.0), (0, "sticker2".len()));
    }

    fn press_save(ctx: &egui::Context, panel: &mut Panel) {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(s) if s.galley.text() == label => Some(s.visual_bounding_rect().center()),
                egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        let out = draw_editor(ctx, panel, Vec::new());
        let pos = out.shapes.iter().find_map(|c| find(&c.shape, i18n::t("Save"))).expect("Save button drawn");
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)], Vec::new()] {
            draw_editor(ctx, panel, events);
        }
    }

    /// Cells drawn with the drawer open (two frames, the second one counted).
    fn shown(panel: &mut Panel, ctx: &egui::Context) -> usize {
        frame(ctx, 390., panel, Vec::new());
        frame(ctx, 390., panel, Vec::new()).1.len()
    }

    fn closed(ctx: &egui::Context) {
        for _ in 0..3 { ctx.run_ui(Default::default(), |_| {}).textures_delta.clear(); }
    }

    #[test]
    fn reopening_drops_an_empty_recent_chosen_by_hand_but_keeps_a_full_one() {
        let ctx = crate::icons::test_context();
        let mut panel = Panel { packs: Some(Ok(vec![pack("a")])), section: Some(Section::Recent), ..Default::default() };
        assert_eq!(shown(&mut panel, &ctx), 7, "chosen by hand with nothing recent: stays, everything shown");
        assert_eq!(panel.section, Some(Section::Recent));
        closed(&ctx);
        assert_eq!(shown(&mut panel, &ctx), 7, "reopened: the first pack");
        assert_eq!(panel.section, None, "the empty Recent is dropped");
        panel.local.recent.push(sticker(1));
        panel.section = Some(Section::Recent);
        closed(&ctx);
        assert_eq!(shown(&mut panel, &ctx), 7, "a full Recent is kept, the rest follows");
        assert_eq!(panel.section, Some(Section::Recent));
    }

    #[test]
    fn the_first_own_sticker_shows_its_new_pack_even_with_recent_full() {
        let ctx = crate::icons::test_context();
        let mut panel = Panel { packs: Some(Ok(Vec::new())), ..Default::default() };
        panel.local.recent.push(sticker(1));
        panel.add_rgba(8, 8, vec![255; 8 * 8 * 4]);
        draw_editor(&ctx, &mut panel, Vec::new());
        press_save(&ctx, &mut panel);
        // The drawer may be closed while the pack is uploaded.
        closed(&ctx);
        panel.packs = Some(Ok(vec![pack("new")]));
        assert_eq!(shown(&mut panel, &ctx), 7);
    }

    #[test]
    fn saving_uses_the_name_as_it_is_and_the_offered_one_when_untouched() {
        let ctx = crate::icons::test_context();
        for typed in [None, Some("gatto")] {
            let mut panel = Panel::default();
            panel.packs = Some(Ok(vec![with_codes("a", &["sticker1", "gatto_2"])]));
            panel.add_rgba(8, 8, vec![255; 8 * 8 * 4]);
            draw_editor(&ctx, &mut panel, Vec::new());
            if let Some(name) = typed {
                let e = panel.editor.as_mut().unwrap();
                (e.code, e.edited) = (name.into(), true);
            }
            press_save(&ctx, &mut panel);
            let [PackEdit::Add { pack, shortcode, .. }] = panel.edits.as_slice() else { panic!("expected one Add, got {} edits", panel.edits.len()) };
            assert_eq!((pack.as_deref(), shortcode.as_str()), (Some("a"), typed.unwrap_or("sticker2")));
            assert!(panel.editor.is_none() && panel.busy);
        }
    }

    /// Draws the «Stickers» window with pack `a` open and its share sheet asked; presses the button named `label`.
    fn press_in_share_sheet(label: &str) -> Panel {
        fn find(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(s) if s.galley.text() == label => Some(s.visual_bounding_rect().center()),
                egui::Shape::Vec(v) => v.iter().find_map(|s| find(s, label)),
                _ => None,
            }
        }
        let ctx = crate::icons::test_context();
        let t = matrix_desktop::Theme::Classic.tokens();
        let textures = Avatars::default();
        let mut panel = Panel::default();
        panel.packs = Some(Ok(vec![StickerPack { shared: Some(false), ..pack("a") }]));
        panel.manage = Some(Manage { open: Some("a".into()), share: Some("a".into()), ..Default::default() });
        let mut draw = |panel: &mut Panel, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| manage(ui.ctx(), panel, &textures, &t));
            out.textures_delta.clear();
            out
        };
        draw(&mut panel, Vec::new());
        let out = draw(&mut panel, Vec::new());
        let pos = out.shapes.iter().find_map(|c| find(&c.shape, i18n::t(label))).expect("button drawn");
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for events in [vec![egui::Event::PointerMoved(pos)], vec![button(true)], vec![button(false)], Vec::new()] {
            draw(&mut panel, events);
        }
        panel
    }

    #[test]
    fn cancelling_the_share_sheet_changes_nothing_and_confirming_shares_that_pack() {
        let cancelled = press_in_share_sheet("Cancel");
        assert!(cancelled.edits.is_empty() && cancelled.manage.is_some_and(|m| m.share.is_none()));
        let confirmed = press_in_share_sheet("Share");
        assert_eq!(confirmed.edits, [PackEdit::Share { pack: "a".into(), on: true }]);
    }
}
