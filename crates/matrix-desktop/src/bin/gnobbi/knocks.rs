//! «Richieste di ingresso (N)» in the room info for moderators: who asks to join, with «Accetta» and «Rifiuta» (reason optional).
use crate::list::rgb;
use eframe::egui::{self, RichText};
use matrix_desktop::{DesignTokens, i18n};
use matrix_domain::RoomScope;
use matrix_engine::operations::KnockRequestItem;

pub struct State {
    pub scope: RoomScope,
    pub requests: Vec<KnockRequestItem>,
    /// The list is open (the requests on screen count as seen).
    pub open: bool,
    /// «Rifiuta» pressed: the user and the reason typed so far.
    declining: Option<(String, String)>,
    /// Users whose accept or decline went out; their buttons stay off until the request leaves or the action fails.
    busy: Vec<String>,
}

pub enum Act {
    Toggle,
    Accept(String),
    Decline(String, String),
}

impl State {
    pub fn new(scope: RoomScope) -> Self {
        Self { scope, requests: Vec::new(), open: false, declining: None, busy: Vec::new() }
    }

    /// New list from the engine; true when the open list holds requests not seen yet (to mark them).
    pub fn set(&mut self, requests: Vec<KnockRequestItem>) -> bool {
        self.busy.retain(|u| requests.iter().any(|r| &r.user_id == u));
        if self.declining.as_ref().is_some_and(|(u, _)| !requests.iter().any(|r| &r.user_id == u)) {
            self.declining = None;
        }
        self.requests = requests;
        self.open && matrix_engine::knock_requests::unseen(&self.requests) > 0
    }

    pub fn unseen_users(&self) -> Vec<String> {
        matrix_engine::knock_requests::unseen_users(&self.requests)
    }

    pub fn failed(&mut self, user_id: &str) {
        self.busy.retain(|u| u != user_id);
    }

    pub fn sent(&mut self, user_id: &str) {
        self.busy.push(user_id.to_owned());
        if self.declining.as_ref().is_some_and(|(u, _)| u == user_id) {
            self.declining = None;
        }
    }
}

/// The buttons of a request, at the far end of their line, with the page's margin.
fn end_row(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
        ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
        add(ui);
    }));
}

