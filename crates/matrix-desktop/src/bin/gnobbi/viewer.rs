use eframe::egui;
use matrix_desktop::i18n;
use matrix_domain::EventId;
use matrix_engine::media::{MediaError, MediaFormat, Preview};
use matrix_desktop::video_player::{FullscreenView, PlayerState};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A picture or video of the chat the viewer can step to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub id: EventId,
    pub video: bool,
    pub name: String,
}

/// Height of the strip the macOS window keeps for the traffic lights (the content runs under the transparent titlebar).
pub const TITLEBAR: f32 = 28.;

/// Over the picture: the margin from its edges and between controls, the dark discs (at rest, under pointer or focus, the big play one).
const OVERLAY_INSET: f32 = 8.;
const OVERLAY_ALPHA: u8 = 150;
const OVERLAY_HOT_ALPHA: u8 = 215;
const PLAY_ALPHA: u8 = 140;
const PLAY_DISC: f32 = 56.;
/// What is left to play in the position bar: 3:1 both from the veil under it and from the white played part.
const TRACK_REST: egui::Color32 = egui::Color32::from_gray(118);
/// The rect the picture was last painted in.
fn painted_key() -> egui::Id {
    egui::Id::new("viewer-painted")
}
/// Idle seconds before the controls over the media fade away, and how long the fade lasts.
const IDLE: f64 = 3.;
const FADE: f32 = 0.2;
/// egui's animations are per context: each opened viewer takes its own.
static FADES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// A video control's and a stepping button's square on touch.
const TOUCH_CONTROL: f32 = 44.;
/// Height of the download line left when the controls are put away.
const DOWNLOAD_LINE: f32 = 3.;
/// The volume slider over the speaker.
const VOLUME_HEIGHT: f32 = 128.;

/// The pass in which the pointer was last on a control over the media.
fn over_key() -> egui::Id {
    egui::Id::new("viewer-over-control")
}

/// `rect` is a control over the media: a pointer resting on it keeps them all there.
fn mark(ui: &egui::Ui, rect: egui::Rect) {
    if ui.rect_contains_pointer(rect) {
        let pass = ui.ctx().cumulative_pass_nr();
        ui.ctx().data_mut(|d| d.insert_temp(over_key(), pass));
    }
}

/// A white icon on its dark disc, over the picture or the video.
fn disc_button(ui: &mut egui::Ui, rect: egui::Rect, id: egui::Id, icon: crate::icons::Icon, fill: bool, label: &str) -> egui::Response {
    mark(ui, rect);
    // The disc itself darkens under the pointer: the stock hover fill is a light square that would swallow the white icon.
    let hot = ui.rect_contains_pointer(rect) || ui.memory(|m| m.has_focus(id));
    ui.painter().rect_filled(rect, rect.height() / 2., egui::Color32::from_black_alpha(if hot { OVERLAY_HOT_ALPHA } else { OVERLAY_ALPHA }));
    ui.scope(|ui| {
        ui.visuals_mut().widgets.hovered.weak_bg_fill = egui::Color32::TRANSPARENT;
        crate::icons::button_ink(ui, rect, id, icon, fill, crate::metrics::get().icon, label, Some(egui::Color32::WHITE), true, true, 1.)
    }).inner
}

/// A button of the top row: a white icon on its dark disc, over the media.
fn bar_button(ui: &mut egui::Ui, icon: crate::icons::Icon, label: &str) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(crate::metrics::button()), egui::Sense::hover());
    disc_button(ui, rect, ui.scope_id().with(label), icon, false, label)
}

/// macOS: content under a transparent titlebar, no visible title (the window keeps its title for Mission Control and the Window menu).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn integrated_titlebar(b: egui::ViewportBuilder) -> egui::ViewportBuilder {
    b.with_fullsize_content_view(true).with_titlebar_shown(false).with_title_shown(false)
}

/// The strip over the native titlebar, painted `fill`; the clicks land here, so it hands the drag and the double-click zoom back to the window.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn titlebar_strip(ui: &mut egui::Ui, fill: egui::Color32) {
    egui::Panel::top("titlebar").exact_size(TITLEBAR).resizable(false).show_separator_line(false).frame(egui::Frame::NONE.fill(fill)).show(ui, |ui| {
        titlebar_drag(ui, ui.max_rect());
    });
}

/// `rect` moves the window when dragged and zooms it on a double click, as a titlebar does.
fn titlebar_drag(ui: &mut egui::Ui, rect: egui::Rect) {
    let bar = ui.interact(rect, ui.id().with("drag"), egui::Sense::click_and_drag());
    if bar.double_clicked() {
        let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
    } else if bar.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

/// The error line of a failed item, centred, with its button (`action`: the label); true when pressed.
fn failure(ui: &mut egui::Ui, action: Option<&str>) -> bool {
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 0)).show(ui, |ui| {
        let ink = ui.visuals().text_color();
        crate::loading::action_line(ui, i18n::t("Cannot open the content"), action, ink)
    }).inner
}

/// The window area the viewer may cover: all of it, minus the macOS titlebar strip.
fn frame(window: egui::Rect, titlebar: bool) -> egui::Rect {
    egui::Rect::from_min_max(window.min + egui::vec2(0., if titlebar { TITLEBAR } else { 0. }), window.max)
}

/// Close (top right corner) and download (bottom right corner) over the picture, on a translucent dark disc; returns (close, save) clicks.
fn overlay(ui: &mut egui::Ui, frame: egui::Rect, download: bool) -> (bool, bool) {
    let side = crate::metrics::button();
    let corner = |p: egui::Pos2, inward: egui::Vec2| egui::Rect::from_center_size(p + inward * (OVERLAY_INSET + side / 2.), egui::Vec2::splat(side));
    let one = |ui: &mut egui::Ui, rect: egui::Rect, icon, label: &str| disc_button(ui, rect, ui.id().with(label), icon, false, label).on_hover_text(label).clicked();
    let close = one(ui, corner(frame.right_top(), egui::vec2(-1., 1.)), crate::icons::Icon::X, i18n::t("Close"));
    (close, download && one(ui, corner(frame.right_bottom(), egui::vec2(-1., -1.)), crate::icons::Icon::DownloadSimple, i18n::t("Save as")))
}

/// The download line, under the picture or along the bottom of `bounds` when the picture reaches it.
fn download_line(ui: &mut egui::Ui, bounds: egui::Rect, picture: egui::Rect, done: f32) {
    let inner = bounds.shrink(OVERLAY_INSET);
    let across = picture.x_range().intersection(inner.x_range());
    let top = (picture.bottom() + OVERLAY_INSET / 2.).min(inner.bottom() - DOWNLOAD_LINE);
    let rect = egui::Rect::from_x_y_ranges(across, top..=top + DOWNLOAD_LINE);
    // The position bar's inks, on its veil: it must read over any picture and on either theme.
    ui.painter().rect_filled(rect.expand(2.), 4., egui::Color32::from_black_alpha(OVERLAY_HOT_ALPHA));
    ui.scope(|ui| {
        ui.visuals_mut().extreme_bg_color = TRACK_REST;
        ui.put(rect, egui::ProgressBar::new(done).fill(egui::Color32::WHITE).desired_width(rect.width()).desired_height(DOWNLOAD_LINE));
    });
}

/// A phone offers the system share sheet instead of «Save as» (the test hook stands in for it on desktop).
fn shares() -> bool {
    cfg!(any(target_os = "ios", target_os = "android")) || (cfg!(test) && crate::mobile::touch())
}

pub enum Action {
    None,
    Close,
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    SaveAs(String),
    Open,
    /// The picture failed for good: ask for it again.
    Retry,
    Go(Item),
    /// The message this item came from.
    Origin,
}

/// Around the text of the debug label.
const TAG_PAD: egui::Vec2 = egui::vec2(8., 4.);

/// The text of the debug label: what the bytes are, wrapped within `width`.
fn format_text(painter: &egui::Painter, width: f32, format: &MediaFormat) -> std::sync::Arc<egui::Galley> {
    let mut lines = vec![format.mime.unwrap_or("application/octet-stream").to_owned()];
    let codecs: Vec<&str> = [&format.video, &format.audio].into_iter().flatten().map(String::as_str).collect();
    if !codecs.is_empty() { lines.push(codecs.join(" · ")); }
    let pixels = format.size.map(|(w, h)| format!("{w}×{h}"));
    let weight = (format.bytes > 0).then(|| matrix_engine::history::human_size(format.bytes));
    let facts: Vec<String> = [pixels, weight].into_iter().flatten().collect();
    if !facts.is_empty() { lines.push(facts.join(" · ")); }
    let font = egui::TextStyle::Small.resolve(&painter.ctx().global_style());
    painter.layout(lines.join("\n"), font, egui::Color32::WHITE, width - 2. * (OVERLAY_INSET + TAG_PAD.x))
}

fn fit(image: egui::Vec2, available: egui::Vec2) -> egui::Vec2 {
    image * (available.x / image.x).min(available.y / image.y)
}

/// The smallest size of `image`, same proportions, that leaves nothing of `available` bare: what sticks out is cropped.
fn cover(image: egui::Vec2, available: egui::Vec2) -> egui::Vec2 {
    image * (available.x / image.x).max(available.y / image.y)
}

/// Farthest a finger or pointer travels before a drag counts as a swipe, in points.
const SWIPE: f32 = 60.;
const SWIPE_CLOSE: f32 = 90.;
/// A quick flick steps from this far, if it is at least this fast (points, points per second).
const FLICK: f32 = 20.;
const FLICK_SPEED: f32 = 300.;
const MAX_ZOOM: f32 = 8.;
/// An original that did not come is asked again twice, after these waits; the swipe is never held up meanwhile.
const RETRY_AFTER: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];

#[derive(Debug, PartialEq, Eq)]
enum Swipe { None, Next, Previous, Close }

/// A sideways scroll (two fingers on a trackpad, a tilted wheel) stops being one gesture after this long with nothing.
const SIDE_GAP: f64 = 0.25;

#[derive(Clone, Copy, Default)]
struct SideScroll { sum: f32, at: f64, stepped: bool }

impl SideScroll {
    /// One step per gesture, its momentum included: `dx` > 0 goes to the previous item, like a drag to the right.
    fn add(&mut self, dx: f32, now: f64) -> Swipe {
        if now - self.at > SIDE_GAP || self.sum * dx < 0. { *self = Self::default(); }
        (self.sum, self.at) = (self.sum + dx, now);
        if self.stepped || self.sum.abs() < SWIPE { return Swipe::None; }
        self.stepped = true;
        if self.sum < 0. { Swipe::Next } else { Swipe::Previous }
    }
}

/// Sideways direction of the steps: right-to-left mirrors drags and scrolls like the arrows and keys.
fn ahead() -> f32 {
    if crate::dir::rtl() { -1. } else { 1. }
}

/// What a finished drag of `d` (moving at `vx` pt/s when let go) means at normal size: sideways steps to the next or previous
/// picture (left = next), far enough or a quick flick in that direction (touch only); a long vertical one closes (touch only: a mouse drag
/// is not a gesture to dismiss with).
fn swipe(d: egui::Vec2, vx: f32, touch: bool) -> Swipe {
    let flick = touch && d.x.abs() >= FLICK && vx.abs() >= FLICK_SPEED && vx * d.x > 0.;
    if (d.x.abs() >= SWIPE || flick) && d.x.abs() > d.y.abs() {
        if d.x < 0. { Swipe::Next } else { Swipe::Previous }
    } else if touch && d.y.abs() >= SWIPE_CLOSE && d.y.abs() > d.x.abs() {
        Swipe::Close
    } else {
        Swipe::None
    }
}

