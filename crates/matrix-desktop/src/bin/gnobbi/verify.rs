//! The verification dialog: the method choice («Scan the code», «Show the code», «Compare emoji»), the code, the camera, the
//! confirmations and the outcome. Look only: the caller fills a `Step` and gets the pressed `Press` back.
use crate::icons::{self, Icon};
use crate::list::rgb;
use eframe::egui::{self, Color32, CornerRadius, Rect, RichText, Stroke, Vec2};
use matrix_desktop::{DesignTokens, i18n};

/// A QR code as `side` × `side` modules in row order, true = dark; the quiet zone is added by the painter.
pub struct Qr {
    pub side: usize,
    pub dark: Vec<bool>,
}

pub enum Step<'a> {
    /// A spinner and what is being waited for, if there is something to say.
    Waiting(Option<&'a str>),
    /// «In attesa di <name>» under the title, the device ID on its own line below it; `recovery`: «Usa la chiave di recupero» next to «Annulla».
    WaitingFor { text: &'a str, detail: Option<&'a str>, icon: Option<Icon>, recovery: bool },
    /// The peer asks: «Accept», «Decline».
    Request,
    /// `qr` false: the other device has no QR, only the emoji are offered. `camera` false: nothing to scan with.
    Choose { qr: bool, camera: bool },
    Show { qr: &'a Qr, camera: bool },
    /// The camera picture (none until the first frame) under the viewfinder; `show`: this device can show its code instead.
    Scan { frame: Option<egui::TextureId>, show: bool },
    /// Our code was read: the user confirms that the other device says so.
    Scanned,
    Emoji(&'a [(String, String)]),
    Decimals((u16, u16, u16)),
    /// «Cancel the verification?»
    Leave,
    Done,
    /// One line of error; `emoji`: the emoji comparison can still be tried.
    Failed { text: &'a str, emoji: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press {
    Accept,
    Decline,
    Scan,
    Show,
    Emoji,
    Match,
    NoMatch,
    Yes,
    No,
    Cancel,
    UseRecoveryKey,
    Ok,
    /// Esc.
    Close,
}

/// Width of the card's content; the code and the camera are squares of this side.
const WIDTH: f32 = 320.;

/// A method button is never lower than this (the desktop's 32 is too thin for the dialog's main choices).
const METHOD_HEIGHT: f32 = 40.;
/// An emoji of the comparison and the box it sits in.
const EMOJI_SIZE: f32 = 30.;
const EMOJI_HEIGHT: f32 = 40.;
const DECIMAL_SIZE: f32 = 28.;

/// The dialog alone. `peer` («user · device») goes under the title when not empty.
pub fn body(ctx: &egui::Context, peer: &str, step: &Step, t: &DesignTokens) -> Option<Press> {
    let mut press = None;
    let id = egui::Id::new("verify-dialog");
    let area = egui::Modal::default_area(id).order(egui::Order::Tooltip);
    let modal = egui::Modal::new(id).area(area).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(16)).show(ctx, |ui| crate::dir::scope(ui, |ui| {
        let width = crate::dir::fit(ui, WIDTH + 20.) - 20.;
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 12.;
        let m = crate::metrics::get();
        // The code and the camera give way on a short screen (large text on a phone): the buttons under them stay in view.
        let side = width.min(WIDTH).min((ui.ctx().content_rect().height() - 260.).max(160.));
        let title = match step {
            Step::Request => i18n::t("Verification request"),
            Step::Leave => i18n::t("Cancel the verification?"),
            Step::Scanned => i18n::t("Did the other device read the code?"),
            _ => i18n::t("Verification"),
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            ui.heading(title);
            if let Step::WaitingFor { text, detail, icon, .. } = step {
                ui.horizontal(|ui| {
                    if let Some(icon) = icon {
                        ui.label(icons::rich(*icon, false, m.secondary).color(rgb(t.secondary)));
                    }
                    ui.add(egui::Label::new(RichText::new(*text).size(m.secondary).color(rgb(t.secondary))).wrap());
                });
                if let Some(detail) = detail {
                    ui.add(egui::Label::new(RichText::new(*detail).size(m.secondary * 0.85).color(rgb(t.secondary))).wrap());
                }
            } else if !peer.is_empty() {
                ui.add(egui::Label::new(RichText::new(peer).size(m.secondary).color(rgb(t.secondary))).truncate());
            }
        });
        let mut add = |p: Option<Press>| press = press.or(p);
        match step {
            Step::Waiting(what) => {
                ui.vertical_centered(|ui| {
                    ui.add_space(12.);
                    ui.add(egui::Spinner::new().size(28.));
                    if let Some(what) = what {
                        ui.label(*what);
                    }
                    ui.add_space(4.);
                });
                add(row(ui, None, (i18n::t("Cancel"), Press::Cancel), t));
            }
            Step::WaitingFor { recovery, .. } => {
                ui.vertical_centered(|ui| {
                    ui.add_space(12.);
                    ui.add(egui::Spinner::new().size(28.));
                    ui.add_space(4.);
                });
                let primary = recovery.then(|| (i18n::t("Use the recovery key"), Press::UseRecoveryKey));
                add(row(ui, primary, (i18n::t("Cancel"), Press::Cancel), t));
            }
            Step::Request => add(row(ui, Some((i18n::t("Accept"), Press::Accept)), (i18n::t("Decline"), Press::Decline), t)),
            Step::Choose { qr, camera } => {
                // The first one is the accent button: the camera on a phone, the code on a desktop (it seldom has a camera).
                let mut first = true;
                for way in ways(*qr, *camera) {
                    add(method(ui, way, std::mem::take(&mut first), t));
                }
                add(row(ui, None, (i18n::t("Cancel"), Press::Cancel), t));
            }
            Step::Show { qr, camera } => {
                code(ui, side, qr);
                for way in ways(false, *camera) {
                    add(method(ui, way, false, t));
                }
                add(row(ui, None, (i18n::t("Cancel"), Press::Cancel), t));
            }
            Step::Scan { frame, show } => {
                camera(ui, side, *frame);
                for way in ways(*show, false) {
                    add(method(ui, way, false, t));
                }
                add(row(ui, None, (i18n::t("Cancel"), Press::Cancel), t));
            }
            Step::Scanned => add(row(ui, Some((i18n::t("Yes"), Press::Yes)), (i18n::t("No"), Press::No), t)),
            Step::Emoji(list) => {
                // The Matrix spec's names, the same the other device reads.
                let names: Vec<&str> = list.iter().map(|(_, name)| i18n::t_ctx("emoji", name)).collect();
                // Four to a row, each row centred; fewer when the longest name would be cut.
                let font = egui::FontId::proportional(m.secondary);
                let widest = names.iter().map(|n| ui.painter().layout_no_wrap((*n).to_owned(), font.clone(), Color32::WHITE).size().x).fold(0., f32::max);
                let per_row = (2..=4).rev().find(|n| widest <= width / *n as f32).unwrap_or(2);
                let cell = Vec2::new(width / per_row as f32, EMOJI_HEIGHT + m.secondary * 1.6);
                for (line, names) in list.chunks(per_row).zip(names.chunks(per_row)) {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(width, cell.y), egui::Sense::hover());
                    let x0 = r.center().x - cell.x * line.len() as f32 / 2.;
                    for (i, ((symbol, _), name)) in line.iter().zip(names).enumerate() {
                        // Mirrored with the interface: the order the other device shows is the reading order.
                        let c = crate::dir::flip(r, Rect::from_min_size(egui::pos2(x0 + cell.x * i as f32, r.top()), cell));
                        ui.put(Rect::from_min_max(c.min, egui::pos2(c.max.x, c.top() + EMOJI_HEIGHT)), egui::Label::new(RichText::new(symbol).size(EMOJI_SIZE)));
                        ui.put(Rect::from_min_max(egui::pos2(c.min.x, c.top() + EMOJI_HEIGHT), c.max), egui::Label::new(RichText::new(*name).size(m.secondary).color(rgb(t.secondary))).truncate());
                    }
                }
                add(row(ui, Some((i18n::t("They match"), Press::Match)), (i18n::t("They don't match"), Press::NoMatch), t));
            }
            Step::Decimals((a, b, c)) => {
                // Three equal cells: the code never breaks into two lines.
                let (r, _) = ui.allocate_exact_size(Vec2::new(width, DECIMAL_SIZE * 1.6), egui::Sense::hover());
                let cell = Vec2::new(width / 3., r.height());
                for (i, n) in [a, b, c].into_iter().enumerate() {
                    let at = crate::dir::flip(r, Rect::from_min_size(egui::pos2(r.left() + cell.x * i as f32, r.top()), cell));
                    ui.put(at, egui::Label::new(RichText::new(n.to_string()).size(DECIMAL_SIZE).monospace()).extend());
                }
                add(row(ui, Some((i18n::t("They match"), Press::Match)), (i18n::t("They don't match"), Press::NoMatch), t));
            }
            Step::Leave => add(row(ui, Some((i18n::t("Yes"), Press::Yes)), (i18n::t("No"), Press::No), t)),
            Step::Done => {
                outcome(ui, Icon::ShieldCheck, rgb(t.accent), i18n::t("Verified"));
                add(row(ui, Some(("OK", Press::Ok)), ("", Press::Ok), t));
            }
            Step::Failed { text, emoji } => {
                outcome(ui, Icon::WarningCircle, rgb(t.error), text);
                if *emoji {
                    add(method(ui, Press::Emoji, false, t));
                }
                add(row(ui, None, ("OK", Press::Ok), t));
            }
        }
    }));
    // Esc closes; a click outside does not (a stray tap would cancel the flow on both devices).
    if modal.should_close() && !modal.backdrop_response.clicked() {
        press = Some(Press::Close);
    }
    press
}

