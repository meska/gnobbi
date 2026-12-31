//! Call of a direct chat, only the look: the button of the chat header (`head_button`), the bar on top of the chat while
//! a call rings out, connects or runs (`bar`), the video under it (`Video`) and the card of a call that comes in (`ring`). The
//! caller owns every state and acts on what is returned; nothing here talks to Matrix or to the media.
use matrix_desktop::row_text::clock;
use crate::avatar::Avatar;
use crate::icons::Icon;
use crate::list::rgb;
use eframe::egui::{self, Color32, Rect, RichText, Sense, pos2, vec2};
use matrix_desktop::call::{Picture, Screen};
pub use matrix_desktop::call_state::{CallError, Camera, Phase, Press, Share};
use matrix_desktop::{DesignTokens, Preferences, i18n};

const PAD: f32 = 12.;
/// The leading icon of the bar.
const LEAD: f32 = 20.;
/// The card of an incoming call in a wide window; a phone takes the width of the screen.
const CARD: f32 = 360.;
const CARD_PAD: f32 = 16.;
const PICTURE: f32 = 40.;
/// Under this width of text the buttons go on a second row.
const NAME_MIN: f32 = 72.;
/// Under this width of text «Retry» is an icon.
const TEXT_MIN: f32 = 120.;

pub struct Bar<'a> {
    /// Who is on the other side.
    pub name: &'a str,
    pub phase: Phase,
    /// `None`: this platform cannot send video.
    pub camera: Option<Camera>,
    /// A phone has two cameras: the button to switch shows while ours is on.
    pub flip: bool,
    /// A call of a group goes on without us: the red disc leaves it, not ends it.
    pub group: bool,
    /// `None`: this platform cannot share its screen.
    pub share: Option<Share>,
    /// The loudspeaker is on; `None`: nothing to choose (desktop).
    pub speaker: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Accept,
    Decline,
}

/// The header button of a direct chat that can call (the caller leaves it out when the server cannot, or a call runs).
pub fn head_button(ui: &mut egui::Ui) -> bool {
    crate::icons::button(ui, Icon::Phone, false, i18n::t("Call")).clicked()
}

/// «Calls» in Settings (the audio and test blocks go under these rows); `true` when a choice changed.
pub fn settings(ui: &mut egui::Ui, p: &mut Preferences, t: &DesignTokens) -> bool {
    crate::settings::section(ui, i18n::t("Calls"), t);
    crate::settings::switch(ui, i18n::t("Receive calls"), &mut p.receive_calls, t)
}

/// The one line of a failure.
fn error_line(e: CallError) -> &'static str {
    match e {
        CallError::NoTransport | CallError::ServerUnsupported => i18n::t("Calls are not available on this server"),
        CallError::Audio => i18n::t("Audio unavailable"),
        CallError::MicrophoneDenied => i18n::t("Microphone access denied"),
        CallError::Unreachable => i18n::t("Call server unreachable"),
        CallError::Token | CallError::Keys | CallError::Media | CallError::Timeout => i18n::t("Call failed"),
        CallError::NotAllowed => i18n::t("You can't call in this room"),
    }
}

/// The red disc that ends the call, in `slot`.
fn end(ui: &mut egui::Ui, slot: Rect, group: bool, t: &DesignTokens) -> bool {
    let resp = ui.interact(slot, egui::Id::new("call-bar-end"), Sense::click());
    let radius = slot.width().min(slot.height()) / 2. - 2.;
    let hot = resp.hovered() || resp.has_focus();
    let fill = if hot { rgb(t.error).lerp_to_gamma(rgb(t.text), 0.14) } else { rgb(t.error) };
    ui.painter().circle_filled(slot.center(), radius, fill);
    if resp.has_focus() {
        ui.painter().circle_stroke(slot.center(), radius + 1., egui::Stroke::new(2., rgb(t.text)));
    }
    // The bar's own colour on the error colour: the contrast the theme test asks of error on a surface.
    crate::icons::paint(ui.painter(), slot.center(), Icon::PhoneDisconnect, true, crate::metrics::get().icon, crate::list_fill(t));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, i18n::t(if group { "Leave call" } else { "End call" })));
    crate::metrics::clickable(resp).clicked()
}

/// A button with its word in `rect`.
fn word_button(ui: &mut egui::Ui, rect: Rect, label: &str) -> bool {
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight)));
    child.add(egui::Button::new(label)).clicked()
}