/// The neighbours of `id` in `items`: (previous, next).
fn around<'a>(items: &'a [Item], id: &EventId) -> (Option<&'a Item>, Option<&'a Item>) {
    match items.iter().position(|i| &i.id == id) {
        Some(at) => (at.checked_sub(1).map(|p| &items[p]), items.get(at + 1)),
        None => (None, None),
    }
}

/// The video autoplay goes to from `items[at]` (newest first).
pub fn following(items: &[Item], at: usize, newer: bool) -> Option<&Item> {
    if newer { items[..at].iter().rev().find(|i| i.video) } else { items[at + 1..].iter().find(|i| i.video) }
}

/// The app's player for the video of the viewer, as the session reports it before each `show`: its latest picture and where it stands.
type Playing = (Option<egui::TextureHandle>, matrix_desktop::video_player::FullscreenView);

/// What the controls over a playing video ask of it; the session carries them out after `show`.
#[derive(Debug, PartialEq)]
pub enum Control {
    TogglePlay,
    ToggleMute,
    /// The desktop slider over the speaker: percent, 0 mutes.
    Volume(u8),
    Seek(f32),
    /// iOS: the Fullscreen icon hands the same player to AVKit.
    NativeFullscreen,
    /// The Autoplay switch was flipped.
    Autoplay(bool),
    /// The fit/fill button: `true` = cover the screen.
    Fill(bool),
}

/// The window in full screen; dropping it puts the window back as it was.
#[cfg(any(target_os = "macos", feature = "calls"))]
pub(crate) struct FullscreenRestore(egui::Context, bool);

#[cfg(any(target_os = "macos", feature = "calls"))]
impl FullscreenRestore {
    pub(crate) fn enter(ctx: &egui::Context) -> Self {
        let prior = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        Self(ctx.clone(), prior)
    }
}

#[cfg(any(target_os = "macos", feature = "calls"))]
impl Drop for FullscreenRestore {
    fn drop(&mut self) {
        self.0.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.1));
    }
}

pub struct Viewer {
    pub id: EventId,
    video: bool,
    /// Opened from a separate window's media view: drawn there, without the jump to the message (a window has none).
    /// The separate window that owns it: drawn there, not in the main one.
    pub window: Option<matrix_domain::RoomScope>,
    /// A profile picture: not an event's media, so nothing to save or open.
    avatar: bool,
    pub name: String,
    original: Option<egui::TextureHandle>,
    /// The frames of a moving original.
    anim: Option<crate::animation::Owned>,
    pub failed: bool,
    /// Automatic reads of the original already started again, and when the next one is due.
    tries: u8,
    retry_at: Option<Instant>,
    pub opening: bool,
    player: Option<std::sync::mpsc::Receiver<bool>>,
    /// The video playing inside the viewer (Apple, from memory); `None` elsewhere.
    playing: Option<Playing>,
    /// The playing video has no sound: no speaker button.
    pub no_sound: bool,
    /// The video's pictures cannot be shown here, its sound plays. Set by the session.
    pub blind: bool,
    controls: Vec<Control>,
    /// The Autoplay switch and whether it is on; `None` where there is none. Set by the session before `show`.
    autoplay: Option<bool>,
    /// Autoplay goes towards the newer videos. Set by the session with `autoplay`.
    pub autoplay_newer: bool,
    side: SideScroll,
    /// Videos cover the screen, cropped, instead of fitting inside it. Set by the session before `show`.
    fill: bool,
    fullscreen: bool,
    #[cfg(test)]
    apple_controls: bool,
    #[cfg(test)]
    mac_titlebar: bool,
    #[cfg(target_os = "macos")]
    fullscreen_restore: Option<FullscreenRestore>,
    /// The file being fetched goes to the share sheet (the Share icon) instead of being played.
    share: bool,
    /// 1 = the picture fits the screen.
    zoom: f32,
    /// Where the zoomed picture's centre sits, from the middle of the screen.
    pan: egui::Vec2,
    /// How far the current drag has moved the picture at normal size.
    drag: egui::Vec2,
    /// The press has had two fingers or a zoomed photo: it pans or zooms, it never steps or closes.
    pinched: bool,
    /// Debug mode: `Some` shows the format label, with what the bytes said once they are here; `None` = debug off.
    debug: Option<Option<MediaFormat>>,
    /// The controls are put away: idle for `IDLE`, or a tap on a phone (kept while stepping).
    bare: bool,
    /// The controls' animation; `None` until the first frame, which is where they fade in from.
    fade: Option<egui::Id>,
    /// When the idle count started.
    active_at: Option<f64>,
    /// Last frame: something kept the controls; the video was paused, finished or broken.
    held: bool,
    stopped: bool,
}

impl Viewer {
    pub fn new(id: EventId, video: bool, name: String) -> Self {
        Self { id, video, window: None, avatar: false, name, original: None, anim: None, failed: false, tries: 0, retry_at: None, opening: false, player: None, playing: None, no_sound: false, blind: false, debug: None, controls: Vec::new(), autoplay: None, autoplay_newer: false, side: SideScroll::default(), fill: false, fullscreen: false, #[cfg(test)] apple_controls: cfg!(any(target_os = "ios", target_os = "macos")), #[cfg(test)] mac_titlebar: cfg!(target_os = "macos"), #[cfg(target_os = "macos")] fullscreen_restore: None, share: false, zoom: 1., pan: egui::Vec2::ZERO, drag: egui::Vec2::ZERO, pinched: false, bare: false, fade: None, active_at: None, held: false, stopped: false }
    }

    /// A profile picture, shown at once from the texture the card already has.
    pub fn for_avatar(name: String, shown: egui::TextureHandle) -> Self {
        Self { avatar: true, original: Some(shown), ..Self::new(EventId::new("avatar"), false, name) }
    }

    /// Shows another picture of the chat from the start: normal size, its own original on the way.
    pub fn go(&mut self, to: &Item) {
        *self = Self { window: self.window.take(), bare: self.bare, fade: self.fade, active_at: self.active_at, side: self.side, ..Self::new(to.id.clone(), to.video, to.name.clone()) };
    }

    /// The viewer is on one of the first pictures of what the chat has loaded: older ones may be asked for (a picture not in the list, e.g. opened from a thread, never asks).
    pub fn near_start(&self, items: &[Item]) -> bool {
        !self.avatar && items.iter().position(|i| i.id == self.id).is_some_and(|at| at < 3)
    }

    /// The picture as uploaded, when it arrives.
    pub fn set_avatar(&mut self, ctx: &egui::Context, (w, h, rgba): (u32, u32, Vec<u8>)) {
        self.original = Some(ctx.load_texture("avatar-original", egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba), Default::default()));
    }