/// The methods on offer, in the order of the device: «Scan» first on a phone, «Show» first elsewhere; the emoji always last.
fn ways(show: bool, scan: bool) -> Vec<Press> {
    let mut list = Vec::new();
    if show { list.push(Press::Show); }
    if scan { list.push(Press::Scan); }
    if crate::mobile::touch() { list.reverse(); }
    list.push(Press::Emoji);
    list
}

/// One method as a full-width button with its icon; `primary` is the accent one.
fn method(ui: &mut egui::Ui, way: Press, primary: bool, t: &DesignTokens) -> Option<Press> {
    let (icon, label) = match way {
        Press::Scan => (Icon::Camera, i18n::t("Scan the code")),
        Press::Show => (Icon::QrCode, i18n::t("Show the code")),
        _ => (Icon::Smiley, i18n::t("Compare emoji")),
    };
    let size = Vec2::new(ui.available_width(), crate::metrics::button().max(METHOD_HEIGHT));
    ui.scope(|ui| {
        let mut button = egui::Button::new(icons::with_label(icon, label)).min_size(size);
        if primary {
            let w = &mut ui.visuals_mut().widgets;
            for w in [&mut w.inactive, &mut w.hovered, &mut w.active] {
                w.fg_stroke.color = rgb(t.on_accent);
            }
            button = button.fill(rgb(t.accent));
        }
        ui.add(button).clicked().then_some(way)
    }).inner
}

