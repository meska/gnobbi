//! The one-time proposal of a gnome as the account picture: a card under the room list (the engine decides when, see `avatar_offer`).
use crate::avatar_editor::{OUT_SIDE, gnome_seed};
use crate::icons::{self, Icon};
use crate::list::rgb;
use crate::session::Session;
use eframe::egui::{self, RichText};
use matrix_desktop::gnome::render_gnome;
use matrix_desktop::{DesignTokens, DeviceVerification, i18n};
use matrix_engine::verification::ProfileAvatar;
use std::path::Path;

/// Side of the preview on desktop; a touch target's on a phone.
const PREVIEW: f32 = 40.;

#[derive(Default)]
pub struct State {
    /// «Another gnome» presses: male and female take turns, from the account's own gnome on.
    n: u32,
    drawn: Option<(u32, egui::TextureHandle)>,
    /// «Use» is on its way.
    sent: bool,
    error: Option<&'static str>,
}

pub fn of_session(ui: &mut egui::Ui, s: &mut Session, root: &Path, t: &DesignTokens) {
    let can_photo = s.profile_caps.is_some_and(|c| c.1);
    let Some(v) = &mut s.verification else { return };
    bar(ui, v, &mut s.gnome_offer, can_photo, &mut s.profile_busy, &mut s.profile_saved, root, t);
}