    pub fn set_original(&mut self, ctx: &egui::Context, result: Result<Preview, MediaError>) {
        matrix_domain::vtrace!("viewer set_original id={} ok={} err={:?} tries={}", self.id.as_str(), result.is_ok(), result.as_ref().err(), self.tries);
        match result {
            Ok(p) => {
                // With «reduce motion» the sharp still stays.
                let anim = p.anim.filter(|_| !crate::mobile::reduce_motion());
                let (width, height, rgba) = anim.as_ref().map_or((p.width, p.height, &p.rgba), |a| (a.width, a.height, &a.rgba[0]));
                let image = egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], rgba);
                self.original = Some(ctx.load_texture(format!("original-{}", self.id.as_str()), image, Default::default()));
                self.anim = anim.map(crate::animation::Owned::new);
            }
            // A read that failed in passing is asked again (twice); the picture shows its thumbnail or a loading tile until then.
            Err(e) => match RETRY_AFTER.get(usize::from(self.tries)).filter(|_| matches!(e, MediaError::Failed | MediaError::Deadline)) {
                Some(wait) => { self.tries += 1; self.retry_at = Some(Instant::now() + *wait); }
                None => { self.failed = true; self.retry_at = None; }
            },
        }
    }

    /// «Retry» after the automatic ones gave up: a fresh visit.
    pub fn again(&mut self) { self.failed = false; self.tries = 0; self.retry_at = None; }

    /// True once when the wait before the next automatic read of the original is over: the session asks for it again.
    pub fn retry_due(&mut self, now: Instant) -> bool {
        let due = self.retry_at.is_some_and(|at| at <= now) && self.retry_at.take().is_some();
        if due { matrix_domain::vtrace!("viewer retry_due id={} tries={}", self.id.as_str(), self.tries); }
        due
    }

    /// How long until the next automatic read is due, if one waits.
    pub fn retry_wait(&self, now: Instant) -> Option<Duration> {
        self.retry_at.map(|at| at.saturating_duration_since(now))
    }

    /// Test hook: the full-resolution picture is in memory.
    #[cfg(test)]
    pub(crate) fn shows_original(&self) -> bool { self.original.is_some() }

    /// A picture whose original has not come yet.
    pub fn waits_original(&self) -> bool { !self.video && self.original.is_none() }

    /// A picture of the chat (not a profile picture): its thumbnail can be asked for.
    pub fn is_event(&self) -> bool {
        !self.avatar
    }

    /// The downloaded file goes to the system: its viewer, or the share sheet when the Share icon asked.
    /// (Where the app plays a video itself, it plays it from memory and never gets here unless the system could not decode it.)
    pub fn open_file(&mut self, path: PathBuf) {
        let name = crate::pick::safe_name(&self.name);
        // Only the Share icon shares; a tap on a video plays it (iOS QuickLook, Android viewer), never the share sheet.
        self.player = Some(if self.share { open_external(path, &name) } else { open_document(path, &name) });
    }

    /// The app's player for this video (picture and state), or `None`; set by the session before `show`.
    pub fn set_video(&mut self, playing: Option<Playing>) {
        if playing.as_ref().is_none_or(|(_, view)| view.state == PlayerState::Error) {
            self.fullscreen = false;
            #[cfg(target_os = "macos")]
            { self.fullscreen_restore = None; }
        }
        self.playing = playing;
    }

    /// Set by the session before `show`.
    pub fn set_debug(&mut self, debug: Option<Option<MediaFormat>>) {
        self.debug = debug;
    }

    pub fn set_autoplay(&mut self, autoplay: Option<bool>) {
        self.autoplay = autoplay;
    }

    pub fn set_fill(&mut self, fill: bool) {
        self.fill = fill;
    }

    #[cfg(test)]
    pub fn put_controls_away(&mut self) { self.bare = true; }

    #[cfg(test)]
    pub fn controls_away(&self) -> bool { self.bare }

    /// The Fullscreen icon: AVKit on iOS (`native`), else the viewer's own fullscreen.
    fn fullscreen_pressed(&mut self, native: bool) {
        if native { self.controls.push(Control::NativeFullscreen); } else { self.fullscreen = !self.fullscreen; }
    }

    /// What the controls asked since the last call.
    pub fn take_controls(&mut self) -> Vec<Control> {
        std::mem::take(&mut self.controls)
    }

    /// The app's player works on this video (or is about to).
    fn plays(&self) -> bool {
        self.playing.as_ref().is_some_and(|(_, view)| view.state != PlayerState::Error)
    }

    fn apple_controls(&self) -> bool {
        #[cfg(test)]
        { self.apple_controls }
        #[cfg(not(test))]
        { cfg!(any(target_os = "ios", target_os = "macos")) }
    }

    /// The app's content runs under the transparent macOS titlebar (not in fullscreen).
    fn titlebar(&self) -> bool {
        #[cfg(test)]
        { self.mac_titlebar && !self.fullscreen }
        #[cfg(not(test))]
        { cfg!(target_os = "macos") && !self.fullscreen }
    }

    /// The paused video shows Play; without an in-app player the same disc offers the system fallback.
    /// True when the picture was tapped on the disc: that tap is taken.
    fn play_disc(&mut self, ui: &mut egui::Ui, area: egui::Rect, resp: &egui::Response, action: &mut Action) -> bool {
        if !self.video || self.opening || self.failed { return false; }
        let paused = self.apple_controls() && self.playing.as_ref().is_some_and(|(_, view)| view.state == PlayerState::Paused);
        if self.plays() && !paused { return false; }
        let disc = egui::Rect::from_center_size(area.center(), egui::Vec2::splat(crate::mobile::target(PLAY_DISC)));
        ui.painter().circle_filled(disc.center(), disc.width() / 2., egui::Color32::from_black_alpha(PLAY_ALPHA));
        let clicked = if paused {
            crate::icons::paint(ui.painter(), disc.center(), crate::icons::Icon::Play, true, 20., egui::Color32::WHITE);
            false
        } else {
            crate::icons::button_ink(ui, disc, ui.id().with("viewer-play"), crate::icons::Icon::Play, true, 20., i18n::t("Play"), Some(egui::Color32::WHITE), true, true, 1.).clicked()
        };
        let tapped = resp.clicked() && resp.interact_pointer_pos().is_some_and(|p| disc.contains(p));
        if !paused && (clicked || tapped) {
            self.opening = true;
            self.share = false;
            *action = Action::Open;
        }
        tapped
    }

    /// Play/pause, the position bar, fit/fill and mute along the bottom of the picture; a tap on the picture itself pauses and resumes too
    /// (not on a phone, where that tap hides the controls).
    fn controls(&mut self, ui: &mut egui::Ui, area: egui::Rect, resp: &egui::Response, by_download: bool, full: bool) {
        let Some((_, view)) = self.playing.as_ref().filter(|(_, v)| matches!(v.state, PlayerState::Playing | PlayerState::Paused)) else { return };
        let view = *view;
        let side = crate::mobile::target(TOUCH_CONTROL);
        // Room for the desktop download disc only when the row is on its line.
        let right = area.right() - OVERLAY_INSET - if by_download { crate::metrics::button() + 2. * OVERLAY_INSET } else { 0. };
        let button = egui::Rect::from_min_size(egui::pos2(area.left() + OVERLAY_INSET, area.bottom() - OVERLAY_INSET - side), egui::Vec2::splat(side));
        let expand = egui::Rect::from_min_size(egui::pos2(right - side, button.top()), egui::Vec2::splat(side));
        let mute_right = if self.apple_controls() { expand.left() - OVERLAY_INSET } else { right };
        let mute = egui::Rect::from_min_size(egui::pos2((mute_right - side).max(button.right() + 56. + side + OVERLAY_INSET), button.top()), egui::Vec2::splat(side));
        // Without sound there is no speaker: the fit button takes its place.
        let fill = if self.no_sound { mute } else { mute.translate(egui::vec2(-side - OVERLAY_INSET, 0.)) };
        let bar = egui::Rect::from_min_max(egui::pos2(button.right() + OVERLAY_INSET, button.center().y - side / 2.), egui::pos2((fill.left() - OVERLAY_INSET).max(button.right() + 48.), button.center().y + side / 2.));
        mark(ui, bar);
        let bar_resp = ui.interact(bar, ui.id().with("video-bar"), egui::Sense::click_and_drag());
        if let Some(at) = bar_resp.interact_pointer_pos().filter(|_| bar_resp.is_pointer_button_down_on() || bar_resp.clicked()) {
            self.controls.push(Control::Seek(seek_to(at.x, bar.x_range(), f64::from(view.duration)) as f32));
        }
        let playing = view.state == PlayerState::Playing;
        let (icon, label) = if playing { (crate::icons::Icon::Pause, i18n::t("Pause")) } else { (crate::icons::Icon::Play, i18n::t("Play")) };
        let pressed = disc_button(ui, button, ui.id().with("video-toggle"), icon, true, label).clicked();
        let track = egui::Rect::from_center_size(bar.center(), egui::vec2(bar.width(), 6.));
        // The darker veil: over a white frame the discs' one is too light for two 3:1 steps (veil, left to play, played).
        ui.painter().rect_filled(track.expand(6.), 9., egui::Color32::from_black_alpha(OVERLAY_HOT_ALPHA));
        ui.painter().rect_filled(track, 3., TRACK_REST);
        let done = view.duration.max(f32::EPSILON);
        let filled = egui::Rect::from_min_max(track.min, egui::pos2(track.left() + track.width() * (view.position / done).clamp(0., 1.), track.bottom()));
        ui.painter().rect_filled(filled, 3., egui::Color32::WHITE);
        if fill_button(ui, fill, self.fill) {
            self.controls.push(Control::Fill(!self.fill));
        }
        let mut slider = egui::Rect::NOTHING;
        if !self.no_sound {
            let (clicked, speaker) = mute_button(ui, mute, view.muted);
            if clicked {
                self.controls.push(Control::ToggleMute);
            }
            // A phone has its volume keys.
            if !crate::mobile::touch() {
                slider = volume_popup(ui, &speaker, view, &mut self.controls);
            }
        }
        if self.apple_controls() && fullscreen_button(ui, expand, ui.id().with("video-fullscreen"), self.fullscreen) {
            self.fullscreen_pressed(cfg!(target_os = "ios"));
            #[cfg(target_os = "macos")]
            {
                self.fullscreen_restore = self.fullscreen.then(|| FullscreenRestore::enter(ui.ctx()));
            }
        }
        if pressed || (!full && resp.clicked() && !bar_resp.hovered() && resp.interact_pointer_pos().is_some_and(|p| !button.contains(p) && !bar.contains(p) && !fill.contains(p) && !mute.contains(p) && !slider.contains(p) && (!self.apple_controls() || !expand.contains(p)))) {
            self.controls.push(Control::TogglePlay);
        }
    }

    /// `items`: the pictures and videos of the chat in order, to step through; `transfer`: how far the download of the item on screen has got.
    pub fn show(&mut self, ctx: &egui::Context, thumbnail: Option<&egui::TextureHandle>, items: &[Item], transfer: Option<(u64, Option<u64>)>) -> Action {
        if let Some(rx) = &self.player && let Ok(ok) = rx.try_recv() {
            self.player = None;
            self.opening = false;
            if ok { return Action::Close; }
            self.failed = true;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) { return Action::Close; }
        // Only while something is still awaited: a finished or failed download draws no bar.
        let transfer = transfer.filter(|_| !self.failed && (self.opening || self.waits_original()));
        let (previous, next) = if self.avatar { (None, None) } else { around(items, &self.id) };
        let mut action = Action::None;
        let key = |k| ctx.input(|i| i.key_pressed(k));
        let (back, on) = if crate::dir::rtl() { (egui::Key::ArrowRight, egui::Key::ArrowLeft) } else { (egui::Key::ArrowLeft, egui::Key::ArrowRight) };
        if key(back) && let Some(p) = previous { action = Action::Go(p.clone()); }
        if key(on) && let Some(n) = next { action = Action::Go(n.clone()); }
        // The left-edge back swipe of the chat below does not start under an open viewer: there it steps back.
        crate::mobile::cancel_back_drag(ctx);
        let titlebar = self.titlebar();
        let screen = frame(ctx.content_rect(), titlebar);
        let phone = crate::mobile::touch();
        // Desktop (mouse): close and download float over the picture; a touch screen keeps them in the top row.
        let floating = !crate::mobile::touch();
        // A phone, either way up: the media takes all the room and the controls float over it, inside the safe area.
        let window = ctx.viewport_rect();
        let full = phone && window.width().min(window.height()) <= 600.;
        let fill = ctx.global_style().visuals.panel_fill;
        let saves = !self.avatar;
        let sharing = shares();
        let (moved, used, woke) = ctx.input(|i| {
            let moved = !phone && i.events.iter().any(|e| matches!(e, egui::Event::PointerMoved(_) | egui::Event::MouseWheel { .. }));
            let used = i.pointer.any_down() || i.pointer.any_pressed() || i.pointer.any_released() || i.events.iter().any(|e| matches!(e, egui::Event::Key { .. }));
            // Desktop: any key. Some arrive only as the text they type or as a clipboard command.
            let typed = !phone && i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. } | egui::Event::Text(_) | egui::Event::Copy | egui::Event::Cut | egui::Event::Paste(_)));
            (moved, used, typed || i.key_pressed(egui::Key::Tab))
        });
        // A video that stops (paused, finished, broken) shows them again; an end that autoplay is about to leave does not.
        let leaving = self.autoplay == Some(true) && items.iter().position(|i| i.id == self.id).is_some_and(|at| following(items, at, self.autoplay_newer).is_some());
        let stopped = self.failed || self.playing.as_ref().is_some_and(|(_, v)| v.state == PlayerState::Error || (v.state == PlayerState::Paused && !leaving));
        // On a phone a tap decides for itself, below.
        if moved || woke || (stopped && !self.stopped) { self.bare = false; }
        self.stopped = stopped;
        egui::Area::new(egui::Id::new("viewer-full")).fade_in(!crate::mobile::reduce_motion()).order(egui::Order::Foreground).fixed_pos(window.min).constrain(false)
            .show(ctx, |ui| {
                // An Area clips to the safe area: the media and the backdrop go beyond it, to the window's edges.
                ui.set_clip_rect(window);
                ui.painter().rect_filled(window, 0., fill);
                egui::Frame::NONE.show(ui, |ui| {
                ui.set_min_size(window.size());
                ui.set_max_size(window.size());
                // With no bytes read there is no format to say.
                let tag = self.debug.as_ref().and_then(Option::as_ref).map(|f| format_text(ui.painter(), screen.width(), f));
                let tag_box = tag.as_ref().map(|g| (screen, g.size() + 2. * TAG_PAD));
                let mut tag_at = None;
                // No bar takes room from the media: they all float over it.
                let area = window;
                // Where the media is fitted, always centred on the window: a phone gives it all of it upright and keeps off the notch
                // sides sideways; a tablet keeps off the safe area, as much on one side as on the other.
                let safe = ctx.content_rect();
                let inset = egui::vec2((safe.left() - window.left()).max(window.right() - safe.right()), (safe.top() - window.top()).max(window.bottom() - safe.bottom()));
                let media = window.shrink2(if !full { inset } else if window.width() > window.height() { egui::vec2(inset.x, 0.) } else { egui::Vec2::ZERO });
                let resp = ui.interact(area, ui.id().with("viewer-area"), egui::Sense::click_and_drag());
                // The viewer covers the titlebar strip: it takes the window drag over.
                if titlebar { titlebar_drag(ui, egui::Rect::from_min_size(window.min, egui::vec2(window.width(), TITLEBAR))); }
                let shown = !self.bare || self.failed;
                let still = crate::mobile::reduce_motion();
                let opening = self.fade.is_none() && !still;
                let id = *self.fade.get_or_insert_with(|| egui::Id::new(("viewer-controls", FADES.fetch_add(1, std::sync::atomic::Ordering::Relaxed))));
                let alpha = ui.ctx().animate_bool_with_time(id, shown && !opening, if still { 0. } else { FADE });
                if opening { ui.ctx().request_repaint(); }
                if let (Some(anim), Some(original)) = (&self.anim, &self.original) {
                    anim.step(ui.ctx(), original);
                }
                let playing_frame = self.playing.as_ref().and_then(|(frame, _)| frame.clone());
                let tex = playing_frame.or_else(|| self.original.clone()).or_else(|| thumbnail.cloned());
                let mut on_disc = false;
                if let Some(tex) = &tex {
                    self.picture(ui, (area, media), &resp, tex, phone, (previous, next), &mut action);
                    // The disc sits on the picture the video already has: a poster is a thing to play, not a still.
                    if shown { on_disc = self.play_disc(ui, media, &resp, &mut action); }
                } else if self.failed {
                    self.unopenable(ui, media, &resp, phone, (previous, next), &mut action);
                } else {
                    // Nothing drawn yet (a play disc, or a spinner while it loads): the swipe still steps.
                    self.gesture(ui, area, &resp, egui::Vec2::ZERO, false, phone, (previous, next), &mut action);
                    if self.video && !self.opening {
                        if shown { on_disc = self.play_disc(ui, media, &resp, &mut action); }
                        // Sound with nothing to draw: the line stays, under the disc's place.
                        if self.blind {
                            let at = media.center() + egui::vec2(0., crate::mobile::target(PLAY_DISC));
                            ui.put(egui::Rect::from_center_size(at, egui::vec2(media.width(), PLAY_DISC)), egui::Label::new(i18n::t("Video not supported")).selectable(false));
                        }
                    } else {
                        ui.put(egui::Rect::from_center_size(media.center(), egui::Vec2::splat(24.)), egui::Spinner::new());
                    }
                }
                // A picture behind its thumbnail with the controls away and no size to draw a line from: only the spinner can say it is coming.
                let sizeless = self.bare && tex.is_some() && self.waits_original() && transfer.is_some_and(|(got, total)| crate::media_cards::fraction(got, total).is_none());
                if self.opening || sizeless || self.playing.as_ref().is_some_and(|(_, v)| v.state == PlayerState::Loading) {
                    ui.put(egui::Rect::from_center_size(media.center(), egui::Vec2::splat(24.)), egui::Spinner::new());
                }
                // Tablet and desktop: a tap or click on the bare picture brings them back and does nothing else.
                // (A mouse that moved has already done so before the click.)
                if !full && !shown && resp.clicked() {
                    self.bare = false;
                    ui.ctx().request_repaint();
                }
                // Fading: they are still drawn, fainter. Coming in, they take taps from the first frame.
                let shown_now = shown || alpha > 0.;
                if full {
                    // On a phone the tap is for the controls; on the disc of a paused video it still resumes.
                    if on_disc {
                        if self.playing.as_ref().is_some_and(|(_, v)| v.state == PlayerState::Paused) { self.controls.push(Control::TogglePlay); }
                    } else if resp.clicked() {
                        self.bare = !self.bare;
                        ui.ctx().request_repaint();
                    }
                }
                // With the controls put away the download still shows, as a thin line (their own bar is in `top`, never both).
                if self.bare && let Some(done) = transfer.and_then(|(got, total)| crate::media_cards::fraction(got, total)) {
                    let picture = tex.as_ref().and_then(|_| ui.data(|d| d.get_temp(painted_key()))).unwrap_or(media);
                    download_line(ui, screen, picture, done);
                }
                // Everything drawn from here on fades with the controls.
                ui.multiply_opacity(alpha);
                // After the picture, so that it is painted over it.
                if shown_now {
                    // With a mouse the row is level with the close disc.
                    let inset = if full { 0. } else { OVERLAY_INSET };
                    let mut over = ui.new_child(egui::UiBuilder::new().max_rect(screen.with_min_y(screen.top() + inset)));
                    tag_at = self.top(&mut over, floating, (saves, sharing), transfer, tag_box, &mut action);
                }
                if shown_now {
                // Stepping buttons over the picture's sides (the swipe does the same on a phone).
                let reach = crate::mobile::target(TOUCH_CONTROL);
                for (item, side, icon, label) in [(previous, media.left_center() + egui::vec2(reach / 2. + 4., 0.), crate::icons::Icon::CaretLeft, i18n::t("Previous")), (next, media.right_center() - egui::vec2(reach / 2. + 4., 0.), crate::icons::Icon::CaretRight, i18n::t("Next"))] {
                    if let Some(item) = item {
                        let rect = egui::Rect::from_center_size(crate::dir::flip_pos(media, side), egui::Vec2::splat(reach));
                        mark(ui, rect);
                        let id = ui.id().with(("step", label));
                        if disc_button(ui, rect, id, icon, false, label).clicked() {
                            action = Action::Go(item.clone());
                        }
                    }
                }
                // In the list the row is lifted above the counter's and the download's line.
                let lifted = !self.avatar && items.iter().any(|i| i.id == self.id);
                let controls_area = if lifted {
                    egui::Rect::from_min_max(screen.min, screen.max - egui::vec2(0., crate::metrics::button() + 8.))
                } else { screen };
                self.controls(ui, controls_area, &resp, floating && saves && !lifted, full);
                // Where the counter ends: the switch starts after it.
                let mut counter_right = screen.left();
                if let Some(at) = items.iter().position(|i| i.id == self.id) && !self.avatar {
                    // Bottom left, on the line of the download icon at the bottom right, on the same dark disc.
                    let side = crate::metrics::button();
                    let text = format!("{} / {}", at + 1, items.len());
                    let width = (ui.painter().layout_no_wrap(text.clone(), egui::TextStyle::Body.resolve(ui.style()), egui::Color32::WHITE).size().x + side).max(side);
                    let rect = egui::Rect::from_min_size(screen.left_bottom() + egui::vec2(OVERLAY_INSET, -(OVERLAY_INSET + side)), egui::vec2(width, side));
                    ui.painter().rect_filled(rect, side / 2., egui::Color32::from_black_alpha(OVERLAY_ALPHA));
                    mark(ui, rect);
                    counter_right = rect.right();
                    ui.scope(|ui| {
                        ui.visuals_mut().override_text_color = Some(egui::Color32::WHITE);
                        ui.put(rect, egui::Label::new(text).selectable(false));
                    });
                }
                if let Some(on) = self.autoplay {
                    // Bottom right, on the counter's line; beside the download disc where there is one.
                    let taken = if floating && saves { crate::metrics::button() + OVERLAY_INSET } else { 0. };
                    let corner = screen.right_bottom() - egui::vec2(OVERLAY_INSET + taken, OVERLAY_INSET);
                    if autoplay_switch(ui, corner, corner.x - counter_right - OVERLAY_INSET, on, self.autoplay_newer) {
                        self.controls.push(Control::Autoplay(!on));
                    }
                }
                if floating {
                    let (close, save) = overlay(ui, screen, saves);
                    if close { action = Action::Close; }
                    if save { action = self.save_action(); }
                }
                // The debug label, painted only: it never takes a tap.
                if let Some((text, at)) = tag.zip(tag_at) {
                    ui.painter().rect_filled(at, 8., egui::Color32::from_black_alpha(OVERLAY_HOT_ALPHA));
                    ui.painter().galley(at.min + TAG_PAD, text, egui::Color32::WHITE);
                }
                }
                self.count_idle(ui, resp.layer_id, resp.id, used || moved || woke);
                // Desktop: the pointer resting on the media leaves with the controls.
                if !phone && self.bare && !self.failed && resp.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::None); }
                });
            });
        action
    }

    /// The idle count, at the end of the frame: anything in `keeps` restarts it, `IDLE` seconds without any put the controls away.
    fn count_idle(&mut self, ui: &egui::Ui, layer: egui::LayerId, area: egui::Id, used: bool) {
        let ctx = ui.ctx();
        let pass = ctx.cumulative_pass_nr();
        let playing = self.playing.as_ref().is_some_and(|(_, v)| v.state == PlayerState::Playing);
        // Keyboard focus on a control of the viewer (not on what lies under it).
        let focused = ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id)).filter(|r| r.id != area).is_some_and(|r| r.layer_id == layer);
        let keeps = self.failed || self.opening || (if self.video { !playing } else { self.original.is_none() })
            || self.zoom > 1. || focused
            || (!crate::mobile::touch() && ctx.data(|d| d.get_temp::<u64>(over_key())) == Some(pass))
            || egui::Popup::is_any_open(ctx) || ctx.memory(|m| m.top_modal_layer().is_some());
        let now = ctx.input(|i| i.time);
        // The frame a hold ends starts the count too: it may have lasted long with nothing drawn.
        let restart = std::mem::replace(&mut self.held, keeps) || keeps || used;
        if self.bare { return; }
        let since = self.active_at.filter(|_| !restart).unwrap_or(now);
        self.active_at = Some(since);
        let left = IDLE - (now - since);
        if keeps {
        } else if left > 0. {
            ctx.request_repaint_after(Duration::from_secs_f64(left));
        } else if crate::mobile::screen_reader(ctx, area) {
            self.active_at = Some(now);
            ctx.request_repaint_after(Duration::from_secs_f64(IDLE));
        } else {
            self.bare = true;
            ctx.request_repaint();
        }
    }

    /// The top row, the transfer bar of the item still coming down and the error of a failed picture, all floating on the media.
    /// `tag`: the screen and the size of the debug label; returns where it goes.
    #[allow(clippy::too_many_arguments)]
    fn top(&mut self, ui: &mut egui::Ui, floating: bool, (saves, sharing): (bool, bool), transfer: Option<(u64, Option<u64>)>, tag: Option<(egui::Rect, egui::Vec2)>, action: &mut Action) -> Option<egui::Rect> {
        let row = (!self.fullscreen).then(|| ui.horizontal(|ui| {
            ui.add_space(OVERLAY_INSET);
            if !floating {
                if bar_button(ui, crate::icons::Icon::X, i18n::t("Close")).clicked() { *action = Action::Close; }
                if saves && sharing {
                    // The system share sheet takes the place of «Save as»: the file comes down, then `open_external` shares it.
                    let icon = if cfg!(target_os = "android") { crate::icons::Icon::ShareNetwork } else { crate::icons::Icon::Export };
                    if ui.add_enabled_ui(self.video || self.original.is_some(), |ui| bar_button(ui, icon, i18n::t("Share"))).inner.clicked() && !self.opening {
                        self.opening = true;
                        self.share = true;
                        *action = Action::Open;
                    }
                } else if saves && ui.add(egui::Button::new(i18n::t("Save as")).min_size(egui::Vec2::splat(crate::mobile::target(0.)))).clicked() { *action = self.save_action(); }
            }
            if !self.avatar && self.window.is_none() && bar_button(ui, crate::icons::Icon::ArrowSquareOut, i18n::t("Message")).clicked() { *action = Action::Origin; }
        }).response.rect);
        // The label goes on the buttons' row, top with top, where there is room; the desktop's close disc holds that corner.
        let beside = tag.filter(|_| !floating).zip(row).and_then(|((screen, size), row)| {
            let left = screen.right() - OVERLAY_INSET - size.x;
            (left >= row.right() + OVERLAY_INSET).then(|| egui::Rect::from_min_size(egui::pos2(left, row.top()), size))
        });
        // What follows the row starts under the label too.
        if let Some(at) = beside && ((!self.bare && transfer.is_some()) || (self.failed && self.original.is_none())) {
            ui.add_space((at.bottom() - ui.cursor().top()).max(0.));
        }
        if !self.bare && let Some((got, total)) = transfer {
            ui.add(egui::ProgressBar::new(crate::media_cards::fraction(got, total).unwrap_or(0.)).desired_height(6.).animate(total.is_none()));
        }
        // What failed for good says so over its thumbnail, if it has one: a photo can be asked again, a video can go to another app.
        if self.failed && self.original.is_none() {
            let veil = ui.visuals().panel_fill;
            let button = if self.video { Some(i18n::t("Open with system app")) } else { (!self.avatar).then(|| i18n::t("Retry")) };
            if egui::Frame::NONE.fill(veil).show(ui, |ui| failure(ui, button)).inner {
                if self.video {
                    (self.opening, self.share) = (true, false);
                    *action = Action::Open;
                } else {
                    *action = Action::Retry;
                }
            }
        }
        // No room on the row: under everything up there, and under the close disc's corner.
        beside.or_else(|| tag.map(|(screen, size)| {
            let corner = if floating { screen.top() + OVERLAY_INSET + crate::metrics::button() } else { screen.top() };
            let top = ui.cursor().top().max(corner) + OVERLAY_INSET;
            egui::Rect::from_min_size(egui::pos2(screen.right() - OVERLAY_INSET - size.x, top), size)
        }))
    }

    /// Desktop only: a phone shows the share icon instead of «Save as», so there it is never asked.
    fn save_action(&self) -> Action {
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        { Action::SaveAs(self.name.clone()) }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        Action::None
    }

    /// Where the picture sits from the middle: zoomed it pans; at 1x it follows the finger sideways only on a phone (a vertical drag closes, it does not move the picture).
    fn offset(&self, phone: bool) -> egui::Vec2 {
        if self.zoom > 1. { self.pan } else { egui::vec2(self.drag.x, if phone { 0. } else { self.drag.y }) }
    }

    /// The picture with zoom, pan and the drag that steps or closes.
    #[allow(clippy::too_many_arguments)]
    fn picture(&mut self, ui: &mut egui::Ui, (area, media): (egui::Rect, egui::Rect), resp: &egui::Response, tex: &egui::TextureHandle, phone: bool, neighbours: (Option<&Item>, Option<&Item>), action: &mut Action) {
        // `media`: where it is fitted; zoomed in it may use all of `area`. A filled video covers all of `area`, safe areas included.
        let fill = self.video && self.fill;
        let media = if fill { area } else { media };
        let scale = if fill { cover } else { fit };
        let fitted = scale(tex.size_vec2(), media.size().max(egui::Vec2::splat(1.)));
        let shown = self.gesture(ui, area, resp, fitted, true, phone, neighbours, action);
        let centre = if self.zoom > 1. { area.center() } else { media.center() };
        let rect = egui::Rect::from_center_size(centre + self.offset(phone), shown);
        ui.painter().with_clip_rect(area).image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)), egui::Color32::WHITE);
        if self.drag != egui::Vec2::ZERO { ui.ctx().request_repaint(); }
        // Where it really went (zoom, drag), for the download line.
        ui.data_mut(|d| d.insert_temp(painted_key(), rect));
    }

    /// A neutral tile (the error label sits above, as ever) where the picture would be: it takes the same gestures, so the chat can still be stepped through.
    fn unopenable(&mut self, ui: &mut egui::Ui, area: egui::Rect, resp: &egui::Response, phone: bool, neighbours: (Option<&Item>, Option<&Item>), action: &mut Action) {
        let tile = fit(egui::vec2(4., 3.), area.size().max(egui::Vec2::splat(1.)) * 0.6);
        let shown = self.gesture(ui, area, resp, tile, false, phone, neighbours, action);
        let rect = egui::Rect::from_center_size(area.center() + self.offset(phone), shown);
        let visuals = ui.visuals();
        ui.painter().with_clip_rect(area).rect(rect, 8., visuals.faint_bg_color, visuals.widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);
        if self.drag != egui::Vec2::ZERO { ui.ctx().request_repaint(); }
    }

    /// Pinch/wheel zoom, pan and the drag that steps or closes, for the picture or its placeholder; returns the size drawn.
    #[allow(clippy::too_many_arguments)]
    fn gesture(&mut self, ui: &mut egui::Ui, area: egui::Rect, resp: &egui::Response, fitted: egui::Vec2, zoomable: bool, phone: bool, (previous, next): (Option<&Item>, Option<&Item>), action: &mut Action) -> egui::Vec2 {
        // Pinch, and the wheel over the picture: zoom about the centre.
        let (pinch, wheel) = ui.input(|i| (i.zoom_delta(), if resp.hovered() { i.smooth_scroll_delta.y } else { 0. }));
        // Sideways it steps instead, and does not zoom with what little it moves up or down.
        let (side, now) = ui.input(|i| (i.events.iter().filter_map(|e| match e {
            egui::Event::MouseWheel { unit, delta, modifiers, .. } if delta.x.abs() > delta.y.abs() && !modifiers.command => Some(if *unit == egui::MouseWheelUnit::Point { delta.x } else { delta.x * SWIPE }),
            _ => None,
        }).sum::<f32>(), i.time));
        let step = if side != 0. && resp.hovered() { self.side.add(side * ahead(), now) } else { Swipe::None };
        let wheel = if now - self.side.at <= SIDE_GAP && self.side.sum != 0. { 0. } else { wheel };
        if self.zoom == 1. {
            match step {
                Swipe::Next => if let Some(n) = next { *action = Action::Go(n.clone()); },
                Swipe::Previous => if let Some(p) = previous { *action = Action::Go(p.clone()); },
                _ => {}
            }
        }
        self.zoom = (self.zoom * pinch * (wheel * 0.0025).exp()).clamp(1., MAX_ZOOM);
        if resp.double_clicked() {
            self.zoom = if self.zoom > 1.01 { 1. } else { 2.5 };
        }
        if !zoomable { self.zoom = 1.; }
        self.pinched |= self.zoom > 1. || pinch != 1. || ui.input(|i| i.multi_touch().is_some());
        if self.zoom <= 1.01 {
            self.zoom = 1.;
            self.pan = egui::Vec2::ZERO;
        }
        if resp.dragged() {
            // From the press, not from the frame the drag started: egui leaves out the first few points of travel.
            let from_press = ui.input(|i| Some(i.pointer.latest_pos()? - i.pointer.press_origin()?));
            match from_press.filter(|_| self.zoom == 1. && !self.pinched) {
                Some(d) => self.drag = d,
                None => if self.zoom > 1. { self.pan += resp.drag_delta(); } else if !self.pinched { self.drag += resp.drag_delta(); },
            }
        }
        let shown = fitted * self.zoom;
        // The zoomed picture cannot be dragged off the screen.
        let room = ((shown - area.size()) / 2.).max(egui::Vec2::ZERO);
        self.pan = self.pan.clamp(-room, room);
        if resp.drag_stopped() {
            let moved = std::mem::take(&mut self.drag);
            let vx = ui.input(|i| i.pointer.velocity().x);
            if self.zoom == 1. && !self.pinched {
                match swipe(egui::vec2(moved.x * ahead(), moved.y), vx * ahead(), phone) {
                    Swipe::Next => if let Some(n) = next { *action = Action::Go(n.clone()); },
                    Swipe::Previous => if let Some(p) = previous { *action = Action::Go(p.clone()); },
                    Swipe::Close => *action = Action::Close,
                    Swipe::None => {}
                }
            }
        }
        if !ui.input(|i| i.pointer.any_down()) { self.pinched = false; }
        if self.pinched { self.drag = egui::Vec2::ZERO; }
        shown
    }
}