/// The closing row at the end edge: the accent button (if any) and the plain one before it. Two that do not fit side by side
/// (large text on a phone) are stacked at full width, the accent one first.
fn row(ui: &mut egui::Ui, primary: Option<(&str, Press)>, plain: (&str, Press), t: &DesignTokens) -> Option<Press> {
    let mut press = None;
    let (min, gap, pad) = (Vec2::new(96., crate::metrics::button()), ui.spacing().item_spacing.x, ui.spacing().button_padding.x * 2.);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let wide = |ui: &egui::Ui, label: &str| (ui.painter().layout_no_wrap(label.to_owned(), font.clone(), Color32::WHITE).size().x + pad).max(min.x);
    let stacked = primary.is_some_and(|(label, _)| wide(ui, label) + gap + wide(ui, plain.0) > ui.available_width());
    let size = if stacked { Vec2::new(ui.available_width(), min.y) } else { min };
    let mut buttons = |ui: &mut egui::Ui| {
        if let Some((label, p)) = primary
            && ui.add(egui::Button::new(RichText::new(label).color(rgb(t.on_accent))).fill(rgb(t.accent)).min_size(size)).clicked()
        {
            press = Some(p);
        }
        if !plain.0.is_empty() && ui.add(egui::Button::new(plain.0).min_size(size)).clicked() {
            press = Some(plain.1);
        }
    };
    if stacked { buttons(ui) } else { ui.with_layout(crate::dir::row_rev(egui::Align::Center), buttons); }
    press
}