/// The bar of a call, a top panel of `ui` (call it right after the header).
pub fn bar(ui: &mut egui::Ui, b: &Bar, t: &DesignTokens) -> Option<Press> {
    let mut press = None;
    let (m, high) = (crate::metrics::get(), crate::metrics::button());
    let said = match b.share {
        Some(Share::On) => Some((i18n::t("You're sharing your screen"), t.accent)),
        Some(Share::NotStarted) => Some((i18n::t("Screen not shared"), t.error)),
        Some(Share::Ended) => Some((i18n::t("Sharing ended"), t.secondary)),
        _ => None,
    };
    let (second, ink) = match b.phase {
        Phase::Calling => (i18n::t("Calling…").to_owned(), t.secondary),
        Phase::Connecting => (i18n::t("Connecting…").to_owned(), t.secondary),
        Phase::Talking { unreachable: true, muted: true, .. } => (format!("{} · {}", i18n::t("Microphone off"), i18n::t("Someone can't be reached")), t.error),
        Phase::Talking { unreachable: true, .. } => (i18n::t("Someone can't be reached").to_owned(), t.error),
        Phase::Talking { muted, .. } if said.is_some() => {
            let (line, ink) = said.map_or_else(Default::default, |(line, ink)| (line.to_owned(), ink));
            (if muted { format!("{} · {line}", i18n::t("Microphone off")) } else { line }, ink)
        }
        Phase::Talking { .. } if b.camera == Some(Camera::Failed) => (i18n::t("Camera not available").to_owned(), t.error),
        Phase::Talking { secs, muted: false, .. } => (clock(secs), t.secondary),
        Phase::Talking { secs, muted: true, .. } => (format!("{} · {}", i18n::t("Microphone off"), clock(secs)), t.secondary),
        Phase::Failed(e) => (error_line(e).to_owned(), t.error),
    };
    let wide = |ui: &egui::Ui, label: &str| egui::WidgetText::from(label).into_galley(ui, None, f32::INFINITY, egui::TextStyle::Button).size().x + 2. * ui.spacing().button_padding.x + 8.;
    let word = wide(ui, i18n::t("Retry"));
    let lead = PAD + LEAD + 10.;
    // Large text, a long word («Erneut versuchen»), a narrow phone: the error line keeps the room.
    let word = if ui.available_width() - lead - high - word - 2. * m.gap - PAD < TEXT_MIN { high } else { word };
    let flips = b.flip && b.camera == Some(Camera::On);
    // The loudspeaker can be chosen while the call is still on its way too.
    let speaker = b.speaker.filter(|_| !matches!(b.phase, Phase::Failed(_)));
    let speaks = speaker.map_or(0., |_| high + m.gap);
    let icons = 2. + f32::from(u8::from(b.camera.is_some())) + f32::from(u8::from(flips)) + f32::from(u8::from(speaker.is_some()));
    // «Stop» is a word while the line keeps its room, else an icon like the others.
    let stop = (b.share == Some(Share::On))
        .then(|| wide(ui, i18n::t("Stop")))
        .filter(|stop| ui.available_width() - lead - icons * (high + m.gap) - stop - m.gap - PAD >= TEXT_MIN);
    let share = b.share.map_or(0., |_| stop.unwrap_or(high) + m.gap);
    // What the buttons at the end take, each with the gap before it.
    let taken = match b.phase {
        Phase::Talking { .. } => icons * (high + m.gap) + share,
        Phase::Failed(_) => high + word + 2. * m.gap,
        Phase::Calling | Phase::Connecting => high + m.gap + speaks,
    };
    // A narrow phone or a large zoom: the buttons take their own row under the name.
    let below = ui.available_width() - lead - taken - PAD < NAME_MIN;
    let room = (ui.available_width() - lead - if below { 0. } else { taken } - PAD).max(20.);
    let title = crate::list::one_line(ui, b.name, m.body, rgb(t.text), room);
    // Wraps (no cap): on a narrow phone or with zoom the state is never cut.
    let under = ui.painter().layout(second.clone(), egui::FontId::proportional(m.secondary + 1.), rgb(ink), room);
    let all = title.size().y + 2. + under.size().y;
    let row = if below { all + m.gap + high } else { high.max(all) };
    egui::Panel::top("call-bar").exact_size(row + 12.).show_separator_line(false).frame(egui::Frame::NONE.fill(crate::list_fill(t))).show(ui, |ui| {
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1., rgb(t.border)));
        // Worked out for LTR; `flip`/`flip_pos`/`place` put each piece on its side.
        let mut right = rect.right() - PAD;
        let text_y = if below { rect.top() + 6. + all / 2. } else { rect.center().y };
        let buttons_y = if below { rect.bottom() - 6. - high / 2. } else { rect.center().y };
        let mut slot = |w: f32| {
            let r = Rect::from_min_size(pos2(right - w, buttons_y - high / 2.), vec2(w, high));
            right -= w + m.gap;
            crate::dir::flip(rect, r)
        };
        let speaker_button = |ui: &mut egui::Ui, slot: Rect, on: bool| {
            let label = if on { i18n::t("Turn speaker off") } else { i18n::t("Turn speaker on") };
            // On: a disc under the glyph, the filled glyph alone is too close to the outline one.
            if on {
                ui.painter().circle_filled(slot.center(), slot.width().min(slot.height()) / 2. - 2., rgb(t.accent));
            }
            crate::icons::button_ink(ui, slot, egui::Id::new("call-bar-speaker"), Icon::SpeakerHigh, on, m.icon, label, on.then(|| rgb(t.on_accent)), true, true, 1.).clicked().then_some(Press::Speaker(!on))
        };
        match b.phase {
            Phase::Talking { muted, .. } => {
                if end(ui, slot(high), b.group, t) {
                    press = Some(Press::End);
                }
                let (icon, label) = if muted { (Icon::MicrophoneSlash, i18n::t("Turn microphone on")) } else { (Icon::Microphone, i18n::t("Turn microphone off")) };
                if crate::icons::button_at(ui, slot(high), egui::Id::new("call-bar-mic"), icon, muted, m.icon, label, None, true, 1.).clicked() {
                    press = Some(Press::Mute(!muted));
                }
                if let Some(on) = speaker {
                    press = speaker_button(ui, slot(high), on).or(press);
                }
                if let Some(camera) = b.camera {
                    let on = camera == Camera::On;
                    let (icon, label) = if on { (Icon::VideoCamera, i18n::t("Turn camera off")) } else { (Icon::VideoCameraSlash, i18n::t("Turn camera on")) };
                    if crate::icons::button_at(ui, slot(high), egui::Id::new("call-bar-camera"), icon, on, m.icon, label, None, true, 1.).clicked() {
                        press = Some(Press::Camera(!on));
                    }
                }
                if flips && crate::icons::button_at(ui, slot(high), egui::Id::new("call-bar-flip"), Icon::ArrowClockwise, false, m.icon, i18n::t("Switch camera"), None, true, 1.).clicked() {
                    press = Some(Press::Flip);
                }
                if let Some(share) = b.share {
                    let on = matches!(share, Share::Picking | Share::On);
                    let label = if on { i18n::t("Stop sharing") } else { i18n::t("Share screen") };
                    let pressed = match stop {
                        Some(stop) => word_button(ui, slot(stop), i18n::t("Stop")),
                        None => crate::icons::button_at(ui, slot(high), egui::Id::new("call-bar-share"), Icon::MonitorArrowUp, on, m.icon, label, None, true, 1.).clicked(),
                    };
                    if pressed {
                        press = Some(Press::Share(!on));
                    }
                }
            }
            Phase::Failed(_) => {
                if crate::icons::button_at(ui, slot(high), egui::Id::new("call-bar-close"), Icon::X, false, m.icon, i18n::t("Close"), None, true, 1.).clicked() {
                    press = Some(Press::Dismiss);
                }
                let again = if word > high { word_button(ui, slot(word), i18n::t("Retry")) } else { crate::icons::button_at(ui, slot(high), egui::Id::new("call-bar-retry"), Icon::ArrowClockwise, false, m.icon, i18n::t("Retry"), None, true, 1.).clicked() };
                if again {
                    press = Some(Press::Retry);
                }
            }
            Phase::Calling | Phase::Connecting => {
                if end(ui, slot(high), b.group, t) {
                    press = Some(Press::End);
                }
                if let Some(on) = speaker {
                    press = speaker_button(ui, slot(high), on).or(press);
                }
            }
        }
        let (icon, tint) = if matches!(b.phase, Phase::Failed(_)) { (Icon::WarningCircle, t.error) } else { (Icon::Phone, t.accent) };
        crate::icons::paint(ui.painter(), crate::dir::flip_pos(rect, pos2(rect.left() + PAD + LEAD / 2., text_y)), icon, true, LEAD, rgb(tint));
        let left = rect.left() + lead;
        let top = text_y - all / 2.;
        let line = top + title.size().y + 2.;
        ui.painter().galley(crate::dir::place(rect, pos2(left, top), title.size().x), title, rgb(t.text));
        ui.painter().galley(crate::dir::place(rect, pos2(left, line), under.size().x), under, rgb(ink));
        let spoken = format!("{}, {second}", b.name);
        ui.interact(crate::dir::flip(rect, Rect::from_min_size(pos2(left, top), vec2(room, all))), egui::Id::new("call-bar-text"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
    });
    // The clock moves once a second, and only while it shows.
    if matches!(b.phase, Phase::Talking { .. }) {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
    press
}

/// The pictures of the running call, as textures.
#[derive(Default)]
pub struct Video {
    share: Option<egui::TextureHandle>,
    remote: Option<egui::TextureHandle>,
    own: Option<egui::TextureHandle>,
    /// The shared screen has the whole area under the bar.
    full: bool,
    /// Full screen: only the call on the window.
    whole: bool,
    /// Desktop: what puts the window back; a phone's window has the screen already.
    restore: Option<crate::viewer::FullscreenRestore>,
}

/// The largest rectangle of the shape of `size` in the middle of `outer`.
fn fit(outer: Rect, size: egui::Vec2) -> Rect {
    let scale = (outer.width() / size.x).min(outer.height() / size.y);
    Rect::from_center_size(outer.center(), size * scale)
}

fn upload(ctx: &egui::Context, name: &str, texture: &mut Option<egui::TextureHandle>, news: Option<Option<Picture>>) {
    let Some(news) = news else { return };
    let Some(picture) = news else { return *texture = None };
    let image = egui::ColorImage::from_rgba_unmultiplied([picture.width, picture.height], &picture.rgba);
    match texture {
        Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
        None => *texture = Some(ctx.load_texture(name, image, egui::TextureOptions::LINEAR)),
    }
}

impl Video {
    /// The newest pictures of `screen`, under the bar: the other side large, ours in a corner. Nothing without a picture.
    pub fn show(&mut self, ui: &mut egui::Ui, screen: &Screen, name: &str, t: &DesignTokens) {
        upload(ui.ctx(), "call-share", &mut self.share, screen.share.take());
        upload(ui.ctx(), "call-remote", &mut self.remote, screen.remote.take());
        upload(ui.ctx(), "call-own", &mut self.own, screen.own.take());
        self.draw(ui, name, t);
    }

    pub fn is_full_screen(&self) -> bool {
        self.whole
    }

    /// Full screen lasts as long as the call: `false` once it is over or has failed, with the window put back.
    pub fn keeps_full_screen(&mut self, phase: Option<Phase>) -> bool {
        if matches!(phase, None | Some(Phase::Failed(_))) {
            self.full = false;
            self.leave_full_screen();
        }
        self.whole
    }

    fn leave_full_screen(&mut self) {
        self.whole = false;
        self.restore = None;
    }

    #[cfg(test)]
    pub fn test_picture(&mut self, ctx: &egui::Context) {
        upload(ctx, "r", &mut self.remote, Some(Some(Picture { width: 64, height: 48, rgba: vec![255; 64 * 48 * 4] })));
    }

    /// The Back of a phone leaves the large view first; `true` if it did.
    pub fn close_full(&mut self) -> bool {
        std::mem::take(&mut self.full)
    }

    fn draw(&mut self, ui: &mut egui::Ui, name: &str, t: &DesignTokens) {
        self.full &= self.share.is_some();
        // In full screen the panel stays without pictures too: its button is the way out.
        if !self.whole && self.share.is_none() && self.remote.is_none() && self.own.is_none() {
            return;
        }
        // Android's Back too: in full screen the shell returns before its back swipe, so the key comes here.
        if self.whole && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) | i.consume_key(egui::Modifiers::NONE, egui::Key::BrowserBack)) {
            self.leave_full_screen();
        }
        if self.full && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.full = false;
        }
        // The chat and its composer keep the larger part, also with a keyboard up.
        let high = if self.full || self.whole { ui.available_height() } else { (ui.available_height() * 0.45).min(ui.available_width() * 0.75) };
        egui::Panel::top("call-video").exact_size(high).show_separator_line(false).frame(egui::Frame::NONE.fill(Color32::BLACK)).show(ui, |ui| {
            let area = ui.max_rect();
            let paint = |ui: &mut egui::Ui, texture: &egui::TextureHandle, at: Rect, mirrored: bool, label: &str, id: &str, sense: Sense| {
                let (left, right) = if mirrored { (1., 0.) } else { (0., 1.) };
                ui.painter().image(texture.id(), at, Rect::from_min_max(pos2(left, 0.), pos2(right, 1.)), Color32::WHITE);
                let response = ui.interact(at, egui::Id::new(id), sense);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, label));
                response
            };
            // A small picture in the corner of the end side, above or below.
            let corner = |size: egui::Vec2, below: bool| {
                let wide = (area.width() * 0.28).min(area.height() * 0.4 * size.x / size.y);
                let corner = vec2(wide, wide * size.y / size.x);
                let top = if below { area.bottom() - corner.y - 8. } else { area.top() + 8. };
                crate::dir::flip(area, Rect::from_min_size(pos2(area.right() - corner.x - 8., top), corner))
            };
            let framed = |ui: &egui::Ui, at: Rect| {
                ui.painter().rect_stroke(at, 0., egui::Stroke::new(1., rgb(t.border)), egui::StrokeKind::Outside);
            };
            if let Some(share) = &self.share {
                let at = fit(area, share.size_vec2());
                let tap = paint(ui, share, at, false, i18n::t("Shared screen"), "call-video-share", Sense::click());
                if tap.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !self.whole {
                    self.full = !self.full;
                }
            }
            if let Some(remote) = &self.remote {
                let at = if self.share.is_some() { corner(remote.size_vec2(), false) } else { fit(area, remote.size_vec2()) };
                paint(ui, remote, at, false, name, "call-video-remote", Sense::hover());
                if self.share.is_some() {
                    framed(ui, at);
                }
            }
            // Ours is mirrored, as in a mirror.
            if let Some(own) = &self.own {
                let size = own.size_vec2();
                let small = self.share.is_some() || self.remote.is_some();
                let at = if small { corner(size, true) } else { fit(area, size) };
                paint(ui, own, at, true, i18n::t("Camera"), "call-video-own", Sense::hover());
                if small {
                    framed(ui, at);
                }
            }
            // Over the pictures, in the corner ours leaves free.
            let side = crate::metrics::button();
            let slot = crate::dir::flip(area, Rect::from_min_size(pos2(area.left() + 8., area.bottom() - 8. - side), egui::Vec2::splat(side)));
            if crate::viewer::fullscreen_button(ui, slot, egui::Id::new("call-video-full"), self.whole) {
                if self.whole {
                    self.leave_full_screen();
                } else {
                    self.whole = true;
                    self.restore = (!crate::mobile::touch()).then(|| crate::viewer::FullscreenRestore::enter(ui.ctx()));
                }
                ui.ctx().request_repaint();
            }
        });
    }
}