/// «Autoplay», the arrow of the way it goes and its switch on a dark pill whose bottom right corner is `corner`, at most `room` wide: a long label is cut
/// short, or left out where not even a few letters fit (a screen reader always says it whole). The whole pill is the target.
fn autoplay_switch(ui: &mut egui::Ui, corner: egui::Pos2, room: f32, on: bool, newer: bool) -> bool {
    let (side, label) = (crate::metrics::button(), i18n::t("Autoplay"));
    let (pad, gap, track, arrow) = (12., 8., crate::settings::TOGGLE, 16.);
    let mut job = egui::text::LayoutJob::simple_singleline(label.into(), egui::TextStyle::Body.resolve(ui.style()), egui::Color32::WHITE);
    let text_room = room - (pad + gap + arrow + gap + track.x + pad);
    job.wrap = egui::text::TextWrapping::truncate_at_width(text_room);
    let text = (text_room >= 32.).then(|| ui.painter().layout_job(job));
    let size = egui::vec2(pad + text.as_ref().map_or(0., |t| t.size().x + gap) + arrow + gap + track.x + pad, side);
    let rect = egui::Rect::from_min_size(corner - size, size);
    mark(ui, rect);
    // Text first, then the arrow and the switch; they all trade sides in a right-to-left language.
    let mirrored = |r: egui::Rect| egui::Rect::from_center_size(crate::dir::flip_pos(rect, r.center()), r.size());
    // The newer videos are the «previous» ones: on the left, and on the right where `icons::paint` mirrors the arrow.
    let (icon, way) = if newer { (crate::icons::Icon::ArrowLeft, i18n::t("Autoplay towards newer videos")) } else { (crate::icons::Icon::ArrowRight, i18n::t("Autoplay towards older videos")) };
    let at = mirrored(egui::Rect::from_center_size(egui::pos2(rect.right() - pad - track.x - gap - arrow / 2., rect.center().y), egui::Vec2::splat(arrow)));
    // Under the pill, so that it takes no click: it is only there to be read.
    ui.interact(at, ui.id().with("video-autoplay-way"), egui::Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, way));
    let resp = ui.interact(rect, ui.id().with("video-autoplay"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Switch, true, on, label));
    let hot = resp.hovered() || resp.has_focus();
    let painter = ui.painter();
    painter.rect_filled(rect, side / 2., egui::Color32::from_black_alpha(if hot { OVERLAY_HOT_ALPHA } else { OVERLAY_ALPHA }));
    if resp.has_focus() { painter.rect_stroke(rect, side / 2., egui::Stroke::new(1.5, egui::Color32::WHITE), egui::StrokeKind::Inside); }
    crate::icons::paint(painter, at.center(), icon, false, arrow, egui::Color32::WHITE);
    if let Some(text) = text {
        let at = egui::Rect::from_min_size(egui::pos2(rect.left() + pad, rect.center().y - text.size().y / 2.), text.size());
        painter.galley(mirrored(at).min, text, egui::Color32::WHITE);
    }
    let knobs = mirrored(egui::Rect::from_min_size(egui::pos2(rect.right() - pad - track.x, rect.center().y - track.y / 2.), track));
    crate::settings::paint_toggle(painter, knobs, on, if on { ui.visuals().hyperlink_color } else { TRACK_REST }, egui::Color32::WHITE);
    resp.clicked()
}