/// The «Richieste di ingresso (N)» line, with the badge while requests are unseen; the list under it when open.
pub fn show(ui: &mut egui::Ui, k: &mut State, avatars: &crate::avatar::Avatars, t: &DesignTokens) -> Option<Act> {
    let mut act = None;
    let (n, unseen) = (k.requests.len(), matrix_engine::knock_requests::unseen(&k.requests));
    let label = i18n::t("Join requests ({n})").replace("{n}", &n.to_string());
    ui.horizontal(|ui| {
        ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
        let width = (ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN)).max(0.);
        let resp = ui.add_sized([width, crate::mobile::target(crate::metrics::button())], egui::Button::new(&label));
        if unseen > 0 && !k.open {
            crate::list::badge(ui, resp.rect.right_center() - egui::vec2(24., 0.), unseen as u64, t);
        }
        if resp.clicked() {
            act = Some(Act::Toggle);
        }
    });
    if !k.open {
        return act;
    }
    let busy = k.busy.clone();
    crate::members::publish_avatars(ui, k.requests.iter().map(|r| r.avatar.clone()));
    for r in &k.requests {
        let off = busy.contains(&r.user_id);
        ui.push_id(&r.event_id, |ui| {
            ui.add_space(6.);
            ui.horizontal(|ui| {
                ui.add_space(f32::from(crate::metrics::PAGE_MARGIN));
                let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(28.), egui::Sense::hover());
                crate::avatar::paint(ui, rect.center(), 28., rgb(matrix_desktop::AVATAR_FALLBACK), &crate::avatar::lookup(avatars, r.avatar.as_deref()), &matrix_desktop::initials(&r.name), 12., rgb(t.on_accent));
                ui.with_layout(crate::dir::col(), |ui| {
                    ui.set_max_width(ui.available_width() - f32::from(crate::metrics::PAGE_MARGIN));
                    ui.add(egui::Label::new(RichText::new(crate::list::clean_single_line(&r.name)).strong()).truncate());
                    if r.name != r.user_id {
                        ui.add(egui::Label::new(RichText::new(crate::list::clean_single_line(&r.user_id)).size(12.).color(rgb(t.secondary))).truncate());
                    }
                    if let Some(reason) = &r.reason {
                        ui.add(egui::Label::new(RichText::new(crate::list::clean_single_line(reason)).size(12.).color(rgb(t.secondary))).truncate());
                    }
                });
            });
            let asking = k.declining.as_ref().is_some_and(|(u, _)| *u == r.user_id);
            // Buttons at the far end, added from there inwards: «Accept» reads first.
            end_row(ui, |ui| {
                if off {
                    ui.spinner();
                }
                ui.add_enabled_ui(!off, |ui| {
                    if !asking && crate::touch_list::tapped(&ui.button(RichText::new(i18n::t("Decline")).color(rgb(t.error)))) {
                        k.declining = Some((r.user_id.clone(), String::new()));
                        ui.memory_mut(|m| m.request_focus(egui::Id::new(("decline-reason", &r.user_id))));
                    }
                    if crate::touch_list::tapped(&ui.button(i18n::t("Accept"))) {
                        act = Some(Act::Accept(r.user_id.clone()));
                    }
                });
            });
            if let Some((_, reason)) = k.declining.as_mut().filter(|(u, _)| *u == r.user_id) {
                let mut decided = None;
                ui.horizontal(|ui| {
                    ui.add_space(16. + 36.);
                    ui.add_sized([(ui.available_width() - 16.).max(0.), crate::metrics::button()], crate::metrics::line(reason).id(egui::Id::new(("decline-reason", &r.user_id))).hint_text(i18n::t("Reason")));
                });
                end_row(ui, |ui| {
                    if ui.button(i18n::t("Cancel")).clicked() {
                        decided = Some(false);
                    }
                    if ui.add_enabled(!off, egui::Button::new(RichText::new(i18n::t("Decline")).color(rgb(t.error)))).clicked() {
                        decided = Some(true);
                    }
                });
                match decided {
                    Some(true) => act = Some(Act::Decline(r.user_id.clone(), reason.trim().to_owned())),
                    Some(false) => k.declining = None,
                    None => {}
                }
            }
        });
    }
    act
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(user: &str, seen: bool) -> KnockRequestItem {
        KnockRequestItem { event_id: format!("$e{user}"), user_id: user.into(), name: user.into(), avatar: None, reason: None, ts: Some(1), seen }
    }

    fn state() -> State {
        State::new(RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!r:x") })
    }

    /// Both button rows of a request end where the full-width line above them ends (its start edge right to left).
    #[test]
    fn the_buttons_of_a_request_sit_at_the_far_end_of_the_panel() {
        let t = matrix_desktop::Theme::Dark.tokens();
        let mut wrong = Vec::new();
        for lang in ["en", "ar"] {
            i18n::apply(i18n::Preference::Fixed(lang), None);
            for declining in [false, true] {
                let mut k = state();
                k.set(vec![KnockRequestItem { reason: Some("May I?".into()), ..req("@dario:x", true) }]);
                k.open = true;
                k.declining = declining.then(|| ("@dario:x".into(), String::new()));
                let out = crate::media_cards::probe::bounds(egui::vec2(300., 500.), |ui| {
                    crate::dir::scope(ui, |ui| { show(ui, &mut k, &Default::default(), &t); });
                });
                let find = |name: &str| out.iter().find(|n| n.1 == name).unwrap_or_else(|| panic!("no «{name}»: {out:?}")).2;
                let head = find(&i18n::t("Join requests ({n})").replace("{n}", "1"));
                // The first of the two is the one at the far end.
                let last = find(i18n::t(if declining { "Cancel" } else { "Decline" }));
                let off = if lang == "ar" { last.left() - head.left() } else { last.right() - head.right() };
                if off.abs() > 1. {
                    wrong.push(format!("{lang} declining={declining}: head {head:?} button {last:?}"));
                }
            }
        }
        i18n::apply(i18n::Preference::Fixed("en"), None);
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn the_list_asks_for_seen_only_while_open_and_with_unseen_requests() {
        let mut k = state();
        assert!(!k.set(vec![req("@a:x", false)]));
        k.open = true;
        assert!(k.set(vec![req("@a:x", false), req("@b:x", true)]));
        assert_eq!(k.unseen_users(), ["@a:x"]);
        assert!(!k.set(vec![req("@a:x", true)]));
    }

    #[test]
    fn two_requests_are_handled_independently_and_a_failure_frees_the_buttons() {
        let mut k = state();
        k.set(vec![req("@a:x", true), req("@b:x", true)]);
        k.sent("@a:x");
        k.sent("@b:x");
        k.failed("@a:x");
        assert_eq!(k.busy, ["@b:x"]);
        // @b was handled: the request leaves the list and so does its busy mark.
        k.set(vec![req("@a:x", true)]);
        assert!(k.busy.is_empty());
    }
}
