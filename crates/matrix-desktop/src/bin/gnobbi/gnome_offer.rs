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
    egui::Panel::bottom("gnome-offer").show_separator_line(false).frame(egui::Frame::NONE.inner_margin(egui::Margin::same(8))).show(ui, |ui| crate::dir::scope(ui, |ui| {
        ui.spacing_mut().item_spacing.x = crate::metrics::get().gap;
        ui.horizontal(|ui| {
            let (rect, preview) = ui.allocate_exact_size(egui::Vec2::splat(crate::metrics::button()), egui::Sense::hover());
            if let Some((_, texture)) = &state.drawn {
                let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));
                egui::Image::new((texture.id(), rect.size())).uv(uv).corner_radius(rect.width() / 2.).paint_at(ui, rect);
            }
            preview.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, i18n::t("Gnome avatar")));
            ui.add_enabled_ui(!*busy, |ui| {
                another = icons::button(ui, Icon::ArrowCounterClockwise, false, i18n::t("Another gnome")).clicked();
                apply = ui.add(egui::Button::new(i18n::t("Use")).min_size(egui::vec2(0., crate::metrics::button()))).clicked();
            });
            ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| close = icons::button(ui, Icon::X, false, i18n::t("Close")).clicked());
        });
        if let Some(line) = state.error {
            ui.add(egui::Label::new(RichText::new(i18n::t(line)).color(rgb(t.error))).wrap());
        }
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
            World { ctx, v, state: State::default(), busy: false, saved: None, dir }
        }

        /// One frame on a narrow phone; the labels on screen with their centres.
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(291., 600.))), events, ..Default::default() };
            let World { ctx, v, state, busy, saved, dir } = self;
            let mut out = ctx.run_ui(raw, |ui| bar(ui, v, state, true, busy, saved, dir, &matrix_desktop::DARK));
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
}