pub(crate) fn fullscreen_button(ui: &mut egui::Ui, rect: egui::Rect, id: egui::Id, fullscreen: bool) -> bool {
    let (icon, label) = if fullscreen { (crate::icons::Icon::CornersIn, i18n::t("Exit fullscreen")) } else { (crate::icons::Icon::CornersOut, i18n::t("Fullscreen")) };
    disc_button(ui, rect, id, icon, false, label).clicked()
}

fn fill_button(ui: &mut egui::Ui, rect: egui::Rect, fill: bool) -> bool {
    let (icon, label) = if fill { (crate::icons::Icon::ArrowsInLineHorizontal, i18n::t("Fit screen")) } else { (crate::icons::Icon::ArrowsOutLineHorizontal, i18n::t("Fill screen")) };
    disc_button(ui, rect, ui.id().with("video-fill"), icon, false, label).clicked()
}

fn mute_button(ui: &mut egui::Ui, rect: egui::Rect, muted: bool) -> (bool, egui::Response) {
    let (icon, label) = if muted { (crate::icons::Icon::SpeakerSlash, i18n::t("Unmute")) } else { (crate::icons::Icon::SpeakerHigh, i18n::t("Mute")) };
    let resp = disc_button(ui, rect, egui::Id::new("viewer-speaker"), icon, true, label);
    (resp.clicked(), resp)
}