/// Who calls.
pub struct Ring<'a> {
    pub name: &'a str,
    pub picture: &'a Avatar,
    pub initials: &'a str,
    pub color: u32,
}

/// Where the two buttons went: «Decline» first.
pub struct Drawn {
    pub answer: Option<Answer>,
    pub buttons: [Rect; 2],
    pub card: Rect,
}

/// The card of a call that comes in, over whatever is on screen: at the top, as wide as a phone, a card in a wide window.
pub fn ring(ctx: &egui::Context, r: &Ring, t: &DesignTokens) -> Drawn {
    let (m, high, safe) = (crate::metrics::get(), crate::metrics::button(), ctx.content_rect());
    let edge = if crate::layout::compact(ctx) { 8. } else { PAD };
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(CARD_PAD);
    let inner = (safe.width() - 2. * edge).min(CARD) - frame.total_margin().sum().x;
    let mut drawn = Drawn { answer: None, buttons: [Rect::NOTHING; 2], card: Rect::NOTHING };
    let area = egui::Area::new(egui::Id::new("call-ring")).order(egui::Order::Tooltip).pivot(egui::Align2::CENTER_TOP).fixed_pos(pos2(safe.center().x, safe.top() + edge)).show(ctx, |ui| {
        frame.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let (row, _) = ui.allocate_exact_size(vec2(inner, PICTURE), Sense::hover());
            let face = crate::dir::flip(row, Rect::from_min_size(row.min, egui::Vec2::splat(PICTURE)));
            crate::avatar::paint(ui, face.center(), PICTURE, rgb(r.color), r.picture, r.initials, 15., rgb(t.avatar_text));
            let left = row.left() + PICTURE + PAD;
            let room = (inner - PICTURE - PAD).max(20.);
            let name = crate::list::one_line(ui, r.name, m.title, rgb(t.text), room);
            let state = crate::list::one_line(ui, i18n::t("Incoming call"), m.secondary + 1., rgb(t.secondary), room);
            let top = row.center().y - (name.size().y + 2. + state.size().y) / 2.;
            let under = top + name.size().y + 2.;
            ui.painter().galley(crate::dir::place(row, pos2(left, top), name.size().x), name, rgb(t.text));
            ui.painter().galley(crate::dir::place(row, pos2(left, under), state.size().x), state, rgb(t.secondary));
            let spoken = format!("{}, {}", i18n::t("Incoming call"), r.name);
            ui.interact(row, egui::Id::new("call-ring-text"), Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
            ui.add_space(PAD);
            let (row, _) = ui.allocate_exact_size(vec2(inner, high), Sense::hover());
            let each = (inner - PAD) / 2.;
            drawn.buttons = [row.min, row.min + vec2(each + PAD, 0.)].map(|at| crate::dir::flip(row, Rect::from_min_size(at, vec2(each, high))));
            let (accent, error) = (rgb(t.accent), rgb(t.error));
            // The one that turns the call away first, outlined; the filled one answers.
            if crate::invite::button(ui, drawn.buttons[0], i18n::t("Decline"), Color32::TRANSPARENT, error, error, true, t) {
                drawn.answer = Some(Answer::Decline);
            }
            if crate::invite::button(ui, drawn.buttons[1], i18n::t("Answer"), accent, rgb(t.on_accent), accent, true, t) {
                drawn.answer = Some(Answer::Accept);
            }
        });
    });
    // Over every dialog: a call is answered from any screen.
    ctx.move_to_top(area.response.layer_id);
    drawn.card = area.response.rect;
    drawn
}