/// A large icon and one line under it.
fn outcome(ui: &mut egui::Ui, icon: Icon, ink: Color32, text: &str) {
    ui.vertical_centered(|ui| {
        ui.add_space(8.);
        ui.label(icons::rich(icon, true, 56.).color(ink));
        ui.label(RichText::new(text).size(crate::metrics::get().body + 2.));
        ui.add_space(4.);
    });
}

/// The square of `side` points, centred, with a name for screen readers.
fn square(ui: &mut egui::Ui, side: f32, name: &'static str) -> Rect {
    let (slot, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), side), egui::Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, name));
    Rect::from_center_size(slot.center(), Vec2::splat(side))
}

/// The code: black on white in every theme (a scanner needs the contrast), four modules of quiet zone.
fn code(ui: &mut egui::Ui, side: f32, qr: &Qr) {
    let r = square(ui, side, i18n::t("QR code"));
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(12), Color32::WHITE);
    let unit = side / (qr.side + 8) as f32;
    for (y, line) in qr.dark.chunks(qr.side.max(1)).enumerate() {
        // One rectangle per run of dark modules: no hairlines between neighbours.
        let mut x = 0;
        while x < line.len() {
            let end = x + line[x..].iter().take_while(|d| **d).count();
            if end > x {
                let at = |x: usize, y: usize| r.min + Vec2::new((x + 4) as f32 * unit, (y + 4) as f32 * unit);
                p.rect_filled(Rect::from_min_max(at(x, y), at(end, y + 1)), 0, Color32::BLACK);
            }
            x = end + 1;
        }
    }
}

/// The camera picture (black until it arrives, with a spinner) and the viewfinder corners over it.
fn camera(ui: &mut egui::Ui, side: f32, frame: Option<egui::TextureId>) {
    let r = square(ui, side, i18n::t("Camera"));
    let p = ui.painter().with_clip_rect(r);
    p.rect_filled(r, CornerRadius::same(12), Color32::BLACK);
    match frame {
        Some(texture) => {
            egui::Image::new((texture, r.size())).corner_radius(12).paint_at(ui, r);
        }
        None => egui::Spinner::new().color(Color32::WHITE).paint_at(ui, Rect::from_center_size(r.center(), Vec2::splat(28.))),
    }
    let (inner, arm, stroke) = (r.shrink(side * 0.14), side * 0.1, Stroke::new(3., Color32::WHITE));
    for (corner, dx, dy) in [(inner.left_top(), 1., 1.), (inner.right_top(), -1., 1.), (inner.left_bottom(), 1., -1.), (inner.right_bottom(), -1., -1.)] {
        p.line(vec![corner + Vec2::new(arm * dx, 0.), corner, corner + Vec2::new(0., arm * dy)], stroke);
    }
}

fn platform_icon(platform: matrix_desktop::DevicePlatform) -> Option<Icon> {
    use matrix_desktop::DevicePlatform::*;
    match platform {
        Ios | Android => Some(Icon::DeviceMobile),
        Web => Some(Icon::Globe),
        Desktop => Some(Icon::Desktop),
        Unknown => None,
    }
}

