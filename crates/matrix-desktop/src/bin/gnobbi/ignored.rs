//! «Ignored users», opened from «Settings» › «Privacy and security»: the shown account's `m.ignored_user_list`.
use crate::list::{clean_single_line, rgb};
use eframe::egui::{self, RichText};
use matrix_desktop::{DesignTokens, i18n};
use matrix_engine::operations::{OperationCommand, OperationResult, UserProfile};

/// One per session, so it follows the account.
#[derive(Default)]
pub struct State {
    /// `None` until read. Names are the ids until the profiles arrive.
    pub users: Option<Result<Vec<UserProfile>, ()>>,
    /// The id being unignored. The SDK writes the list it last synced, so a second removal
    /// before that one is back would restore the first: one at a time.
    pub removing: Option<String>,
    pub failed: bool,
}

impl State {
    fn rows(&mut self) -> Option<&mut Vec<UserProfile>> {
        self.users.as_mut().and_then(|u| u.as_mut().ok())
    }

    /// The list changed, here or elsewhere: true when it was on file and has to be read again.
    pub fn changed(&mut self) -> bool {
        self.removing = None;
        self.users.is_some()
    }

    pub fn answer(&mut self, result: &OperationResult) {
        match result {
            OperationResult::IgnoredUsers { result: Ok(ids) } => {
                let known = self.rows().map(std::mem::take).unwrap_or_default();
                self.users = Some(Ok(ids.iter().map(|id| known.iter().find(|u| u.user_id == *id).cloned().unwrap_or_else(|| UserProfile {
                    user_id: id.clone(), name: id.clone(), avatar: None, verified: None, ignored: None,
                })).collect()));
            }
            OperationResult::IgnoredUsers { result: Err(_) } => self.users = Some(Err(())),
            OperationResult::Profile { user_id, result: Ok(new) } => {
                if let Some(u) = self.rows().and_then(|r| r.iter_mut().find(|u| u.user_id == *user_id)) {
                    u.clone_from(new);
                }
            }
            OperationResult::Ignored { user_id, ignore: false, result: Ok(()) } => {
                if let Some(r) = self.rows() {
                    r.retain(|u| u.user_id != *user_id);
                }
            }
            OperationResult::Ignored { user_id, result: Err(_), .. } if self.removing.as_ref() == Some(user_id) => {
                (self.removing, self.failed) = (None, true);
            }
            _ => {}
        }
    }

    /// «Unignore» on a row; `None` while another removal is on its way.
    pub fn unignore(&mut self, user_id: String) -> Option<OperationCommand> {
        if self.removing.is_some() {
            return None;
        }
        (self.removing, self.failed) = (Some(user_id.clone()), false);
        Some(OperationCommand::Ignore { user_id, ignore: false })
    }
}

pub enum Act {
    Retry,
    Unignore(String),
}

pub fn body(ui: &mut egui::Ui, state: &State, avatars: &crate::avatar::Avatars, t: &DesignTokens) -> Option<Act> {
    let mut act = None;
    let rows = match &state.users {
        None => return None,
        Some(Err(())) => {
            ui.horizontal(|ui| {
                ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                    if crate::touch_list::tapped(&ui.button(i18n::t("Retry"))) {
                        act = Some(Act::Retry);
                    }
                    ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(i18n::t("Couldn't load ignored users")).color(rgb(t.error))).wrap());
                    });
                });
            });
            return act;
        }
        Some(Ok(rows)) => rows,
    };
    if state.failed {
        ui.label(RichText::new(i18n::t("Couldn't unignore")).color(rgb(t.error)));
    }
    if rows.is_empty() {
        ui.label(RichText::new(i18n::t("No ignored users")).color(rgb(t.secondary)));
    }
    for u in rows {
        let (name, id) = (clean_single_line(&u.name), clean_single_line(&u.user_id));
        let lines = [crate::rows::Line::new(&name, 14., rgb(t.text)), crate::rows::Line::new(&id, 12., rgb(t.secondary))];
        ui.push_id(&u.user_id, |ui| {
            crate::rows::lines_row(ui, |ui| {
                let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(28.), egui::Sense::hover());
                crate::avatar::paint(ui, r.center(), 28., rgb(matrix_desktop::AVATAR_FALLBACK), &crate::avatar::lookup(avatars, u.avatar.as_deref()), &matrix_desktop::initials(&name), 12., rgb(t.on_accent));
            }, &lines, |ui| {
                let enabled = state.removing.is_none();
                let button = ui.add_enabled(enabled, egui::Button::new(i18n::t("Unignore")));
                button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, format!("{}, {id}", i18n::t("Unignore"))));
                if crate::touch_list::tapped(&button) {
                    act = Some(Act::Unignore(u.user_id.clone()));
                }
            });
        });
    }
    crate::members::publish_avatars(ui, rows.iter().map(|u| u.avatar.clone()));
    act
}