#[cfg(debug_assertions)]
thread_local! { static DEMO: std::cell::RefCell<Option<Video>> = const { std::cell::RefCell::new(None) }; }

#[cfg(debug_assertions)]
impl Video {
    /// Flat pictures for the demo view.
    fn made_up(ctx: &egui::Context, state: &str) -> Self {
        let flat = |w: usize, h: usize, rgb: [u8; 3]| Some(Some(Picture { width: w, height: h, rgba: [rgb[0], rgb[1], rgb[2], 255].repeat(w * h) }));
        let mut video = Self { whole: state.ends_with("-full"), ..Self::default() };
        upload(ctx, "demo-remote", &mut video.remote, flat(640, 480, [58, 92, 128]));
        upload(ctx, "demo-own", &mut video.own, flat(640, 480, [128, 96, 72]));
        if state.contains("-share") {
            upload(ctx, "demo-share", &mut video.share, flat(1600, 900, [210, 214, 220]));
        }
        video
    }
}

/// The name on the call bar and card: the chat's, else (the list is not there yet) who rang.
pub fn name(room: Option<&str>, caller: &str) -> String {
    let caller = Some(caller).filter(|c| !c.is_empty());
    room.or(caller).unwrap_or_else(|| i18n::t("Call")).to_owned()
}