/// The dialog of the flow in progress, from the popup model of `DeviceVerification`; also runs the camera the model asks for.
pub fn popup(ctx: &egui::Context, v: &mut matrix_desktop::DeviceVerification, t: &DesignTokens) {
    use matrix_desktop::{PopupBody, PopupButton};
    v.set_camera(crate::camera::available());
    if v.scanning() {
        match crate::camera::poll(ctx) {
            None => {}
            Some(crate::camera::Scan::Cancelled) => v.scan_cancelled(),
            // A photo without a code is as good as a wrong code.
            Some(crate::camera::Scan::NoCode) => v.scan_failed(),
            Some(crate::camera::Scan::Code(bytes)) => { v.scan_bytes(bytes); }
        }
    }
    let Some(view) = v.popup_view() else { return };
    let peer = v.snapshot().map(|s| format!("{} · {}", s.user_id, s.device_id)).unwrap_or_default();
    let qr;
    let step = match &view.body {
        PopupBody::Waiting => Step::Waiting(None),
        PopupBody::WaitingFor { text, detail, platform } => Step::WaitingFor {
            text,
            detail: detail.as_deref(),
            icon: platform_icon(*platform),
            recovery: view.buttons.contains(&PopupButton::UseRecoveryKey),
        },
        PopupBody::Request(_) => Step::Request,
        PopupBody::Empty => Step::Leave,
        PopupBody::Emoji(list) => Step::Emoji(list),
        PopupBody::Decimals(d) => Step::Decimals(*d),
        PopupBody::Choose => Step::Choose { qr: view.buttons.contains(&PopupButton::Show), camera: view.buttons.contains(&PopupButton::Scan) },
        PopupBody::ShowQr(m) => {
            qr = Qr { side: m.width, dark: m.dark.clone() };
            Step::Show { qr: &qr, camera: view.buttons.contains(&PopupButton::Scan) }
        }
        // The system camera draws its own picture: here the dialog waits behind it.
        PopupBody::Scan => Step::Scan { frame: None, show: view.buttons.contains(&PopupButton::Show) },
        PopupBody::Scanned => Step::Scanned,
        PopupBody::InvalidQr => Step::Failed { text: i18n::t("Invalid code"), emoji: true },
        // The model only hands the outcome over as its text.
        PopupBody::Outcome(text) if *text == i18n::t("Verified") => Step::Done,
        PopupBody::Outcome(text) => Step::Failed { text, emoji: false },
    };
    if let Some(ms) = v.fallback_in_ms() {
        ctx.request_repaint_after(std::time::Duration::from_millis(ms + 50));
    }
    let button = match body(ctx, &peer, &step, t) {
        Some(Press::Accept) => PopupButton::Accept,
        Some(Press::Decline) => PopupButton::Decline,
        Some(Press::Match) => PopupButton::Match,
        Some(Press::NoMatch) => PopupButton::NoMatch,
        Some(Press::Yes) => PopupButton::Yes,
        Some(Press::No) => PopupButton::No,
        Some(Press::Cancel) => PopupButton::Cancel,
        Some(Press::UseRecoveryKey) => PopupButton::UseRecoveryKey,
        Some(Press::Ok) => PopupButton::Ok,
        Some(Press::Close) => PopupButton::Close,
        Some(Press::Scan) => PopupButton::Scan,
        Some(Press::Show) => PopupButton::Show,
        Some(Press::Emoji) => PopupButton::Emoji,
        None => return,
    };
    if v.popup_press(button) && button == PopupButton::Scan {
        crate::camera::start(ctx);
    }
}

/// A made-up code with the three finder squares, for the screenshots.
#[cfg(debug_assertions)]
fn sample() -> Qr {
    let side = 33;
    let finder = |x: usize, y: usize| {
        let d = |a: usize, o: usize| (a as i32 - o as i32 - 3).abs();
        [(0, 0), (side - 7, 0), (0, side - 7)].iter().find(|(ox, oy)| (*ox..ox + 7).contains(&x) && (*oy..oy + 7).contains(&y)).map(|(ox, oy)| d(x, *ox).max(d(y, *oy)) != 2)
    };
    let near = |x: usize, y: usize| (x < 8 || x >= side - 8) && y < 8 || x < 8 && y >= side - 8;
    let dark = (0..side * side).map(|i| (i % side, i / side)).map(|(x, y)| finder(x, y).unwrap_or(!near(x, y) && (x * 7 + y * 13 + x * y * 3) % 5 < 2)).collect();
    Qr { side, dark }
}