/// Draws nothing, and takes no space, without an offer. Call before the list so the bottom panel is reserved first.
#[allow(clippy::too_many_arguments)]
fn bar(ui: &mut egui::Ui, v: &mut DeviceVerification, state: &mut State, can_photo: bool, busy: &mut bool, saved: &mut Option<Result<(), &'static str>>, root: &Path, t: &DesignTokens) {
    if !v.avatar_offer() || !can_photo {
        return;
    }
    if state.sent && !*busy {
        state.sent = false;
        match saved.take() {
            Some(Ok(())) => return v.close_avatar_offer(),
            Some(Err(line)) => state.error = Some(line),
            None => {}
        }
    }
    // A picture set elsewhere meanwhile: nothing left to propose.
    if v.profile_avatar().is_some() && !state.sent {
        return v.close_avatar_offer();
    }
    let Some(id) = v.profile().map(|p| p.0.clone()) else { return };
    let gnome = |n: u32, side| render_gnome(&gnome_seed(&id, n / 2), n % 2 == 1, side);
    if state.drawn.as_ref().is_none_or(|d| d.0 != state.n) {
        let Ok(picture) = gnome(state.n, 128) else { return };
        let picture = egui::ColorImage::from_rgba_unmultiplied([128, 128], picture.as_raw());
        state.drawn = Some((state.n, ui.ctx().load_texture("gnome-offer", picture, Default::default())));
    }
    let (mut another, mut apply, mut close) = (false, false, false);
    let m = crate::metrics::get();
    let (gap, side, slot) = (m.gap, crate::mobile::target(PREVIEW), crate::metrics::button());
    let outer = egui::Margin::symmetric(gap as i8, (gap / 2.) as i8);
    egui::Panel::bottom("gnome-offer").show_separator_line(false).frame(egui::Frame::NONE.inner_margin(outer)).show(ui, |ui| crate::dir::scope(ui, |ui| {
        let card = egui::Frame::NONE.fill(rgb(t.input)).stroke(egui::Stroke::new(1., rgb(t.border))).corner_radius(m.radius).inner_margin(egui::Margin::same(gap as i8));
        card.show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::splat(gap);
            let on = !*busy;
            let use_label = i18n::t("Use");
            let use_width = (ui.painter().layout_no_wrap(use_label.into(), egui::TextStyle::Button.resolve(ui.style()), egui::Color32::WHITE).size().x + 2. * ui.spacing().button_padding.x).max(slot);
            let mut actions = |ui: &mut egui::Ui| {
                if on {
                    another = icons::button(ui, Icon::ArrowCounterClockwise, false, i18n::t("Another gnome")).clicked();
                } else {
                    // The upload is on its way: the ring takes the place of «another».
                    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(slot), egui::Sense::hover());
                    let time = crate::loading::motion(ui);
                    crate::loading::ring(ui, rect.center(), m.icon / 2., 1., time, t);
                    if time.is_some() { ui.ctx().request_repaint(); }
                }
                let (fill, ink, stroke) = if on { (t.accent, t.on_accent, egui::Stroke::NONE) } else { (t.input, t.secondary, egui::Stroke::new(1., rgb(t.border))) };
                let button = egui::Button::new(RichText::new(use_label).color(rgb(ink))).fill(rgb(fill)).stroke(stroke).min_size(egui::vec2(0., slot));
                let used = crate::metrics::legible(ui, on, |ui| ui.add(button));
                // The accent fill hides egui's own focus ring.
                if used.has_focus() {
                    ui.painter().rect_stroke(used.rect.expand(2.), m.radius, egui::Stroke::new(2., rgb(t.text)), egui::StrokeKind::Outside);
                }
                apply = used.clicked();
            };
            let row = |ui: &mut egui::Ui, height: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), height), crate::dir::row(egui::Align::Center), |ui| add(ui));
            };
            // One row when it fits; a long «Use» at a large text size sends the two actions under the picture.
            let stacked = ui.available_width() - side - use_width - 2. * slot - 4. * gap < 0.;
            row(ui, side, &mut |ui| {
                let (rect, preview) = ui.allocate_exact_size(egui::Vec2::splat(side), egui::Sense::hover());
                if let Some((_, texture)) = &state.drawn {
                    let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));
                    egui::Image::new((texture.id(), rect.size())).uv(uv).corner_radius(rect.width() / 2.).paint_at(ui, rect);
                }
                let name = i18n::t("Gnome avatar");
                preview.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, name));
                let width = (ui.available_width() - slot - gap - if stacked { 0. } else { use_width + slot + 2. * gap }).max(0.);
                let (rect, _) = ui.allocate_exact_size(egui::vec2(width, side), egui::Sense::hover());
                // Whole or not at all: the picture carries the name for the screen reader.
                let line = crate::list::one_line(ui, name, m.body, rgb(t.text), f32::INFINITY);
                if line.size().x <= width {
                    let x = if crate::dir::rtl() { rect.right() - line.size().x } else { rect.left() };
                    ui.painter().galley(egui::pos2(x, rect.center().y - line.size().y / 2.), line, rgb(t.text));
                }
                if !stacked { actions(ui); }
                close = icons::button(ui, Icon::X, false, i18n::t("Close")).clicked();
            });
            if stacked {
                row(ui, slot, &mut |ui| {
                    ui.add_space((ui.available_width() - slot - gap - use_width).max(0.));
                    actions(ui);
                });
            }
            if let Some(line) = state.error {
                ui.add(egui::Label::new(RichText::new(i18n::t(line)).color(rgb(t.error))).wrap());
            }
        });
    }));
    if close {
        v.close_avatar_offer();
    }
    if another {
        (state.n, state.error) = (state.n + 1, None);
        ui.ctx().request_repaint();
    }
    if apply {
        let path = root.join("avatar-offer.png");
        state.error = None;
        // One 512 px gnome on the UI thread, on a tap: a few milliseconds.
        if gnome(state.n, OUT_SIDE).is_ok_and(|p| p.save(&path).is_ok()) {
            if v.save_profile(None, ProfileAvatar::Set(path)) {
                (*busy, *saved, state.sent) = (true, None, true);
            }
        } else {
            state.error = Some("Could not prepare the photo.");
        }
    }
}