/// Debug builds, `GNOBBI_EGUI_VIEW=call[-out|-connecting|-sharing|-muted|-failed|-unsupported|-in|-long|-in-long|-video[-share][-full]]`: a made-up direct chat
/// with the header button, the bar in every state and the card of an incoming call, for screenshots without an account.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("call") else { return };
    let phase = match state {
        "" => Some(Phase::Talking { secs: 312, muted: false, unreachable: false }),
        "-out" => Some(Phase::Calling),
        "-connecting" => Some(Phase::Connecting),
        "-muted" => Some(Phase::Talking { secs: 3912, muted: true, unreachable: false }),
        "-unreachable" => Some(Phase::Talking { secs: 12, muted: false, unreachable: true }),
        "-long" => Some(Phase::Talking { secs: 3912, muted: true, unreachable: false }),
        "-failed" => Some(Phase::Failed(CallError::Media)),
        "-sharing" => Some(Phase::Talking { secs: 312, muted: false, unreachable: false }),
        "-unsupported" => Some(Phase::Failed(CallError::ServerUnsupported)),
        "-in" | "-in-long" => None,
        "-rows" | "-rows-live" | "-rows-group" => None,
        "-video" | "-video-full" | "-video-share" | "-video-share-full" => Some(Phase::Talking { secs: 312, muted: false, unreachable: false }),
        _ => return,
    };
    let name = if state.ends_with("-long") { "Maria Antonietta Degli Esposti Venturini (parrocchia di San Giovanni)" } else { "Anna Bianchi" };
    let initials = matrix_desktop::initials(name);
    let (all, safe) = (ctx.viewport_rect(), ctx.content_rect());
    egui::Area::new(egui::Id::new("call-demo")).order(egui::Order::Middle).fixed_pos(all.min).show(ctx, |ui| {
        egui::Painter::new(ctx.clone(), ui.layer_id(), all).rect_filled(all, 0., crate::chat_background(t));
        ui.allocate_rect(all, Sense::hover());
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(safe));
        let pictured = state.starts_with("-video");
        let whole = pictured && DEMO.with_borrow(|v| v.as_ref().map_or(state.ends_with("-full"), Video::is_full_screen));
        if !whole {
        egui::Panel::top("call-demo-header").exact_size(t.header).show_separator_line(false).frame(crate::bar(t)).show(&mut ui, |ui| crate::dir::scope(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(16.);
                let heading = crate::Heading { badge: Some((&initials, 0x4a7fb5)), pic: None, title: name, status: None, status_short: None };
                crate::head(ui, &heading, t, |ui| {
                    ui.add_space(12.);
                    crate::icons::button(ui, Icon::DotsThreeVertical, false, "");
                    crate::icons::button(ui, Icon::Info, false, "");
                    crate::icons::button(ui, Icon::MagnifyingGlass, false, "");
                    // No button while a call runs: the bar is the call.
                    if !matches!(phase, Some(Phase::Calling | Phase::Connecting | Phase::Talking { .. })) {
                        head_button(ui);
                    }
                });
            });
        }));
        }
        if let Some(phase) = phase {
            bar(&mut ui, &Bar { name, phase, camera: Some(Camera::On), flip: crate::mobile::touch(), group: false, share: (!crate::mobile::touch()).then_some(if state == "-sharing" { Share::On } else { Share::Off }), speaker: crate::mobile::touch().then_some(state == "-video") }, t);
        }
        if pictured {
            DEMO.with_borrow_mut(|video| video.get_or_insert_with(|| Video::made_up(ctx, state)).draw(&mut ui, name, t));
            if whole {
                return;
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 10))).show(&mut ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.;
            if state.starts_with("-rows") {
                return crate::timeline::demo_call_rows(ui, state, t);
            }
            for (outgoing, text) in [(false, "Ciao, ci sentiamo dopo pranzo?"), (true, "Va bene, ti chiamo io"), (false, "Perfetto")] {
                ui.with_layout(egui::Layout::top_down(if outgoing { egui::Align::Max } else { egui::Align::Min }), |ui| {
                    egui::Frame::NONE.fill(rgb(if outgoing { t.outgoing } else { t.surface })).corner_radius(14).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text).color(rgb(t.text))).selectable(false));
                    });
                });
            }
        });
    });
    if phase.is_none() && !state.starts_with("-rows") {
        ring(ctx, &Ring { name, picture: &Avatar::Missing, initials: &initials, color: 0x4a7fb5 }, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton};

    fn context() -> egui::Context {
        let ctx = crate::icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        ctx
    }

    fn frame(ctx: &egui::Context, size: egui::Vec2, events: Vec<Event>, draw: impl FnMut(&mut egui::Ui)) -> egui::FullOutput {
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), events, ..Default::default() }, draw);
        out.textures_delta.clear();
        out
    }

    fn click(at: egui::Pos2) -> [Vec<Event>; 4] {
        let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        [vec![Event::PointerMoved(at)], vec![button(true)], vec![button(false)], vec![]]
    }

    /// Taps along the middle of the bar from its start to its end and collects what it answered.
    fn presses(width: f32, phase: Phase, camera: Option<Camera>) -> Vec<Press> {
        let ctx = context();
        let mut seen = Vec::new();
        for i in 0..(width as usize / 10) {
            for events in click(pos2(5. + 10. * i as f32, 28.)) {
                frame(&ctx, vec2(width, 500.), events, |ui| {
                    if let Some(p) = bar(ui, &Bar { name: "Anna", phase, camera, flip: false, group: false, share: None, speaker: None }, &matrix_desktop::DARK)
                        && seen.last() != Some(&p)
                    {
                        seen.push(p);
                    }
                });
            }
        }
        seen
    }

    #[test]
    fn each_state_of_the_bar_has_its_own_buttons_and_no_other() {
        use Phase::*;
        for (touch, width) in [(false, 1280.), (true, 436.), (true, 291.)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            for (phase, want) in [
                (Calling, vec![Press::End]),
                (Connecting, vec![Press::End]),
                (Talking { secs: 5, muted: false, unreachable: false }, vec![Press::Mute(true), Press::End]),
                (Talking { secs: 5, muted: true, unreachable: false }, vec![Press::Mute(false), Press::End]),
                (Failed(CallError::Media), vec![Press::Retry, Press::Dismiss]),
                (Failed(CallError::NoTransport), vec![Press::Retry, Press::Dismiss]),
            ] {
                assert_eq!(presses(width, phase, None), want, "touch {touch} width {width} {phase:?}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// Every text painted in one frame.
    fn texts(size: egui::Vec2, mut draw: impl FnMut(&mut egui::Ui)) -> Vec<String> {
        let ctx = context();
        let mut out = vec![];
        for _ in 0..3 {
            let full = frame(&ctx, size, vec![], &mut draw);
            out = full.shapes.iter().filter_map(|s| if let egui::epaint::Shape::Text(t) = &s.shape { Some(t.galley.text().to_owned()) } else { None }).collect();
        }
        out
    }

    #[test]
    fn before_the_list_is_there_the_call_is_named_after_who_rang_not_after_the_app() {
        assert_eq!(name(None, "Anna"), "Anna");
        assert_eq!(name(Some("Parish"), "Anna"), "Parish");
        assert_ne!(name(None, ""), "Gnobbi");
    }

    #[test]
    fn the_bar_shows_the_name_and_one_line_of_state() {
        use Phase::*;
        for (phase, line) in [
            (Calling, i18n::t("Calling…").to_owned()),
            (Connecting, i18n::t("Connecting…").to_owned()),
            (Talking { secs: 312, muted: false, unreachable: false }, "05:12".to_owned()),
            (Talking { secs: 312, muted: true, unreachable: true }, format!("{} · {}", i18n::t("Microphone off"), i18n::t("Someone can't be reached"))),
            (Talking { secs: 3912, muted: true, unreachable: false }, format!("{} · 1:05:12", i18n::t("Microphone off"))),
            (Failed(CallError::Keys), i18n::t("Call failed").to_owned()),
            (Failed(CallError::Audio), i18n::t("Audio unavailable").to_owned()),
            (Failed(CallError::Unreachable), i18n::t("Call server unreachable").to_owned()),
            (Failed(CallError::ServerUnsupported), i18n::t("Calls are not available on this server").to_owned()),
        ] {
            let seen = texts(vec2(436., 500.), |ui| {
                bar(ui, &Bar { name: "Anna", phase, camera: None, flip: false, group: false, share: None, speaker: None }, &matrix_desktop::DARK);
            });
            // Name, state, and the word of «Retry» after a failure: nothing explains anything.
            let words: Vec<_> = seen.iter().filter(|s| s.chars().count() > 1).collect();
            assert!(seen.contains(&"Anna".to_owned()) && seen.contains(&line), "{phase:?}: {seen:?}");
            assert_eq!(words.len(), if matches!(phase, Failed(_)) { 3 } else { 2 }, "{phase:?}: {seen:?}");
        }
    }

    #[test]
    fn on_a_phone_the_refused_microphone_takes_one_line() {
        use matrix_desktop::i18n::{Preference, apply};
        crate::mobile::FORCE_TOUCH.set(true);
        for lang in ["it", "en"] {
            apply(Preference::Fixed(lang), None);
            let ctx = context();
            let mut rows = 0;
            for _ in 0..3 {
                let full = frame(&ctx, vec2(402., 800.), vec![], |ui| {
                    bar(ui, &Bar { name: "Anna", phase: Phase::Failed(CallError::MicrophoneDenied), camera: Some(Camera::Off), flip: false, group: false, share: None, speaker: None }, &matrix_desktop::DARK);
                });
                let found = |text: &str| full.shapes.iter().find_map(|s| if let egui::epaint::Shape::Text(t) = &s.shape { (t.galley.text() == text).then(|| t.galley.rows.len()) } else { None });
                assert!(found(i18n::t("Retry")).is_some(), "{lang}: «Retry» is a word");
                rows = found(error_line(CallError::MicrophoneDenied)).unwrap_or(0);
            }
            assert_eq!(rows, 1, "{lang}");
        }
        apply(Preference::Fixed("en"), None);
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn on_the_narrowest_phone_the_buttons_keep_their_size_and_a_long_name_stays_on_one_line() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = context();
        let screen = vec2(291., 500.);
        let name = "Maria Antonietta Degli Esposti Venturini";
        for phase in [Phase::Talking { secs: 3912, muted: true, unreachable: false }, Phase::Failed(CallError::ServerUnsupported), Phase::Calling] {
            let mut rows = 0;
            for _ in 0..3 {
                let full = frame(&ctx, screen, vec![], |ui| {
                    bar(ui, &Bar { name, phase, camera: Some(Camera::Off), flip: false, group: false, share: None, speaker: None }, &matrix_desktop::DARK);
                    let bounds = Rect::from_min_size(egui::Pos2::ZERO, screen).shrink2(vec2(PAD - 0.5, 0.));
                    crate::icons::assert_no_overlap(ui.ctx(), ui.layer_id(), bounds);
                    let rects = crate::icons::interactive_rects(ui.ctx(), ui.layer_id());
                    let buttons = match phase { Phase::Calling => 1, Phase::Talking { .. } => 3, _ => 2 };
                    assert_eq!(rects.len(), buttons, "{phase:?}");
                    assert!(rects.iter().all(|r| r.height() == crate::metrics::button() && r.width() >= crate::metrics::button()), "{phase:?}: {rects:?}");
                    assert!(rects.windows(2).all(|w| (w[0].left() - w[1].right()).abs() >= crate::metrics::get().gap), "{phase:?}: {rects:?}");
                });
                rows = full.shapes.iter().find_map(|s| if let egui::epaint::Shape::Text(t) = &s.shape { t.galley.text().starts_with("Maria").then(|| t.galley.rows.len()) } else { None }).unwrap_or(0);
            }
            assert_eq!(rows, 1, "{phase:?}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn the_speaker_button_says_its_state_and_is_not_there_without_a_route() {
        let talking = Phase::Talking { secs: 5, muted: false, unreachable: false };
        for width in [436., 291.] {
            crate::mobile::FORCE_TOUCH.set(true);
            for (speaker, label, on) in [(Some(false), "Turn speaker on", true), (Some(true), "Turn speaker off", false)] {
                for phase in [Phase::Calling, Phase::Connecting, talking] {
                    let ctx = context();
                    ctx.enable_accesskit();
                    let mut seen = Vec::new();
                    let mut said = false;
                    let size = vec2(width, 500.);
                    // Every button may sit on a second row of a narrow bar.
                    for (y, i) in [28., 80., 100.].into_iter().flat_map(|y| (0..(width as usize / 10)).map(move |i| (y, i))) {
                        for events in click(pos2(5. + 10. * i as f32, y)) {
                            let out = frame(&ctx, size, events, |ui| {
                                let b = Bar { name: "Anna", phase, camera: Some(Camera::On), flip: true, group: false, share: None, speaker };
                                if let Some(p @ Press::Speaker(_)) = bar(ui, &b, &matrix_desktop::DARK) {
                                    seen.push(p);
                                }
                                crate::icons::assert_no_overlap(ui.ctx(), ui.layer_id(), Rect::from_min_size(egui::Pos2::ZERO, size));
                            });
                            said |= out.platform_output.accesskit_update.is_some_and(|u| u.nodes.iter().any(|(_, n)| n.label() == Some(i18n::t(label))));
                        }
                    }
                    assert!(said && seen.contains(&Press::Speaker(on)), "{width} {phase:?} {speaker:?}: {said} {seen:?}");
                }
            }
            let ctx = context();
            for _ in 0..2 {
                frame(&ctx, vec2(width, 500.), vec![], |ui| {
                    bar(ui, &Bar { name: "Anna", phase: talking, camera: None, flip: false, group: false, share: None, speaker: None }, &matrix_desktop::DARK);
                });
            }
            assert!(ctx.read_response(egui::Id::new("call-bar-speaker")).is_none(), "desktop");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn the_switch_button_shows_only_on_a_phone_with_the_camera_on() {
        let talking = Phase::Talking { secs: 5, muted: false, unreachable: false };
        for (flip, camera, shown) in [(true, Camera::On, true), (true, Camera::Off, false), (false, Camera::On, false)] {
            let ctx = crate::icons::test_context();
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(Default::default(), egui::vec2(436., 700.))), ..Default::default() }, |ui| {
                bar(ui, &Bar { name: "Anna", phase: talking, camera: Some(camera), flip, group: false, share: None, speaker: None }, &matrix_desktop::DARK);
            });
            assert_eq!(ctx.read_response(egui::Id::new("call-bar-flip")).is_some(), shown, "{flip} {camera:?}");
            out.textures_delta.clear();
        }
    }

    #[test]
    fn the_camera_button_asks_for_the_other_state() {
        let talking = Phase::Talking { secs: 5, muted: false, unreachable: false };
        for (touch, width) in [(false, 1280.), (true, 436.), (true, 291.)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            for (camera, on) in [(Camera::Off, true), (Camera::Failed, true), (Camera::On, false)] {
                assert_eq!(presses(width, talking, Some(camera)), [Press::Camera(on), Press::Mute(true), Press::End], "{width} {camera:?}");
            }
        }
        crate::mobile::FORCE_TOUCH.set(false);
        let failed = texts(vec2(436., 500.), |ui| {
            bar(ui, &Bar { name: "Anna", phase: talking, camera: Some(Camera::Failed), flip: false, group: false, share: None, speaker: None }, &matrix_desktop::DARK);
        });
        assert!(failed.contains(&i18n::t("Camera not available").to_owned()), "{failed:?}");
    }

    #[test]
    fn the_video_leaves_the_chat_its_room_and_ours_sits_in_a_corner() {
        let ctx = context();
        let picture = |width: usize, height: usize| Some(Some(Picture { width, height, rgba: vec![255; width * height * 4] }));
        let mut video = Video::default();
        for size in [vec2(1280., 800.), vec2(436., 860.), vec2(436., 420.)] {
            upload(&ctx, "r", &mut video.remote, picture(64, 48));
            upload(&ctx, "o", &mut video.own, picture(64, 48));
            let mut left = 0.;
            let [mut remote, mut own] = [Rect::NOTHING; 2];
            for _ in 0..2 {
                frame(&ctx, size, vec![], |ui| {
                    video.draw(ui, "Anna", &matrix_desktop::DARK);
                    left = ui.available_height();
                    let at = |id: &str| ui.ctx().read_response(egui::Id::new(id)).map_or(Rect::NOTHING, |r| r.rect);
                    (remote, own) = (at("call-video-remote"), at("call-video-own"));
                });
            }
            assert!(left >= size.y * 0.54, "{size:?} {left}");
            assert!(Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(remote), "{size:?} {remote:?}");
            let panel = Rect::from_min_size(egui::Pos2::ZERO, vec2(size.x, size.y - left));
            assert!(panel.contains_rect(own) && own.width() < remote.width() / 2., "{size:?} {panel:?} {remote:?} {own:?}");
        }
        upload(&ctx, "r", &mut video.remote, Some(None));
        upload(&ctx, "o", &mut video.own, Some(None));
        let mut left = 0.;
        frame(&ctx, vec2(436., 860.), vec![], |ui| {
            video.draw(ui, "Anna", &matrix_desktop::DARK);
            left = ui.available_height();
        });
        assert!(left > 850., "no picture, no panel: {left}");
    }

    fn rung(width: f32, at: impl Fn(&Drawn) -> egui::Pos2) -> (Drawn, Option<Answer>) {
        let ctx = context();
        let who = Ring { name: "Anna", picture: &Avatar::Missing, initials: "AN", color: 0 };
        let size = vec2(width, 800.);
        let mut last = Drawn { answer: None, buttons: [Rect::NOTHING; 2], card: Rect::NOTHING };
        let mut answer = None;
        for _ in 0..3 {
            frame(&ctx, size, vec![], |ui| last = ring(ui.ctx(), &who, &matrix_desktop::DARK));
        }
        for events in click(at(&last)) {
            frame(&ctx, size, events, |ui| last = ring(ui.ctx(), &who, &matrix_desktop::DARK));
            answer = answer.or(last.answer);
        }
        (last, answer)
    }

    #[test]
    fn an_incoming_call_has_two_equal_buttons_that_decline_and_answer() {
        for (touch, width) in [(false, 1280.), (true, 436.), (true, 291.)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let (d, answer) = rung(width, |d| d.buttons[0].center());
            let [no, yes] = d.buttons;
            assert_eq!(answer, Some(Answer::Decline), "{width}");
            assert_eq!(rung(width, |d| d.buttons[1].center()).1, Some(Answer::Accept), "{width}");
            assert_eq!(rung(width, |d| pos2(d.card.center().x, d.card.top() + 20.)).1, None, "the card itself answers nothing");
            assert_eq!((no.size(), no.height()), (yes.size(), crate::metrics::button()), "{width}");
            assert!(yes.left() - no.right() >= crate::metrics::get().gap && no.left() < yes.left(), "{width}: {no:?} {yes:?}");
            let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 800.));
            assert!(screen.shrink(7.5).contains_rect(d.card) && d.card.width() <= CARD, "{width}: {:?}", d.card);
            assert!((d.card.center().x - screen.center().x).abs() <= 1. && d.card.top() <= 16., "{width}: {:?}", d.card);
            assert!(d.card.shrink(CARD_PAD).contains_rect(no.union(yes)), "{width}: {:?} in {:?}", no.union(yes), d.card);
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    /// The recovery-key offer and the like are modals above the windows: a call must still be answerable.
    #[test]
    fn a_call_rings_above_an_open_dialog() {
        for (touch, width) in [(false, 1280.), (true, 436.)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let ctx = context();
            let who = Ring { name: "Anna", picture: &Avatar::Missing, initials: "AN", color: 0 };
            let mut last = Drawn { answer: None, buttons: [Rect::NOTHING; 2], card: Rect::NOTHING };
            let mut answer = None;
            let mut draw = |events| {
                frame(&ctx, vec2(width, 800.), events, |ui| {
                    crate::dialog::show(ui.ctx(), "offer", "Recovery key", egui::Order::Tooltip, true, |_| {});
                    last = ring(ui.ctx(), &who, &matrix_desktop::DARK);
                    answer = answer.or(last.answer);
                });
                last.buttons[1].center()
            };
            let mut yes = draw(vec![]);
            for _ in 0..2 {
                yes = draw(vec![]);
            }
            for events in click(yes) {
                draw(events);
            }
            assert_eq!(answer, Some(Answer::Accept), "{width}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn a_failure_keeps_room_for_its_line_when_the_word_of_retry_would_take_it() {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = context();
        let mut text = Rect::NOTHING;
        for _ in 0..2 {
            frame(&ctx, vec2(260., 500.), vec![], |ui| {
                bar(ui, &Bar { name: "Anna", phase: Phase::Failed(CallError::Media), camera: None, flip: false, group: false, share: None, speaker: None }, &matrix_desktop::DARK);
                text = ui.ctx().read_response(egui::Id::new("call-bar-text")).map_or(Rect::NOTHING, |r| r.rect);
                assert_eq!(crate::icons::interactive_rects(ui.ctx(), ui.layer_id()).len(), 2);
            });
        }
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(text.width() >= 100., "{text:?}");
        assert_eq!(presses(260., Phase::Failed(CallError::Media), None), [Press::Retry, Press::Dismiss]);
    }

    #[test]
    fn sharing_can_be_stopped_at_every_width_and_has_no_button_where_it_cannot_be_done() {
        let talking = Phase::Talking { secs: 5, muted: false, unreachable: false };
        for width in [1280., 436., 291.] {
            for (share, on) in [(Share::Off, true), (Share::Picking, false), (Share::On, false), (Share::NotStarted, true), (Share::Ended, true)] {
                let ctx = context();
                let mut seen = Vec::new();
                for i in 0..(width as usize / 10) {
                    for events in click(pos2(5. + 10. * i as f32, 28.)) {
                        frame(&ctx, vec2(width, 500.), events, |ui| {
                            let b = Bar { name: "Anna", phase: talking, camera: Some(Camera::Off), flip: false, group: false, share: Some(share), speaker: None };
                            if let Some(p) = bar(ui, &b, &matrix_desktop::DARK)
                                && seen.last() != Some(&p)
                            {
                                seen.push(p);
                            }
                            crate::icons::assert_no_overlap(ui.ctx(), ui.layer_id(), Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 500.)));
                        });
                    }
                }
                assert!(seen.contains(&Press::Share(on)), "{width} {share:?}: {seen:?}");
                assert_eq!(seen.len(), 4, "{width} {share:?}: {seen:?}");
            }
        }
    }

    #[test]
    fn the_bar_says_what_happens_to_the_share() {
        let talking = Phase::Talking { secs: 5, muted: false, unreachable: false };
        for (share, line) in [(Share::On, "You're sharing your screen"), (Share::NotStarted, "Screen not shared"), (Share::Ended, "Sharing ended")] {
            let seen = texts(vec2(1280., 500.), |ui| {
                bar(ui, &Bar { name: "Anna", phase: talking, camera: None, flip: false, group: false, share: Some(share), speaker: None }, &matrix_desktop::DARK);
            });
            assert!(seen.contains(&i18n::t(line).to_owned()), "{share:?}: {seen:?}");
            // On a wide bar «Stop» is a word, not only an icon.
            assert_eq!(seen.contains(&i18n::t("Stop").to_owned()), share == Share::On, "{share:?}: {seen:?}");
        }
    }

    #[test]
    fn a_shared_screen_is_large_and_a_tap_gives_it_the_whole_area() {
        let ctx = context();
        let picture = || Some(Some(Picture { width: 160, height: 90, rgba: vec![255; 160 * 90 * 4] }));
        let mut video = Video::default();
        upload(&ctx, "s", &mut video.share, picture());
        upload(&ctx, "r", &mut video.remote, picture());
        upload(&ctx, "o", &mut video.own, picture());
        let size = vec2(436., 860.);
        let mut draw = |events| {
            let mut seen = (0., [Rect::NOTHING; 3]);
            for events in [events, vec![]] {
                frame(&ctx, size, events, |ui| {
                    video.draw(ui, "Anna", &matrix_desktop::DARK);
                    let at = |id: &str| ui.ctx().read_response(egui::Id::new(id)).map_or(Rect::NOTHING, |r| r.rect);
                    seen = (ui.available_height(), ["call-video-share", "call-video-remote", "call-video-own"].map(at));
                });
            }
            seen
        };
        let (left, [share, remote, own]) = draw(vec![]);
        assert!(left >= size.y * 0.54, "{left}");
        assert!(share.width() > 2. * remote.width() && share.width() > 2. * own.width() && !remote.intersects(own), "{share:?} {remote:?} {own:?}");
        for events in click(share.center()) {
            draw(events);
        }
        let (left, [full, ..]) = draw(vec![]);
        assert!(left < 1. && full.width() >= size.x - 1., "{left} {full:?}");
        let escape = Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let (left, _) = draw(vec![escape]);
        assert!(left >= size.y * 0.54, "back to the chat: {left}");
    }

    const FULL: &str = "call-video-full";

    /// One frame of the video in a window that says it is (not) in full screen; what was asked of the window.
    fn video_frame(ctx: &egui::Context, video: &mut Video, size: egui::Vec2, window_full: bool, events: Vec<Event>) -> (Vec<egui::ViewportCommand>, f32) {
        let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), events, ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().fullscreen = Some(window_full);
        let mut left = 0.;
        let mut out = ctx.run_ui(input, |ui| {
            video.draw(ui, "Anna", &matrix_desktop::DARK);
            left = ui.available_height();
        });
        out.textures_delta.clear();
        let asked = out.viewport_output.remove(&egui::ViewportId::ROOT).map_or_else(Vec::new, |v| v.commands);
        (asked.into_iter().filter(|c| matches!(c, egui::ViewportCommand::Fullscreen(_))).collect(), left)
    }

    /// Clicks the full screen button of the video.
    fn press_full(ctx: &egui::Context, video: &mut Video, size: egui::Vec2, window_full: bool) -> Vec<egui::ViewportCommand> {
        let mut asked = vec![];
        for _ in 0..2 {
            asked.extend(video_frame(ctx, video, size, window_full, vec![]).0);
        }
        let at = ctx.read_response(egui::Id::new(FULL)).expect("the full screen button").rect;
        assert!(at.width() >= crate::metrics::button() && Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(at), "{at:?}");
        for events in click(at.center()) {
            asked.extend(video_frame(ctx, video, size, window_full, events).0);
        }
        asked
    }

    fn key(key: egui::Key) -> Vec<Event> {
        vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]
    }

    fn watched(ctx: &egui::Context) -> Video {
        let mut video = Video::default();
        video.test_picture(ctx);
        video
    }

    #[test]
    fn the_button_takes_the_whole_screen_and_gives_it_back() {
        use egui::ViewportCommand::Fullscreen;
        for (touch, size) in [(false, vec2(1280., 800.)), (true, vec2(436., 860.)), (true, vec2(860., 436.)), (true, vec2(291., 420.))] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let ctx = context();
            let mut video = watched(&ctx);
            let asked = press_full(&ctx, &mut video, size, false);
            assert!(video.is_full_screen(), "{size:?}");
            // A phone's window has the screen already.
            assert_eq!(asked, if touch { vec![] } else { vec![Fullscreen(true)] });
            assert!(video_frame(&ctx, &mut video, size, true, vec![]).1 < 1., "the video has all the area");
            let asked = press_full(&ctx, &mut video, size, true);
            assert!(!video.is_full_screen(), "{size:?}");
            assert_eq!(asked, if touch { vec![] } else { vec![Fullscreen(false)] });
            assert!(video_frame(&ctx, &mut video, size, false, vec![]).1 >= size.y * 0.54);
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn escape_and_back_leave_the_full_screen_and_the_window_is_as_before() {
        use egui::ViewportCommand::Fullscreen;
        for (touch, out, was_full) in [(false, egui::Key::Escape, false), (false, egui::Key::Escape, true), (true, egui::Key::BrowserBack, false)] {
            crate::mobile::FORCE_TOUCH.set(touch);
            let ctx = context();
            let mut video = watched(&ctx);
            let size = vec2(860., 436.);
            press_full(&ctx, &mut video, size, was_full);
            assert!(video.is_full_screen());
            let (asked, _) = video_frame(&ctx, &mut video, size, true, key(out));
            assert!(!video.is_full_screen(), "{out:?}");
            assert_eq!(asked, if touch { vec![] } else { vec![Fullscreen(was_full)] });
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }

    #[test]
    fn the_end_of_the_call_puts_the_window_back() {
        use egui::ViewportCommand::Fullscreen;
        let talking = Phase::Talking { secs: 5, muted: false, unreachable: false };
        for ended in [None, Some(Phase::Failed(CallError::Media))] {
            let ctx = context();
            let mut video = watched(&ctx);
            let size = vec2(1280., 800.);
            press_full(&ctx, &mut video, size, false);
            for live in [Phase::Calling, Phase::Connecting, talking] {
                assert!(video.keeps_full_screen(Some(live)), "{live:?}");
            }
            assert!(!video.keeps_full_screen(ended), "{ended:?}");
            assert!(!video.is_full_screen());
            assert_eq!(video_frame(&ctx, &mut video, size, true, vec![]).0, [Fullscreen(false)]);
        }
    }

    #[test]
    fn in_full_screen_the_button_stays_when_the_pictures_stop() {
        let ctx = context();
        let mut video = watched(&ctx);
        let size = vec2(1280., 800.);
        press_full(&ctx, &mut video, size, false);
        upload(&ctx, "r", &mut video.remote, Some(None));
        press_full(&ctx, &mut video, size, true);
        assert!(!video.is_full_screen());
    }

    #[test]
    fn a_shared_screen_goes_full_screen_too() {
        let ctx = context();
        let mut video = Video::default();
        upload(&ctx, "s", &mut video.share, Some(Some(Picture { width: 160, height: 90, rgba: vec![255; 160 * 90 * 4] })));
        press_full(&ctx, &mut video, vec2(1280., 800.), false);
        assert!(video.is_full_screen());
    }

    #[test]
    fn a_tap_on_the_shared_screen_in_full_screen_does_not_change_the_view_behind() {
        let ctx = context();
        let mut video = Video::default();
        upload(&ctx, "s", &mut video.share, Some(Some(Picture { width: 160, height: 90, rgba: vec![255; 160 * 90 * 4] })));
        let size = vec2(1280., 800.);
        press_full(&ctx, &mut video, size, false);
        for events in click(pos2(640., 400.)) {
            video_frame(&ctx, &mut video, size, true, events);
        }
        video_frame(&ctx, &mut video, size, true, key(egui::Key::Escape));
        assert!(!video.is_full_screen());
        let left = video_frame(&ctx, &mut video, size, false, vec![]).1;
        assert!(left >= size.y * 0.54, "back to the chat: {left}");
    }

    #[test]
    fn the_clock_counts_minutes_and_shows_hours_only_when_there_are() {
        assert_eq!([clock(0), clock(59), clock(312), clock(3599), clock(3912)], ["00:00", "00:59", "05:12", "59:59", "1:05:12"]);
    }
}