/// Debug builds, GNOBBI_EGUI_VIEW=verify-<step>: the dialog alone, for screenshots without an account. Steps: choose, choose-nocam,
/// fallback, show, scan, scanned, waiting, waiting-for[-recovery] (target «iPhone di Anna», single device), waiting-long[-recovery] (very long
/// name, built like the engine does via `waiting_status`), emoji, decimals, request, leave, done, failed, failed-emoji.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(state) = view.strip_prefix("verify-") else { return };
    let qr = sample();
    let emoji: Vec<(String, String)> = [("🐶", "Dog"), ("🔑", "Key"), ("🎩", "Hat"), ("☂️", "Umbrella"), ("🚀", "Rocket"), ("🎸", "Guitar"), ("⏳", "Hourglass")].map(|(a, b)| (a.to_owned(), b.to_owned())).into();
    let mut waiting_for = None;
    let step = match state {
        "choose" => Step::Choose { qr: true, camera: true },
        "choose-nocam" => Step::Choose { qr: true, camera: false },
        "fallback" => Step::Choose { qr: false, camera: false },
        "show" => Step::Show { qr: &qr, camera: crate::mobile::touch() },
        "scan" => Step::Scan { frame: None, show: true },
        "scanned" => Step::Scanned,
        "waiting" => Step::Waiting(Some(i18n::t("Waiting for the other device"))),
        "waiting-for" | "waiting-for-recovery" | "waiting-long" | "waiting-long-recovery" => {
            let (id, name) = if state.starts_with("waiting-long") {
                ("ABCDEFGHIJ", "Gnobbi su MacBook Pro 16 pollici di Maria Antonietta Rossi-Bianchi (ufficio, terzo piano, stanza riunioni)")
            } else {
                ("QWERTYUIOP", "iPhone di Anna")
            };
            let target = matrix_engine::verification::VerificationTargetInfo::Device(matrix_engine::verification::TargetDevice::new(id, Some(name)));
            let (text, detail, platform) = matrix_desktop::waiting_status(&target, id);
            waiting_for = Some((text, detail, platform));
            Step::WaitingFor { text: &waiting_for.as_ref().unwrap().0, detail: waiting_for.as_ref().unwrap().1.as_deref(), icon: platform_icon(waiting_for.as_ref().unwrap().2), recovery: state.ends_with("recovery") }
        }
        "emoji" => Step::Emoji(&emoji),
        "decimals" => Step::Decimals((4821, 1093, 7716)),
        "request" => Step::Request,
        "leave" => Step::Leave,
        "done" => Step::Done,
        "failed-emoji" => Step::Failed { text: i18n::t("Verification failed"), emoji: true },
        _ => Step::Failed { text: i18n::t("Verification failed"), emoji: false },
    };
    body(ctx, "@anna:gnobbi.chat · MACBOOK01", &step, t);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card after a few frames on a screen of `screen` points.
    fn card(screen: Vec2, step: &Step) -> Rect {
        let ctx = icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let t = matrix_desktop::Theme::Dark.tokens();
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, screen)), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { body(ui.ctx(), "@anna:gnobbi.chat · MACBOOK01", step, &t); });
            out.textures_delta.clear();
        }
        ctx.memory(|m| m.area_rect(egui::Id::new("verify-dialog"))).unwrap()
    }

    #[test]
    fn every_step_fits_a_phone_with_large_text() {
        // 436x860 at a 1.5 text scale.
        let screen = Vec2::new(290., 573.);
        let qr = Qr { side: 33, dark: vec![true; 33 * 33] };
        let emoji = vec![("🐶".to_owned(), "Dog".to_owned()); 7];
        for step in [Step::Choose { qr: true, camera: true }, Step::Show { qr: &qr, camera: true }, Step::Scan { frame: None, show: true }, Step::Scanned, Step::Emoji(&emoji), Step::Decimals((1, 2, 3)), Step::Request, Step::Done, Step::Failed { text: "x", emoji: true }] {
            let r = card(screen, &step);
            assert!(r.is_finite() && r.width() <= screen.x && r.height() <= screen.y, "{r:?}");
        }
        // Narrower still: the English answers no longer fit side by side (the Italian ones already do not at 290).
        assert!(card(Vec2::new(200., 573.), &Step::Emoji(&emoji)).is_finite());
        crate::mobile::FORCE_TOUCH.set(true);
        let r = card(screen, &Step::Show { qr: &qr, camera: true });
        crate::mobile::FORCE_TOUCH.set(false);
        assert!(r.height() <= screen.y, "44 pt buttons: {r:?}");
    }

    fn collect(shape: &egui::Shape, out: &mut Vec<(String, bool)>) {
        match shape {
            egui::Shape::Text(s) => out.push((s.galley.text().to_owned(), s.galley.elided)),
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }

    #[test]
    fn a_long_device_name_wraps_whole_with_its_id() {
        let (id, name) = ("ABCDEFGHIJ", "N".repeat(80));
        let ctx = icons::test_context();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        let t = matrix_desktop::Theme::Dark.tokens();
        let step = Step::WaitingFor { text: &name, detail: Some(id), icon: None, recovery: false };
        let mut texts = Vec::new();
        for _ in 0..4 {
            let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1280., 800.))), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| { body(ui.ctx(), "", &step, &t); });
            out.textures_delta.clear();
            texts.clear();
            out.shapes.iter().for_each(|c| collect(&c.shape, &mut texts));
        }
        let elided = |needle: &str| texts.iter().find(|(s, _)| s.contains(needle)).map(|(_, e)| *e);
        assert_eq!(elided(id), Some(false), "the ID is whole: {texts:?}");
        assert_eq!(elided("NNN"), Some(false), "the name wraps: {texts:?}");
    }

    #[test]
    fn the_emoji_names_are_the_translated_ones_and_the_digits_stay_on_one_row() {
        i18n::apply(i18n::Preference::Fixed("it"), None);
        let t = matrix_desktop::Theme::Dark.tokens();
        let shown = |step: &Step| {
            let out = crate::media_cards::probe::bounds(Vec2::new(290., 600.), |ui| { body(ui.ctx(), "", step, &t); });
            out.into_iter().map(|n| (n.1, n.2)).collect::<Vec<_>>()
        };
        let emoji = vec![("🐶".to_owned(), "Dog".to_owned()), ("☂️".to_owned(), "Umbrella".to_owned())];
        let names = shown(&Step::Emoji(&emoji));
        let digits = shown(&Step::Decimals((4821, 1093, 7716)));
        i18n::apply(i18n::Preference::Fixed("en"), None);
        assert!(names.iter().any(|n| n.0 == "Cane") && names.iter().any(|n| n.0 == "Ombrello"), "{names:?}");
        let row: Vec<Rect> = ["4821", "1093", "7716"].iter().map(|d| digits.iter().find(|n| n.0 == *d).unwrap_or_else(|| panic!("{d}: {digits:?}")).1).collect();
        assert!(row.windows(2).all(|w| (w[0].center().y - w[1].center().y).abs() < 0.5 && w[0].right() <= w[1].left()), "{row:?}");
    }

    #[test]
    fn the_code_leads_on_a_desktop_and_the_camera_on_a_phone_with_the_emoji_last() {
        crate::mobile::FORCE_TOUCH.set(false);
        assert_eq!(ways(true, true), [Press::Show, Press::Scan, Press::Emoji]);
        assert_eq!(ways(true, false), [Press::Show, Press::Emoji], "no camera: nothing to scan with");
        assert_eq!(ways(false, false), [Press::Emoji], "the other device has no QR");
        crate::mobile::FORCE_TOUCH.set(true);
        assert_eq!(ways(true, true), [Press::Scan, Press::Show, Press::Emoji]);
        crate::mobile::FORCE_TOUCH.set(false);
    }
}