/// The page over «Privacy and security»; «‹» goes back there.
pub fn show(ctx: &egui::Context, rail: &mut crate::rail::State, session: Option<&mut crate::session::Session>, t: &DesignTokens) {
    let (mut back, mut act) = (false, None);
    let (empty, no_avatars) = (State::default(), Default::default());
    let (state, avatars) = session.as_ref().map_or((&empty, &no_avatars), |s| (&s.ignored, &s.avatars));
    let closed = crate::rail::drawer_back(ctx, rail.panel, "ignored-drawer", i18n::t("Ignored users"), rail.ignored, t, Some(&mut back), |ui, rect| {
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                egui::Frame::NONE.inner_margin(egui::Margin { left: 20, right: 20, top: 0, bottom: 20 }).show(ui, |ui| {
                    act = body(ui, state, avatars, t);
                });
            });
        });
    });
    let read = std::mem::take(&mut rail.refresh_ignored);
    if let Some(s) = session {
        if read || matches!(act, Some(Act::Retry)) {
            s.load_ignored();
        }
        if let Some(Act::Unignore(id)) = act {
            s.unignore(id);
        }
    }
    if back {
        rail.set_category(crate::rail::Category::Privacy);
    } else if closed {
        rail.ignored = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_engine::operations::OperationError;

    fn list(ids: &[&str]) -> OperationResult {
        OperationResult::IgnoredUsers { result: Ok(ids.iter().map(|s| s.to_string()).collect()) }
    }

    fn ids(s: &mut State) -> Vec<(String, String)> {
        s.rows().unwrap().iter().map(|u| (u.user_id.clone(), u.name.clone())).collect()
    }

    #[test]
    fn one_removal_at_a_time_until_the_list_is_back() {
        let mut s = State::default();
        assert!(!s.changed(), "nothing on file, nothing to read again");
        s.answer(&list(&["@a:x", "@b:x"]));
        let ada = UserProfile { user_id: "@a:x".into(), name: "Ada".into(), avatar: None, verified: None, ignored: None };
        s.answer(&OperationResult::Profile { user_id: "@a:x".into(), result: Ok(ada) });
        assert!(s.unignore("@b:x".into()).is_some());
        assert!(s.unignore("@a:x".into()).is_none(), "a second removal would write the old list back");
        s.answer(&OperationResult::Ignored { user_id: "@b:x".into(), ignore: false, result: Ok(()) });
        assert_eq!(ids(&mut s), [("@a:x".to_owned(), "Ada".to_owned())]);
        assert!(s.removing.is_some());
        assert!(s.changed());
        // The name already read stays through a new read.
        s.answer(&list(&["@a:x"]));
        assert_eq!(ids(&mut s), [("@a:x".to_owned(), "Ada".to_owned())]);
        assert!(s.unignore("@a:x".into()).is_some());
        s.answer(&OperationResult::Ignored { user_id: "@a:x".into(), ignore: false, result: Err(OperationError::Transport) });
        assert!(s.failed && s.removing.is_none());
        assert_eq!(ids(&mut s).len(), 1);
    }

    fn painted(state: &State) -> Vec<(String, egui::Rect)> {
        let ctx = crate::icons::test_context();
        let mut out = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300., 400.))), ..Default::default() };
            let mut frame = ctx.run_ui(input, |ui| { body(ui, state, &Default::default(), &matrix_desktop::DARK); });
            frame.textures_delta.clear();
            out = frame.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
                _ => None,
            }).collect();
        }
        out
    }

    #[test]
    fn rows_have_name_and_id_left_of_the_button_and_an_empty_list_says_so() {
        let mut s = State::default();
        s.answer(&list(&[]));
        assert_eq!(painted(&s).into_iter().map(|p| p.0).collect::<Vec<_>>(), [i18n::t("No ignored users")]);
        s.answer(&list(&["@a-very-long-localpart-of-somebody:example.org"]));
        let shown = painted(&s);
        let at = |text: &str| shown.iter().find(|p| p.0 == text).unwrap_or_else(|| panic!("{text} not in {shown:?}")).1;
        let button = at(i18n::t("Unignore"));
        assert!(at("@a-very-long-localpart-of-somebody:example.org").right() <= button.left(), "{shown:?}");
        assert!(button.right() <= 300.);
    }
}