/// Desktop: the volume slider stands right over the speaker while the pointer or the keyboard focus is on either.
/// Returns where it is, `NOTHING` while it is put away.
fn volume_popup(ui: &mut egui::Ui, speaker: &egui::Response, view: FullscreenView, controls: &mut Vec<Control>) -> egui::Rect {
    let id = egui::Id::new("viewer-volume");
    let from_key = id.with("from");
    // No gap above the speaker: the pointer must be able to travel up.
    let rect = egui::Rect::from_min_max(egui::pos2(speaker.rect.left(), speaker.rect.top() - VOLUME_HEIGHT), speaker.rect.right_top());
    let was = ui.ctx().read_response(id);
    let open = ui.rect_contains_pointer(speaker.rect)
        // `lost_focus`: the pass in which Tab leaves the speaker is the one that must offer the slider to take it.
        || speaker.has_focus() || speaker.lost_focus()
        || was.is_some_and(|r| r.is_pointer_button_down_on() || r.has_focus() || ui.rect_contains_pointer(rect));
    if !open { return egui::Rect::NOTHING; }
    mark(ui, rect);
    let resp = ui.interact(rect, id, egui::Sense::click_and_drag());
    let shown = if view.muted { 0 } else { view.volume };
    let track = egui::Rect::from_center_size(rect.center(), egui::vec2(6., rect.height() - 24.));
    let mut wanted = shown;
    // The level the press started from: a drag to the bottom mutes and leaves that one, not the last step on the way.
    if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed()) {
        ui.ctx().data_mut(|d| d.insert_temp(from_key, view.volume));
    }
    if let Some(at) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on() || resp.clicked()) {
        wanted = (((track.bottom() - at.y) / track.height()).clamp(0., 1.) * 100.).round() as u8;
    }
    if resp.has_focus() {
        // Left and right keep stepping through the chat's media.
        ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
        let (up, down) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown)));
        if up { wanted = shown.saturating_add(5).min(100); }
        if down { wanted = shown.saturating_sub(5); }
    }
    if wanted != shown {
        let from = ui.ctx().data(|d| d.get_temp::<u8>(from_key));
        if wanted == 0 && resp.is_pointer_button_down_on() && let Some(from) = from.filter(|&from| from != view.volume) {
            controls.push(Control::Volume(from));
        }
        controls.push(Control::Volume(wanted));
    }
    resp.widget_info(|| egui::WidgetInfo::slider(true, f64::from(wanted), i18n::t("Volume")));
    let painter = ui.painter();
    painter.rect_filled(rect, rect.width() / 2., egui::Color32::from_black_alpha(OVERLAY_HOT_ALPHA));
    if resp.has_focus() { painter.rect_stroke(rect, rect.width() / 2., egui::Stroke::new(1.5, egui::Color32::WHITE), egui::StrokeKind::Inside); }
    painter.rect_filled(track, 3., TRACK_REST);
    let top = egui::pos2(track.center().x, track.bottom() - track.height() * f32::from(shown) / 100.);
    painter.rect_filled(egui::Rect::from_min_max(egui::pos2(track.left(), top.y), track.max), 3., egui::Color32::WHITE);
    painter.circle_filled(top, 7., egui::Color32::WHITE);
    rect
}

/// Where on the bar (`x` within `span`) a press lands, as seconds of a video `length` long.
fn seek_to(x: f32, span: egui::Rangef, length: f64) -> f64 {
    f64::from(((x - span.min) / (span.max - span.min).max(1.)).clamp(0., 1.)) * length
}

/// Opens `path` with the system's program for it; the answer (did it start) comes on the channel.
/// iOS has no external opener process (and UIKit wants the main thread): the share sheet offers the file to other apps.
/// Android does the same through `Intent.ACTION_SEND`.
pub fn open_external(path: PathBuf, name: &str) -> std::sync::mpsc::Receiver<bool> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let _ = name;
    let (tx, rx) = std::sync::mpsc::channel();
    #[cfg(target_os = "ios")]
    {
        // The sheet gets the file under its original name, in a folder the sheet empties when it closes.
        let staged = crate::pick::stage_share(&crate::pick::share_root(), &path, name).unwrap_or_else(|e| { log::warn!("gnobbi share: staging failed, sharing the source: {e}"); path });
        crate::pick::share(&staged, "video");
        let _ = tx.send(true);
        return rx;
    }
    #[cfg(target_os = "android")]
    {
        let _ = tx.send(crate::pick::share_android(&path, name));
        return rx;
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    std::thread::spawn(move || {
        let program = opener_program(std::env::var("GNOBBI_VIDEO_OPENER").ok());
        let ok = std::process::Command::new(program).arg(path).status().is_ok_and(|s| s.success() || cfg!(windows)); // explorer exits 1 even when it opened the file, only the start counts
        let _ = tx.send(ok);
        matrix_engine::wake::now();
    });
    rx
}

/// Shows a tapped document in the system's viewer (iOS: the preview, Android: `ACTION_VIEW`); the answer is whether it opened.
/// A file no viewer takes is an error, never a share sheet: sharing is only what the user asked for with Share.
/// Desktop: as `open_external`.
pub fn open_document(path: PathBuf, name: &str) -> std::sync::mpsc::Receiver<bool> {
    #[cfg(target_os = "ios")]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let staged = crate::pick::stage_share(&crate::pick::share_root(), &path, name).unwrap_or_else(|e| { log::warn!("gnobbi preview: staging failed, using the source: {e}"); path });
        let _ = tx.send(crate::pick::preview(&staged, "video"));
        return rx;
    }
    #[cfg(target_os = "android")]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = tx.send(crate::pick::view_android(&path, name));
        return rx;
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    open_external(path, name)
}

#[derive(Clone, Copy)]
#[allow(dead_code)] // each platform builds only its own arm; the tests build all three
pub enum Os { Mac, Windows, Linux }

/// The program that opens a file: the `GNOBBI_VIDEO_OPENER` hook when set, else the system opener.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn opener_program(hook: Option<String>) -> String {
    hook.unwrap_or_else(|| if cfg!(target_os = "macos") { "open" } else if cfg!(windows) { "explorer" } else { "xdg-open" }.into())
}

/// The command that shows `path` selected in the file manager. `opener` (the prova hook `GNOBBI_VIDEO_OPENER`) replaces the
/// program and gets the file path alone. Linux: only the fallback (the folder in the default file manager); `reveal` asks D-Bus first.
pub fn reveal_command(os: Os, opener: Option<String>, path: &std::path::Path) -> (String, Vec<std::ffi::OsString>) {
    if let Some(program) = opener { return (program, vec![path.into()]); }
    match os {
        Os::Mac => ("open".into(), vec!["-R".into(), path.into()]),
        Os::Windows => {
            // explorer wants the path quoted after the comma (a comma in the name would split it); `reveal` passes it raw.
            let mut arg = std::ffi::OsString::from("/select,\"");
            arg.push(path);
            arg.push("\"");
            ("explorer".into(), vec![arg])
        }
        Os::Linux => ("xdg-open".into(), vec![path.parent().unwrap_or(path).into()]),
    }
}

/// Linux: `org.freedesktop.FileManager1.ShowItems` selects the file in whichever file manager is running.
#[cfg(target_os = "linux")]
fn show_items(path: &std::path::Path) -> bool {
    let Ok(uri) = url::Url::from_file_path(path) else { return false };
    let call = || -> zbus::Result<()> {
        let conn = zbus::blocking::Connection::session()?;
        let proxy = zbus::blocking::Proxy::new(&conn, "org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1")?;
        proxy.call::<_, _, ()>("ShowItems", &(vec![uri.as_str()], ""))
    };
    call().is_ok()
}