/// Debug builds, GNOBBI_EGUI_VIEW=gnome-offer[-busy|-error]: the card under a made-up chat list, with no account.
#[cfg(debug_assertions)]
pub fn demo(ctx: &egui::Context, t: &DesignTokens) {
    use matrix_domain::AccountId;
    use matrix_engine::verification::VerificationEvent;
    thread_local!(static DEMO: std::cell::RefCell<Option<(DeviceVerification, State, bool)>> = const { std::cell::RefCell::new(None) });
    let view = matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").unwrap_or_default();
    let Some(what) = view.strip_prefix("gnome-offer") else { return };
    DEMO.with_borrow_mut(|d| {
        let (v, state, busy) = d.get_or_insert_with(|| {
            let mut v = DeviceVerification::new(AccountId::new(1));
            v.apply(VerificationEvent::Profile { account_id: AccountId::new(1), user_id: "@ada:gnobbi.chat".into(), display_name: None, device_id: None, avatar: None });
            v.apply(VerificationEvent::AvatarOffer { account_id: AccountId::new(1) });
            let busy = what == "-busy";
            (v, State { sent: busy, error: (what == "-error").then_some("Saving failed"), ..Default::default() }, busy)
        });
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::new("gnome-offer-demo")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            ui.painter().rect_filled(ctx.viewport_rect(), 0., crate::chat_background(t));
            let list = if crate::layout::compact(ctx) { screen } else { egui::Rect::from_min_size(screen.min, egui::vec2(t.sidebar, screen.height())) };
            ui.painter().rect_filled(list, 0., crate::list_fill(t));
            for (i, room) in matrix_desktop::ROOMS.iter().enumerate() {
                let at = |x: f32, y: f32| egui::pos2(list.left() + x, list.top() + 62. * i as f32 + y);
                crate::avatar::paint(ui, at(36., 31.), 48., rgb(room.color), &crate::avatar::Avatar::Missing, room.initials, 16., rgb(t.avatar_text));
                ui.painter().text(at(72., 20.), egui::Align2::LEFT_CENTER, room.name, egui::FontId::proportional(14.), rgb(t.text));
                ui.painter().text(at(72., 42.), egui::Align2::LEFT_CENTER, room.preview, egui::FontId::proportional(13.), rgb(t.secondary));
                ui.painter().text(at(list.width() - 12., 20.), egui::Align2::RIGHT_CENTER, room.time, egui::FontId::proportional(12.), rgb(t.secondary));
            }
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(list));
            bar(&mut ui, v, state, true, busy, &mut None, &std::env::temp_dir(), t);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_domain::AccountId;
    use matrix_engine::verification::{VerificationCommand, VerificationEvent};

    struct World {
        ctx: egui::Context,
        v: DeviceVerification,
        state: State,
        busy: bool,
        can_photo: bool,
        saved: Option<Result<(), &'static str>>,
        dir: std::path::PathBuf,
    }

    fn profile(v: &mut DeviceVerification, avatar: Option<&str>) {
        v.apply(VerificationEvent::Profile { account_id: AccountId::new(1), user_id: "@ada:x".into(), display_name: None, device_id: None, avatar: avatar.map(Into::into) });
    }

    impl World {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("gnobbi-gnome-offer-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let ctx = crate::icons::test_context();
            ctx.enable_accesskit();
            let mut v = DeviceVerification::new(AccountId::new(1));
            profile(&mut v, None);
            v.apply(VerificationEvent::AvatarOffer { account_id: AccountId::new(1) });
            World { ctx, v, state: State::default(), busy: false, can_photo: true, saved: None, dir }
        }

        /// One frame on a narrow phone; the labels on screen with their centres.
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(291., 600.))), events, ..Default::default() };
            let World { ctx, v, state, busy, can_photo, saved, dir } = self;
            let mut out = ctx.run_ui(raw, |ui| bar(ui, v, state, *can_photo, busy, saved, dir, &matrix_desktop::DARK));
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes);
            nodes.filter_map(|(_, n)| {
                let at = n.bounds().map(|b| egui::pos2((b.x0 + b.x1) as f32 / 2., (b.y0 + b.y1) as f32 / 2.))?;
                Some((n.label().or(n.value())?.to_owned(), at))
            }).collect()
        }

        fn shows(&mut self, label: &str) -> bool {
            self.frame(vec![]);
            self.frame(vec![]).iter().any(|n| n.0 == label)
        }

        fn click(&mut self, label: &str) {
            self.frame(vec![]);
            let pos = self.frame(vec![]).into_iter().find(|n| n.0 == label).unwrap_or_else(|| panic!("no «{label}»")).1;
            assert!(pos.x > 0. && pos.x < 291., "«{label}» off screen at {pos:?}");
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            self.frame(vec![button(false)]);
        }
    }

    #[test]
    fn offered_only_without_avatar_and_nothing_is_sent_by_itself() {
        let mut w = World::new("shown");
        for label in ["Gnome avatar", "Another gnome", "Use", "Close"] {
            assert!(w.shows(label), "{label}");
        }
        assert!(w.v.pending().is_none());
        // A picture set elsewhere meanwhile takes the proposal away.
        profile(&mut w.v, Some("mxc://x/a"));
        assert!(!w.shows("Use"));
        assert!(!w.v.avatar_offer());
    }

    #[test]
    fn hidden_when_the_server_forbids_changing_the_picture() {
        let mut w = World::new("forbidden");
        w.can_photo = false;
        for label in ["Gnome avatar", "Another gnome", "Use", "Close"] {
            assert!(!w.shows(label), "{label}");
        }
    }

    #[test]
    fn close_hides_it_and_sends_nothing() {
        let mut w = World::new("close");
        w.click("Close");
        assert!(!w.shows("Use"));
        assert!(w.v.pending().is_none());
    }

    #[test]
    fn use_uploads_the_previewed_gnome_and_closes_on_success() {
        let mut w = World::new("use");
        w.click("Another gnome");
        w.click("Use");
        let Some(VerificationCommand::SaveProfile { name: None, avatar: ProfileAvatar::Set(path), .. }) = w.v.pending() else { panic!("no upload queued") };
        let expected = matrix_desktop::gnome::render_gnome(&gnome_seed("@ada:x", 0), true, OUT_SIDE).unwrap();
        assert_eq!(image::open(path).unwrap().into_rgba8(), expected);
        assert!(w.busy && w.shows("Use"));
        // A refusal keeps the card, with its one line.
        (w.busy, w.saved) = (false, Some(Err("Failed")));
        assert!(w.shows("Use") && w.shows("Failed"));
        w.state.sent = true;
        w.saved = Some(Ok(()));
        assert!(!w.shows("Use"));
        assert!(w.saved.is_none() && !w.v.avatar_offer());
    }

    #[test]
    fn nothing_when_nothing_was_offered() {
        let mut w = World::new("none");
        w.v.close_avatar_offer();
        assert!(!w.shows("Use"));
    }

    /// The three actions on one row, in reading order, inside a phone at a large text size; with a refusal too.
    #[test]
    fn actions_stay_on_one_row_inside_a_narrow_phone() {
        let mut w = World::new("row");
        for error in [None, Some("Failed")] {
            w.state.error = error;
            w.frame(vec![]);
            let nodes = w.frame(vec![]);
            let at = |label: &str| nodes.iter().find(|n| n.0 == label).unwrap_or_else(|| panic!("no «{label}»")).1;
            let (another, used, close) = (at("Another gnome"), at("Use"), at("Close"));
            assert!((another.y - used.y).abs() < 1. && (used.y - close.y).abs() < 1., "{another:?} {used:?} {close:?}");
            assert!(another.x < used.x && used.x < close.x, "{another:?} {used:?} {close:?}");
            assert!(close.x + crate::metrics::button() / 2. <= 291. - 16. + 0.5, "close ends inside the card: {close:?}");
        }
    }
}