/// Shows the saved `path` in the file manager (desktop); the answer comes on the channel.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn reveal(path: PathBuf) -> std::sync::mpsc::Receiver<bool> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let opener = std::env::var("GNOBBI_VIDEO_OPENER").ok();
        #[cfg(target_os = "linux")]
        if opener.is_none() && show_items(&path) { let _ = tx.send(true); matrix_engine::wake::now(); return; }
        let os = if cfg!(target_os = "macos") { Os::Mac } else if cfg!(windows) { Os::Windows } else { Os::Linux };
        let (program, args) = reveal_command(os, opener, &path);
        let mut cmd = std::process::Command::new(program);
        #[cfg(windows)]
        {
            // The quoting of `reveal_command` is already final; explorer exits 1 even when it opens the window, so only the start counts.
            use std::os::windows::process::CommandExt;
            for a in &args { cmd.raw_arg(a); }
            let _ = tx.send(cmd.status().is_ok());
            matrix_engine::wake::now();
        }
        #[cfg(not(windows))]
        let _ = tx.send(cmd.args(args).status().is_ok_and(|s| s.success()));
        matrix_engine::wake::now();
    });
    rx
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_fullscreen_button_asks_for_the_native_player_on_ios_and_toggles_elsewhere() {
        let mut v = Viewer::new(EventId::new("$v"), true, "v.mp4".into());
        v.fullscreen_pressed(true);
        assert_eq!(v.take_controls(), vec![Control::NativeFullscreen]);
        assert!(!v.fullscreen);
        v.fullscreen_pressed(false);
        assert!(v.take_controls().is_empty());
        assert!(v.fullscreen);
    }

    use super::*;
    use eframe::egui::vec2;

    #[test]
    fn reveal_selects_the_file_on_each_desktop() {
        let file = std::path::Path::new("/home/a/Downloads/relazione.pdf");
        let (p, a) = reveal_command(Os::Mac, None, file);
        assert_eq!((p.as_str(), a), ("open", vec!["-R".into(), file.into()]));
        let (p, a) = reveal_command(Os::Windows, None, std::path::Path::new(r"C:\Users\a b\relazione, finale.pdf"));
        assert_eq!((p.as_str(), a), ("explorer", vec![r#"/select,"C:\Users\a b\relazione, finale.pdf""#.into()]));
        // Linux without D-Bus: the folder, not the file (xdg-open on the file would run it).
        let (p, a) = reveal_command(Os::Linux, None, file);
        assert_eq!((p.as_str(), a), ("xdg-open", vec!["/home/a/Downloads".into()]));
        // The test hook gets the file path alone, on every platform.
        let (p, a) = reveal_command(Os::Linux, Some("hook".into()), file);
        assert_eq!((p.as_str(), a), ("hook", vec![file.into()]));
    }

    #[test]
    fn integrated_titlebar_sets_the_main_window_flags() {
        let b = integrated_titlebar(egui::ViewportBuilder::default().with_title("room"));
        assert_eq!((b.fullsize_content_view, b.titlebar_shown, b.title_shown), (Some(true), Some(false), Some(false)));
        assert_eq!(b.title.as_deref(), Some("room"));
    }

    #[test]
    fn titlebar_strip_is_titlebar_high_and_double_click_zooms() {
        let ctx = crate::icons::test_context();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 300.));
        let at = egui::pos2(200., TITLEBAR / 2.);
        let (mut height, mut zoom) = (0., false);
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let click = |pressed| vec![egui::Event::PointerMoved(at), button(pressed)];
        for events in [click(true), click(false), click(true), click(false)] {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(window), events, ..Default::default() }, |ui| {
                titlebar_strip(ui, egui::Color32::RED);
                height = ui.min_rect().height();
            });
            out.textures_delta.clear();
            zoom |= out.viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::Maximized(true))));
        }
        assert_eq!(height, TITLEBAR);
        assert!(zoom, "double click on the strip must zoom the window");
    }

    /// One frame of `titlebar_strip` in viewport `vp` (maximized or not) with `events`: the viewport commands it sent, its height and the colours it painted.
    fn strip_frame(ctx: &egui::Context, vp: egui::ViewportId, maximized: bool, fill: egui::Color32, events: Vec<egui::Event>) -> (Vec<egui::ViewportCommand>, f32, Vec<egui::Color32>) {
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(400., 300.));
        let info = egui::ViewportInfo { maximized: Some(maximized), ..Default::default() };
        let raw = egui::RawInput { viewport_id: vp, viewports: std::iter::once((vp, info)).collect(), screen_rect: Some(window), events, ..Default::default() };
        let mut height = 0.;
        let mut out = ctx.run_ui(raw, |ui| {
            titlebar_strip(ui, fill);
            height = ui.min_rect().height();
        });
        out.textures_delta.clear();
        let cmds = out.viewport_output.get(&vp).map(|v| v.commands.clone()).unwrap_or_default();
        let fills = out.shapes.iter().filter_map(|s| if let egui::epaint::Shape::Rect(r) = &s.shape { Some(r.fill) } else { None }).collect();
        (cmds, height, fills)
    }

    fn primary(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    #[test]
    fn titlebar_strip_drag_starts_the_window_drag_and_a_single_click_does_not_zoom() {
        let ctx = crate::icons::test_context();
        let (from, to) = (egui::pos2(100., TITLEBAR / 2.), egui::pos2(160., TITLEBAR / 2.));
        let mut all = Vec::new();
        strip_frame(&ctx, egui::ViewportId::ROOT, false, egui::Color32::RED, vec![]);
        for ev in [vec![egui::Event::PointerMoved(from), primary(from, true)], vec![egui::Event::PointerMoved(to)], vec![egui::Event::PointerMoved(to)], vec![primary(to, false)]] {
            all.extend(strip_frame(&ctx, egui::ViewportId::ROOT, false, egui::Color32::RED, ev).0);
        }
        assert!(all.iter().any(|c| matches!(c, egui::ViewportCommand::StartDrag)), "drag on the strip must start the window drag: {all:?}");
        assert!(!all.iter().any(|c| matches!(c, egui::ViewportCommand::Maximized(_))), "a drag must not zoom: {all:?}");
        // A plain single click does neither.
        let ctx = crate::icons::test_context();
        let at = egui::pos2(200., 10.);
        strip_frame(&ctx, egui::ViewportId::ROOT, false, egui::Color32::RED, vec![]);
        let mut all = Vec::new();
        for ev in [vec![egui::Event::PointerMoved(at), primary(at, true)], vec![primary(at, false)], vec![]] {
            all.extend(strip_frame(&ctx, egui::ViewportId::ROOT, false, egui::Color32::RED, ev).0);
        }
        assert!(!all.iter().any(|c| matches!(c, egui::ViewportCommand::Maximized(_) | egui::ViewportCommand::StartDrag)), "single click: {all:?}");
    }

    #[test]
    fn titlebar_strip_double_click_on_a_zoomed_window_restores_it() {
        let ctx = crate::icons::test_context();
        let at = egui::pos2(200., TITLEBAR / 2.);
        let mut all = Vec::new();
        strip_frame(&ctx, egui::ViewportId::ROOT, true, egui::Color32::RED, vec![]);
        for ev in [vec![egui::Event::PointerMoved(at), primary(at, true)], vec![primary(at, false)], vec![primary(at, true)], vec![primary(at, false)]] {
            all.extend(strip_frame(&ctx, egui::ViewportId::ROOT, true, egui::Color32::RED, ev).0);
        }
        assert!(all.iter().any(|c| matches!(c, egui::ViewportCommand::Maximized(false))), "{all:?}");
    }

    #[test]
    fn titlebar_strip_follows_the_theme_fill_and_each_window_gets_its_own_command() {
        let ctx = crate::icons::test_context();
        let (dark, light) = (egui::Color32::from_rgb(20, 22, 30), egui::Color32::from_rgb(240, 240, 245));
        for fill in [dark, light, dark] {
            let (_, h, fills) = strip_frame(&ctx, egui::ViewportId::ROOT, false, fill, vec![]);
            assert_eq!(h, TITLEBAR);
            assert!(fills.contains(&fill), "strip not painted {fill:?}: {fills:?}");
        }
        // Two open chat windows with the same panel id: the zoom of one must not leak into the other.
        let (a, b) = (egui::ViewportId::from_hash_of("chat-a"), egui::ViewportId::from_hash_of("chat-b"));
        let at = egui::pos2(200., TITLEBAR / 2.);
        let (mut ca, mut cb) = (Vec::new(), Vec::new());
        strip_frame(&ctx, a, false, dark, vec![]);
        for ev in [vec![egui::Event::PointerMoved(at), primary(at, true)], vec![primary(at, false)], vec![primary(at, true)], vec![primary(at, false)]] {
            ca.extend(strip_frame(&ctx, a, false, dark, ev).0);
            let (c, h, _) = strip_frame(&ctx, b, false, dark, vec![]);
            assert_eq!(h, TITLEBAR);
            cb.extend(c);
        }
        assert!(ca.iter().any(|c| matches!(c, egui::ViewportCommand::Maximized(true))), "{ca:?}");
        assert!(!cb.iter().any(|c| matches!(c, egui::ViewportCommand::Maximized(_) | egui::ViewportCommand::StartDrag)), "{cb:?}");
    }

    #[test]
    fn viewer_starts_below_the_macos_titlebar() {
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280., 800.));
        let bar = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280., TITLEBAR));
        assert!(frame(window, true).min.y >= bar.max.y, "the viewer rect must not overlap the titlebar strip");
        assert_eq!(frame(window, true).max, window.max);
        assert_eq!(frame(window, false), window);
    }

    fn click_frames(window: egui::Rect, at: egui::Pos2) -> [egui::RawInput; 3] {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        [vec![egui::Event::PointerMoved(at)], vec![button(true)], vec![button(false)]].map(|events| egui::RawInput { screen_rect: Some(window), events, ..Default::default() })
    }

    #[test]
    fn overlay_close_and_download_report_their_own_click() {
        let ctx = crate::icons::test_context();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280., 800.));
        let f = frame(window, true);
        let side = crate::metrics::button();
        let top_right = f.right_top() + vec2(-8. - side / 2., 8. + side / 2.);
        let bottom_right = f.right_bottom() + vec2(-8. - side / 2., -8. - side / 2.);
        for (at, expect) in [(top_right, (true, false)), (bottom_right, (false, true))] {
            let mut got = (false, false);
            for raw in click_frames(window, at) {
                let mut out = ctx.run_ui(raw, |ui| { let r = overlay(ui, f, true); got = (got.0 | r.0, got.1 | r.1); });
                out.textures_delta.clear();
            }
            assert_eq!(got, expect);
        }
    }

    #[test]
    fn show_closes_on_the_close_icon_and_not_on_the_picture() {
        let ctx = crate::icons::test_context();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280., 800.));
        let side = crate::metrics::button();
        let close = frame(window, cfg!(target_os = "macos")).right_top() + vec2(-8. - side / 2., 8. + side / 2.);
        for (at, expect) in [(close, true), (window.center(), false)] {
            let mut v = Viewer::new(EventId::new("$a"), false, "foto.png".into());
            let mut closed = false;
            let idle = egui::RawInput { screen_rect: Some(window), ..Default::default() }; // the Area is laid out invisibly on its first frame
            for raw in std::iter::once(idle).chain(click_frames(window, at)) {
                let mut out = ctx.run_ui(raw, |ui| closed |= matches!(v.show(ui.ctx(), None, &[], None), Action::Close));
                out.textures_delta.clear();
            }
            assert_eq!(closed, expect);
        }
    }

    #[test]
    fn video_without_thumbnail_shows_play_not_spinner_and_a_tap_opens_it() {
        let ctx = crate::icons::test_context();
        for width in [1280., 436.] {
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 800.));
            let mut v = Viewer::new(EventId::new("$v"), true, "clip.mp4".into());
            let idle = egui::RawInput { screen_rect: Some(window), ..Default::default() };
            let mut opened = false;
            for raw in std::iter::once(idle.clone()).chain(std::iter::once(idle)).chain(click_frames(window, window.center())) {
                let mut out = ctx.run_ui(raw, |ui| opened |= matches!(v.show(ui.ctx(), None, &[], None), Action::Open));
                out.textures_delta.clear();
            }
            assert!(opened, "tap on the play disc opens at {width}");
            assert!(v.opening, "spinner only while opening, at {width}");
        }
    }

    #[test]
    fn overlay_discs_stay_dark_and_round_under_the_pointer_in_every_theme() {
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1280., 800.));
        let side = crate::metrics::button();
        let at = window.right_bottom() + vec2(-8. - side / 2., -8. - side / 2.);
        let luminance = |c: [f32; 3]| { let l = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }; 0.2126 * l(c[0]) + 0.7152 * l(c[1]) + 0.0722 * l(c[2]) };
        for theme in matrix_desktop::Theme::ALL {
            let ctx = crate::icons::test_context();
            let v = crate::visuals(&theme.tokens_with(matrix_desktop::Accent::Blue), theme.is_dark());
            let mut under = v.panel_fill.to_array().map(|c| c as f32 / 255.);
            ctx.set_visuals(v);
            let mut shapes = vec![];
            for events in [vec![egui::Event::PointerMoved(at)], vec![]] {
                let raw = egui::RawInput { screen_rect: Some(window), events, ..Default::default() };
                let mut out = ctx.run_ui(raw, |ui| { overlay(ui, window, true); });
                out.textures_delta.clear();
                shapes = out.shapes;
            }
            for s in shapes.iter().filter_map(|s| if let egui::epaint::Shape::Rect(r) = &s.shape { Some(r) } else { None }).filter(|r| r.rect.contains(at) && r.fill.a() > 0) {
                assert!(s.corner_radius.nw as f32 >= side / 2. - 0.5, "{theme:?}: a painted rect over the disc is not round");
                let a = s.fill.a() as f32 / 255.;
                for (u, c) in under.iter_mut().zip(s.fill.to_array()) { *u = *u * (1. - a) + c as f32 / 255.; }
            }
            let ratio = 1.05 / (luminance([under[0], under[1], under[2]]) + 0.05);
            assert!(ratio >= 4.5, "{theme:?}: white icon on the hovered disc has contrast {ratio:.1}");
        }
    }

    #[test]
    fn fit_keeps_aspect_inside_both_dimensions() {
        assert_eq!(fit(vec2(400., 200.), vec2(100., 100.)), vec2(100., 50.));
        assert_eq!(fit(vec2(200., 400.), vec2(100., 100.)), vec2(50., 100.));
    }

    #[test]
    fn a_sideways_swipe_steps_and_a_long_vertical_one_closes_on_touch_only() {
        assert_eq!(swipe(vec2(-80., 10.), 0., false), Swipe::Next);
        assert_eq!(swipe(vec2(80., -10.), 0., true), Swipe::Previous);
        assert_eq!(swipe(vec2(10., 120.), 0., true), Swipe::Close);
        assert_eq!(swipe(vec2(-10., -120.), 0., true), Swipe::Close);
        assert_eq!(swipe(vec2(10., 120.), 0., false), Swipe::None);
        assert_eq!(swipe(vec2(30., 30.), 0., true), Swipe::None);
        // A diagonal drag goes with its longer side.
        assert_eq!(swipe(vec2(70., 95.), 0., true), Swipe::Close);
        assert_eq!(swipe(vec2(95., 70.), 0., true), Swipe::Previous);
        // A flick: short but fast and the same way; slow, or fast the other way, is not one.
        assert_eq!(swipe(vec2(-45., 4.), -500., true), Swipe::Next);
        assert_eq!(swipe(vec2(45., 4.), 500., false), Swipe::None);
        assert_eq!(swipe(vec2(-45., 4.), -100., true), Swipe::None);
        assert_eq!(swipe(vec2(-45., 4.), 500., true), Swipe::None);
        assert_eq!(swipe(vec2(-10., 0.), -900., true), Swipe::None);
    }

    /// The viewer's screen-reader buttons at `width`, on a phone (`touch`) or on the desktop.
    fn buttons(touch: bool, width: f32, video: bool) -> Vec<(bool, String, egui::Rect)> {
        crate::mobile::FORCE_TOUCH.set(touch);
        let mut v = Viewer::new(EventId::new("$a"), video, "foto.png".into());
        let out = crate::media_cards::probe::bounds(vec2(width, 800.), |ui| { v.show(ui.ctx(), None, &[], None); });
        crate::mobile::FORCE_TOUCH.set(false);
        out
    }

    /// The error and «Retry» share one centred row on a 436 pt phone at zoom 100/125/150 and on the desktop, mirrored in a right-to-left language.
    #[test]
    fn a_failed_picture_says_so_and_offers_retry_on_the_same_row() {
        use matrix_desktop::i18n;
        for lang in ["en", "it", "ar"] {
            i18n::apply(i18n::Preference::Fixed(lang), None);
            for (touch, width) in [(true, 436.), (true, 436. / 1.25), (true, 436. / 1.5), (false, 1280.)] {
                crate::mobile::FORCE_TOUCH.set(touch);
                let mut v = Viewer::new(EventId::new("$a"), false, "foto.png".into());
                v.failed = true;
                let out = crate::media_cards::probe::bounds(vec2(width, 800.), |ui| { v.show(ui.ctx(), None, &[], None); });
                let side = crate::metrics::button();
                crate::mobile::FORCE_TOUCH.set(false);
                let find = |name: &str| out.iter().find(|n| n.1 == name).unwrap_or_else(|| panic!("no «{name}»: {out:?}")).2;
                let (text, retry) = (find(i18n::t("Cannot open the content")), find(i18n::t("Retry")));
                let case = format!("{lang} {width} {text:?} {retry:?}");
                assert!((text.center().y - retry.center().y).abs() < 1., "same row: {case}");
                assert!(if lang == "ar" { retry.right() <= text.left() } else { retry.left() >= text.right() }, "beside: {case}");
                let row = text.union(retry);
                assert!(row.left() >= 8. && row.right() <= width - 8. && (row.center().x - width / 2.).abs() < 2., "centred inside the margins: {case}");
                assert!(retry.height() >= side - 0.5 && retry.height() <= side + 0.5 && retry.width() >= side - 0.5, "compact touch target: {case}");
            }
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
    }

    /// A video nothing here can play: one sentence and, beside it, the only way to another app, asked by the user.
    #[test]
    fn a_video_that_cannot_play_offers_the_system_app_beside_the_error() {
        use matrix_desktop::i18n;
        for (touch, width) in [(true, 436.), (false, 1280.)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let mut v = Viewer::new(EventId::new("$a"), true, "clip.webm".into());
            v.failed = true;
            let out = crate::media_cards::probe::bounds(vec2(width, 800.), |ui| { v.show(ui.ctx(), None, &[], None); });
            let find = |name: &str| out.iter().find(|n| n.1 == name).unwrap_or_else(|| panic!("no «{name}»: {out:?}")).2;
            let (text, open) = (find(i18n::t("Cannot open the content")), find(i18n::t("Open with system app")));
            assert!((text.center().y - open.center().y).abs() < 1. && open.left() >= text.right(), "beside: {text:?} {open:?}");
            assert!(out.iter().all(|b| b.1 != i18n::t("Retry") && b.1 != i18n::t("Play")), "{out:?}");
            let mut got = Vec::new();
            crate::media_cards::probe::press(vec2(width, 800.), Some(i18n::t("Open with system app")), |ui| { got.push(v.show(ui.ctx(), None, &[], None)); });
            crate::mobile::FORCE_TOUCH.set(false);
            assert!(got.iter().any(|a| matches!(a, Action::Open)) && !v.share, "touch={touch}");
        }
    }

    #[test]
    fn a_phone_shares_instead_of_saving_and_the_desktop_keeps_save_as() {
        for width in [1280., 436.] {
            let phone = buttons(true, width, false);
            assert!(phone.iter().all(|b| b.1 != i18n::t("Save as")), "no «Save as» on a phone at {width}: {phone:?}");
            let share = phone.iter().find(|b| b.0 && b.1 == i18n::t("Share")).unwrap_or_else(|| panic!("no Share button at {width}: {phone:?}"));
            assert!(share.2.width() >= crate::mobile::target(0.) && share.2.height() >= crate::mobile::target(0.), "touch target {:?}", share.2);
            // A video has just the one: the text «Open» is gone too.
            assert!(buttons(true, width, true).iter().all(|b| b.1 != i18n::t("Open")));
        }
        let desktop = buttons(false, 1280., false);
        assert!(desktop.iter().any(|b| b.1 == i18n::t("Save as")), "{desktop:?}");
        assert!(desktop.iter().all(|b| b.1 != i18n::t("Share")), "{desktop:?}");
    }

    #[test]
    fn the_message_icon_asks_for_the_origin_of_the_item_on_screen() {
        for touch in [true, false] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let mut v = Viewer::new(EventId::new("$a"), false, "foto.png".into());
            let mut got = Vec::new();
            crate::media_cards::probe::press(vec2(436., 800.), Some(i18n::t("Message")), |ui| { got.push(v.show(ui.ctx(), None, &[], None)); });
            crate::mobile::FORCE_TOUCH.set(false);
            assert!(got.iter().any(|a| matches!(a, Action::Origin)), "touch={touch}");
        }
        let mut avatar = Viewer::new(EventId::new("avatar"), false, String::new());
        avatar.avatar = true;
        let names = crate::media_cards::probe::bounds(vec2(436., 800.), |ui| { avatar.show(ui.ctx(), None, &[], None); });
        assert!(names.iter().all(|(_, n, _)| n != i18n::t("Message")), "a profile picture has no message");
    }

    #[test]
    fn the_share_tap_asks_for_the_file_of_this_picture() {
        // The answer to `Open` is the download of this event's file, which `open_external` then hands to the share sheet.
        crate::mobile::FORCE_TOUCH.set(true);
        let mut v = Viewer::new(EventId::new("$a"), false, "foto.png".into());
        v.original = Some(crate::icons::test_context().load_texture("full", egui::ColorImage::filled([4, 4], egui::Color32::GRAY), Default::default()));
        let mut got = Vec::new();
        crate::media_cards::probe::press(vec2(436., 800.), Some(i18n::t("Share")), |ui| { got.push(v.show(ui.ctx(), None, &[], None)); });
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(got.iter().any(|a| matches!(a, Action::Open)) && got.iter().all(|a| !matches!(a, Action::SaveAs(_))));
        assert_eq!(v.id.as_str(), "$a");
        assert!(v.opening && v.share, "the Share icon asks for the sheet");
    }

    #[test]
    fn a_tap_on_a_video_plays_it_and_only_the_share_icon_shares() {
        crate::mobile::FORCE_TOUCH.set(true);
        let mut v = Viewer::new(EventId::new("$v"), true, "clip.mp4".into());
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(436., 800.));
        let ctx = crate::icons::test_context();
        let idle = egui::RawInput { screen_rect: Some(window), ..Default::default() };
        for raw in std::iter::once(idle.clone()).chain(std::iter::once(idle)).chain(click_frames(window, window.center())) {
            let mut out = ctx.run_ui(raw, |ui| { v.show(ui.ctx(), None, &[], None); });
            out.textures_delta.clear();
        }
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(v.opening && !v.share, "the play disc opens the player, not the share sheet");
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn the_opener_hook_wins_and_an_unset_hook_falls_back_to_the_system_opener() {
        let system = if cfg!(target_os = "macos") { "open" } else if cfg!(windows) { "explorer" } else { "xdg-open" };
        assert_eq!(opener_program(None), system);
        assert_eq!(opener_program(Some("/tmp/stub".into())), "/tmp/stub");
    }

    #[cfg(unix)]
    #[test]
    fn the_share_hands_the_downloaded_file_itself_to_the_opener_stub_and_a_missing_one_reports_failure() {
        // GNOBBI_VIDEO_OPENER stands in for the sheet on desktop: it gets the exact path, even with spaces and quotes in it.
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("gnobbi-share-stub-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("got.txt");
        let stub = dir.join("stub.sh");
        std::fs::write(&stub, format!("#!/bin/sh\nprintf '%s' \"$1\" > '{}'\n[ -e \"$1\" ]\n", log.display())).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        // SAFETY: only this test sets the variable.
        unsafe { std::env::set_var("GNOBBI_VIDEO_OPENER", &stub); }
        for name in ["1-0.mp4", "foto d'estate (1) #2 è.png"] {
            let file = dir.join(name);
            std::fs::write(&file, b"x").unwrap();
            assert!(open_external(file.clone(), &crate::pick::safe_name(name)).recv_timeout(std::time::Duration::from_secs(5)).unwrap(), "{name}");
            assert_eq!(std::fs::read_to_string(&log).unwrap(), file.to_string_lossy(), "the opener got another path for {name}");
        }
        assert!(!open_external(dir.join("assente.png"), "assente.png").recv_timeout(std::time::Duration::from_secs(5)).unwrap(), "a missing file must not report success");
        unsafe { std::env::remove_var("GNOBBI_VIDEO_OPENER"); }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_phone_picture_has_one_share_icon_and_no_open_text_like_a_video() {
        for (video, width) in [(false, 436.), (true, 436.), (false, 320.)] {
            let b = buttons(true, width, video);
            let shares = b.iter().filter(|b| b.1 == i18n::t("Share")).count();
            assert_eq!(shares, 1, "video={video} width={width}: {b:?}");
            assert!(b.iter().all(|b| b.1 != i18n::t("Open") && b.1 != i18n::t("Save as")), "{b:?}");
        }
    }

    #[test]
    fn neighbours_follow_the_chat_order_and_stop_at_both_ends() {
        let item = |s: &str| Item { id: EventId::new(s), video: false, name: s.into() };
        let items = [item("$a"), item("$b"), item("$c")];
        assert_eq!(around(&items, &EventId::new("$b")), (Some(&items[0]), Some(&items[2])));
        assert_eq!(around(&items, &EventId::new("$a")), (None, Some(&items[1])));
        assert_eq!(around(&items, &EventId::new("$c")), (Some(&items[1]), None));
        assert_eq!(around(&items, &EventId::new("$zz")), (None, None));
        let v = Viewer::new(EventId::new("$b"), false, String::new());
        assert!(v.near_start(&items));
        assert!(!v.near_start(&[item("$1"), item("$2"), item("$3"), item("$4"), item("$b")]));
    }
}

// Headless touch harness for the swipe in the viewer (a child module: it reads the private thresholds and fields).
#[cfg(test)]
#[path = "viewer_swipe_tests.rs"]
mod swipe_tests;
#[cfg(test)]
#[path = "viewer_play_tests.rs"]
mod play_tests;
#[cfg(test)]
#[path = "viewer_layout_tests.rs"]
mod layout_tests;
#[cfg(test)]
#[path = "viewer_format_tests.rs"]
mod format_tests;
#[cfg(test)]
#[path = "viewer_state_tests.rs"]
mod state_tests;
#[cfg(test)]
#[path = "viewer_idle_tests.rs"]
mod idle_tests;
#[cfg(test)]
#[path = "viewer_download_tests.rs"]
mod download_tests;
#[cfg(debug_assertions)]
#[path = "viewer_download_demo.rs"]
pub mod download_demo;
