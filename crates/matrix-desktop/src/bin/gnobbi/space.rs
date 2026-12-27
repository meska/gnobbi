//! The selected space: the «⋮» menu of the list header and the window behind it (facts and «Stanze», or the members).
use matrix_desktop::i18n;
use crate::list::rgb;
use eframe::egui::{self, RichText, Sense, Vec2};
use matrix_desktop::{DesignTokens, SidebarRoom};
use matrix_domain::RoomScope;
use matrix_engine::operations::SpaceChildren;

impl SpaceView {
    /// A refused `m.space.child` from this window's «Aggiungi (N)» (not a menu action on another space): counted; true if it was.
    pub fn count_failed_add(&mut self, space: &RoomScope, added: bool) -> bool {
        let mine = added && &self.scope == space;
        self.add_failed += u32::from(mine);
        mine
    }
}

pub struct SpaceView {
    pub scope: RoomScope,
    pub members_page: bool,
    /// `None` until the engine answers; an error shows one line.
    pub children: Option<Result<SpaceChildren, ()>>,
    pub members: Option<crate::members::MemberList>,
    /// What is typed in the members page search.
    pub query: String,
    /// «Aggiungi stanza esistente» is open, with the filter and the rooms ticked so far.
    pub adding: Option<AddPick>,
    /// Rooms of the last «Aggiungi (N)» the server refused; shown as one line on the rooms page.
    pub add_failed: u32,
    /// The members page offers «Rendi amministratore» (opened by «Passa il ruolo di amministratore…»).
    pub promote: bool,
}

/// State of «Aggiungi stanza esistente»: the selection outlives the filter.
#[derive(Default)]
pub struct AddPick {
    pub filter: String,
    pub chosen: Vec<RoomScope>,
    pub focused: bool,
}

/// The vertical three-dot button (Phosphor); `label` is its screen-reader name.
pub fn dots(ui: &mut egui::Ui, _t: &DesignTokens, label: &str) -> egui::Response {
    crate::icons::button(ui, crate::icons::Icon::DotsThreeVertical, false, label)
}

/// «⋮» of the list header; draws nothing unless a space is selected.
pub fn menu(ui: &mut egui::Ui, session: &mut crate::session::Session, t: &DesignTokens) {
    let Some(scope) = session.sidebar.active_space().cloned() else { return };
    let resp = dots(ui, t, i18n::t("Space menu"));
    if resp.clicked() {
        session.space_facts_for(scope.clone());
    }
    let mut popup = egui::Popup::menu(&resp);
    // Test hook: GNOBBI_EGUI_VIEW=sp-menu shows the menu without a click.
    if matrix_desktop::hooks::var("GNOBBI_EGUI_VIEW").as_deref() == Ok("sp-menu") {
        popup = popup.open(true);
    }
    popup.show(|ui| crate::dir::popup(ui, |ui| {
        // The menu is as wide as its longest entry: wrapped, «amministratore» breaks in the middle of the word.
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        crate::list::menu_style(ui);
        // Opened by the keyboard or the hook: the click above did not ask.
        if !session.space_facts.as_ref().is_some_and(|(s, _)| *s == scope) {
            session.space_facts_for(scope.clone());
        }
        // Unknown yet (or the engine failed): not offered, no line.
        let block = session.space_facts.as_ref().and_then(|(_, c)| c.as_ref()).map(|c| leave_block(session.sidebar.rooms(), &scope, c));
        if ui.button(i18n::t("Space info")).clicked() {
            session.open_space(scope.clone(), false);
            ui.close();
        }
        if ui.button(i18n::t("Members")).clicked() {
            session.open_space(scope.clone(), true);
            ui.close();
        }
        // Also without rights: the panel then shows the access options read-only.
        if ui.button(i18n::t("Edit")).clicked() {
            session.open_edit_of(&scope);
            ui.close();
        }
        let facts = session.space_facts.as_ref().and_then(|(_, c)| c.as_ref());
        let (promote, delete) = (facts.is_some_and(can_promote), facts.is_some_and(can_delete));
        if promote && ui.button(i18n::t("Hand over the admin role…")).clicked() {
            session.open_promote(scope.clone());
            ui.close();
        }
        // Own rooms or last admin: no entry, rather than a dead one with a line explaining it.
        if block == Some(None) && ui.add_enabled(!session.sidebar.is_leaving(&scope), egui::Button::new(i18n::t("Leave space"))).clicked() {
            session.space_exit = Some((scope.clone(), false));
            ui.close();
        }
        if delete && ui.add_enabled(!session.space_deleting, egui::Button::new(RichText::new(i18n::t("Delete space")).color(rgb(t.error)))).clicked() {
            session.space_delete = Some((scope.clone(), String::new()));
            ui.close();
        }
    }));
}

/// Confirmation of «Esci dallo spazio»: the name, the «Dimentica» switch, the two buttons.
pub fn exit_window(ctx: &egui::Context, session: &mut crate::session::Session, t: &DesignTokens) {
    let Some((scope, forget)) = &mut session.space_exit else { return };
    // Left or removed meanwhile: nothing to confirm.
    let Some(space) = session.sidebar.spaces().find(|r| r.scope == *scope) else {
        session.space_exit = None;
        return;
    };
    let question = crate::list::leave_question(&space.name);
    let step = crate::list::confirm_modal(ctx, egui::Id::new("space-exit"), &question, i18n::t("Leave"), |ui| { crate::settings::switch(ui, i18n::t("Forget"), forget, t); });
    if let Some(go) = step {
        let (scope, forget) = session.space_exit.take().expect("checked above");
        if go {
            session.leave_space(scope, forget);
        }
    }
}

/// «Elimina spazio»: only the last admin who may edit the space (the engine checks again).
pub fn can_delete(c: &SpaceChildren) -> bool {
    c.last_owner && c.editable
}

/// «Passa il ruolo di amministratore…»: only while the user is the last admin and someone else is in.
pub fn can_promote(c: &SpaceChildren) -> bool {
    c.last_owner && c.other_members > 0
}

/// The typed name has to be the space's own (surrounding blanks ignored, case kept).
pub fn name_confirmed(typed: &str, name: &str) -> bool {
    !name.trim().is_empty() && typed.trim() == name.trim()
}

/// Window of «Elimina spazio»: consequences, the name to type, the red button. Then the report of what was done.
pub fn delete_window(ctx: &egui::Context, session: &mut crate::session::Session, t: &DesignTokens) {
    if let Some((name, result)) = &session.space_report {
        let mut close = false;
        let closed = crate::dialog::show(ctx, "space-report", i18n::t("Delete space"), egui::Order::Foreground, true, |ui| {
            ui.add(egui::Label::new(RichText::new(crate::list::clean_single_line(name)).strong()).truncate());
            match result {
                Err(_) => drop(ui.colored_label(rgb(t.error), i18n::t("Failed, no change guaranteed: try again"))),
                Ok(d) => {
                    ui.label(i18n::t("Rooms unlinked: {n}").replace("{n}", &d.unlinked.to_string()));
                    if d.unlink_failed > 0 {
                        ui.colored_label(rgb(t.error), i18n::t("Rooms not unlinked: {n}").replace("{n}", &d.unlink_failed.to_string()));
                    }
                    ui.label(i18n::t("Members removed: {n}").replace("{n}", &d.kicked.to_string()));
                    match &d.kick_failed {
                        None => drop(ui.colored_label(rgb(t.error), i18n::t("Member list not read"))),
                        Some(f) if !f.is_empty() => drop(ui.colored_label(rgb(t.error), i18n::t("Not removed: {names}").replace("{names}", &f.join(", ")))),
                        Some(_) => {}
                    }
                    match &d.left {
                        Some(Ok(_)) => drop(ui.label(i18n::t("Space left and forgotten"))),
                        Some(Err(_)) => drop(ui.colored_label(rgb(t.error), i18n::t("Space not left: try again"))),
                        None => drop(ui.colored_label(rgb(t.error), i18n::t("Space not left: members remain"))),
                    }
                }
            }
            ui.add_space(8.);
            close = ui.button(i18n::t("Close")).clicked();
        });
        if close || closed {
            session.space_report = None;
        }
        return;
    }
    let Some((scope, typed)) = &mut session.space_delete else { return };
    let Some(space) = session.sidebar.spaces().find(|r| r.scope == *scope) else {
        session.space_delete = None;
        return;
    };
    let facts = session.space_facts.as_ref().filter(|(s, _)| s == scope).and_then(|(_, c)| c.as_ref());
    let (rooms, people) = facts.map_or((0, 0), |c| (c.children.len(), c.other_members));
    let (mut go, mut cancel) = (false, false);
    let busy = session.space_deleting;
    let closed = crate::dialog::show(ctx, "space-delete", i18n::t("Delete space"), egui::Order::Foreground, !busy, |ui| {
        ui.add(egui::Label::new(RichText::new(crate::list::clean_single_line(&space.name)).strong()).truncate());
        ui.add_space(4.);
        ui.label(i18n::t("Members who will be removed: {n}").replace("{n}", &people.to_string()));
        ui.label(i18n::t("Rooms unlinked (they stay existing): {n}").replace("{n}", &rooms.to_string()));
        ui.colored_label(rgb(t.error), i18n::t("This cannot be undone"));
        ui.add_space(4.);
        ui.add_enabled(!busy, crate::metrics::line(typed).hint_text(space.name.as_str()).desired_width(f32::INFINITY));
        ui.add_space(8.);
        let ready = name_confirmed(typed, &space.name) && !busy && facts.is_some();
        let (no, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), i18n::t("Delete space"), (!busy, ready), busy, crate::dialog::Tone::Danger);
        (cancel, go) = (no, yes.clicked());
    });
    cancel |= closed;
    let scope = scope.clone();
    if go {
        session.space_delete = None;
        session.delete_space(scope);
    } else if cancel {
        session.space_delete = None;
    }
}

/// Why «Esci dallo spazio» is not offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaveBlock {
    OwnRooms,
    LastAdmin,
}

/// `None` = the user may leave `space`. A space that is no longer in the list is already left: nothing blocks.
/// Child rooms count when the hierarchy says joined, or the list holds them (joined or invited).
pub fn leave_block(rooms: &[SidebarRoom], space: &RoomScope, children: &SpaceChildren) -> Option<LeaveBlock> {
    let info = &rooms.iter().find(|r| &r.scope == space)?.info;
    let own_child = children.children.iter().any(|c| c.joined)
        || rooms.iter().any(|r| r.scope.account_id == space.account_id && info.children.contains(&r.scope.room_id));
    if own_child {
        Some(LeaveBlock::OwnRooms)
    } else if children.last_owner {
        Some(LeaveBlock::LastAdmin)
    } else {
        None
    }
}

/// The leave itself is the engine's `leave_space` (handle, forget, already-left tolerance); the answer is `SpaceLeft`.
pub fn leave_command(scope: RoomScope, forget: bool) -> matrix_engine::operations::OperationCommand {
    matrix_engine::operations::OperationCommand::LeaveSpace { scope, forget }
}

/// Rooms the user is in that can still go under the space: no spaces, no invitations, not already a child.
fn candidates<'a>(rooms: &'a [SidebarRoom], children: &SpaceChildren) -> Vec<&'a SidebarRoom> {
    rooms.iter().filter(|r| !r.info.is_space && !r.info.pending() && !children.children.iter().any(|c| c.scope == r.scope)).collect()
}

/// The Matrix ID shown after a room's name: the peer's MXID for a DM, else the canonical alias, else the room ID.
fn id_label(room: &SidebarRoom) -> &str {
    room.info.dm_user_id.as_deref().or_else(|| room.info.aliases.iter().find(|a| !a.is_empty()).map(String::as_str)).unwrap_or_else(|| room.scope.room_id.as_str())
}

/// Case- and accent-insensitive match of `filter` on the name and on the ID; an empty filter matches everything.
fn matches_filter(filter: &str, name: &str, id: &str) -> bool {
    let q = matrix_desktop::quick_search::normalize(filter.trim());
    q.is_empty() || matrix_desktop::quick_search::normalize(name).contains(&q) || matrix_desktop::quick_search::normalize(id).contains(&q)
}

/// What «Aggiungi (N)» sends: the ticked rooms that are still in the list (one command each); a room that stopped being a candidate is dropped.
fn submit(chosen: Vec<RoomScope>, rooms: &[SidebarRoom], children: &SpaceChildren) -> Vec<RoomScope> {
    let open = candidates(rooms, children);
    chosen.into_iter().filter(|c| open.iter().any(|r| &r.scope == c)).collect()
}

/// Ticks `room` if it is not ticked, else unticks it.
fn toggle(chosen: &mut Vec<RoomScope>, room: &RoomScope) {
    match chosen.iter().position(|c| c == room) {
        Some(i) => drop(chosen.remove(i)),
        None => chosen.push(room.clone()),
    }
}

/// One row: checkbox, name, then «(id)» muted. The ID stays on the name's line when both fit whole; otherwise it moves to a second
/// muted line (ellipsis there), so the name is never cut by it. The whole row toggles.
fn pick_row(ui: &mut egui::Ui, name: &str, id: &str, mut on: bool, t: &DesignTokens) -> bool {
    let (text, muted) = (rgb(t.text), rgb(t.secondary));
    // A bare room ID says nothing to a person: only an alias or a user ID is shown (the filter still matches it).
    let id = if id.starts_with('!') { String::new() } else { format!("({id})") };
    let mut toggled = false;
    let row = ui.scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
        // The row is as wide as the list, so the empty part on the right ticks it too.
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            // A finger that only stops a fling does not tick the box either.
            // The theme's box nearly vanishes on the card: outline and tick in the theme's own colours.
            let boxed = ui.scope(|ui| {
                let widgets = &mut ui.visuals_mut().widgets;
                for w in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
                    w.bg_stroke = egui::Stroke::new(1.5, if on { rgb(t.accent) } else { muted });
                    w.bg_fill = if on { rgb(t.accent) } else { rgb(t.input) };
                    w.fg_stroke.color = rgb(t.on_accent);
                }
                ui.add(egui::Checkbox::without_text(&mut on))
            }).inner;
            if crate::touch_list::tapped(&boxed) {
                toggled = true;
            }
            let font = egui::TextStyle::Body.resolve(ui.style());
            let width = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), font.clone(), text).size().x;
            let inline = id.is_empty() || width(name) + ui.spacing().item_spacing.x + width(&id) <= ui.available_width();
            if inline {
                let mut job = egui::text::LayoutJob::default();
                job.append(name, 0., egui::TextFormat::simple(font.clone(), text));
                job.append(&id, ui.spacing().item_spacing.x, egui::TextFormat::simple(font.clone(), muted));
                // Not selectable: a selectable label takes the click before the row does.
                ui.add(egui::Label::new(job).selectable(false));
            } else {
                ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(name).color(text)).truncate().selectable(false));
                    ui.add(egui::Label::new(RichText::new(&id).size(12.).color(muted)).truncate().selectable(false));
                });
            }
        });
    });
    // The checkbox has no text of its own: the screen reader reads the room from the row.
    row.response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::CheckBox, true, on, format!("{name} {id}").trim_end().to_owned()));
    toggled || crate::touch_list::tapped(&row.response)
}

fn avatar(ui: &mut egui::Ui, avatars: &crate::timeline::Avatars, name: &str, mxc: Option<&str>, t: &DesignTokens) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.), Sense::hover());
    let initials: String = name.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase();
    crate::avatar::paint(ui, rect.center(), 32., rgb(crate::AVATAR), &crate::avatar::lookup(avatars, mxc), &initials, 12., rgb(t.on_accent));
}

pub fn window(ctx: &egui::Context, session: &mut crate::session::Session, t: &DesignTokens) {
    let Some(view) = &mut session.space_view else { return };
    // Another space picked in the rail, or the space left meanwhile: the window goes.
    let Some(space) = session.sidebar.spaces().find(|r| r.scope == view.scope).filter(|_| session.sidebar.active_space() == Some(&view.scope)) else {
        session.space_view = None;
        return;
    };
    let secondary = rgb(t.secondary);
    let (mut add, mut remove, mut member, mut promote, mut back) = (Vec::new(), None, None, None, false);
    let closed = crate::dialog::show(ctx, "space-view", &space.name, egui::Order::Foreground, true, |ui| {
        if view.members_page {
            match &mut view.members {
                None => drop(ui.vertical_centered(|ui| ui.spinner())),
                Some(members) => {
                    let admin = session.admin.as_ref().filter(|a| a.scope == view.scope);
                    // The list takes the fixed 360 pt minus what sits under it: «Bloccati» (scrolls on its own) or the failure line.
                    let tail = if view.promote { if session.moderation_failed { 24. } else { 0. } } else if crate::members::has_banned(admin) { 120. } else { 0. };
                    let out = ui.allocate_ui(egui::vec2(ui.available_width(), 360. - tail), |ui| {
                        ui.set_height(360. - tail);
                        crate::members::page(ui, members, &mut view.query, view.promote.then_some(&mut promote), admin, &session.user, &session.avatars, t)
                    }).inner;
                    (member, back) = (out.act, out.back);
                    if view.promote && session.moderation_failed {
                        ui.colored_label(rgb(t.error), i18n::t("Failed"));
                    } else if tail > 0. {
                        let area = egui::ScrollArea::vertical().id_salt("space-banned").max_height(tail).show(ui, |ui| crate::members::banned(ui, admin, &session.avatars, t));
                        crate::touch_list::after(ui.ctx(), &area);
                        member = area.inner.or(member.take());
                    }
                }
            }
            return;
        }
        let children = match &view.children {
            None => {
                ui.vertical_centered(|ui| ui.spinner());
                return;
            }
            Some(Err(())) => {
                ui.colored_label(rgb(t.error), i18n::t("Rooms not available"));
                return;
            }
            Some(Ok(children)) => children,
        };
        if let Some(pick) = &mut view.adding {
            ui.label(RichText::new(i18n::t("Add existing room")).strong());
            let field = crate::metrics::search(ui, [ui.available_width(), crate::metrics::button()], &mut pick.filter, i18n::t("Search"));
            if !std::mem::replace(&mut pick.focused, true) {
                field.request_focus();
            }
            let rooms: Vec<_> = candidates(session.sidebar.rooms(), children).into_iter().filter(|r| matches_filter(&pick.filter, &r.name, id_label(r))).collect();
            if rooms.is_empty() {
                ui.label(RichText::new(i18n::t("No rooms")).color(secondary));
            }
            // The list takes the whole dialog width, so the scrollbar sits on its edge.
            let area = egui::ScrollArea::vertical().max_height(300.).auto_shrink([false, true]).show(ui, |ui| {
                for room in rooms {
                    if pick_row(ui, &crate::list::clean_single_line(&room.name), &crate::list::clean_single_line(id_label(room)), pick.chosen.contains(&room.scope), t) {
                        toggle(&mut pick.chosen, &room.scope);
                    }
                }
            });
            crate::touch_list::after(ui.ctx(), &area);
            ui.add_space(8.);
            let label = i18n::t("Add ({n})").replace("{n}", &pick.chosen.len().to_string());
            let (cancel, yes) = crate::dialog::actions(ui, i18n::t("Cancel"), &label, (true, !pick.chosen.is_empty()), false, crate::dialog::Tone::Primary(t));
            if yes.clicked() {
                add = submit(std::mem::take(&mut pick.chosen), session.sidebar.rooms(), children);
            }
            if cancel || !add.is_empty() {
                view.adding = None;
                // Only a new send restarts the count: Cancel must not wipe the errors of the previous one.
                if !add.is_empty() {
                    view.add_failed = 0;
                }
            }
            return;
        }
        if let Some(topic) = space.info.topic.as_deref().filter(|t| !t.is_empty()) {
            ui.label(RichText::new(topic).color(secondary));
        }
        ui.label(RichText::new(i18n::plural(space.info.joined_members as u64, "{n} member", "{n} members")).color(secondary));
        ui.separator();
        ui.label(RichText::new(i18n::t("Rooms")).strong());
        if children.children.is_empty() {
            ui.label(RichText::new(i18n::t("No rooms")).color(secondary));
        }
        egui::ScrollArea::vertical().max_height(300.).show(ui, |ui| {
            for child in &children.children {
                ui.horizontal(|ui| {
                    avatar(ui, &session.avatars, &child.name, child.avatar_url.as_deref(), t);
                    ui.with_layout(crate::dir::row_rev(egui::Align::Center), |ui| {
                        if children.editable && ui.button(i18n::t("Remove")).clicked() {
                            remove = Some(child.scope.clone());
                        }
                        ui.with_layout(crate::dir::row(egui::Align::Center), |ui| {
                            // A room the user is not in is listed, greyed.
                            let name = RichText::new(crate::list::clean_single_line(&child.name)).color(if child.joined { rgb(t.text) } else { secondary });
                            ui.add(egui::Label::new(name).truncate());
                        });
                    });
                });
            }
        });
        if view.add_failed > 0 {
            ui.colored_label(rgb(t.error), i18n::t("Not added: {n}").replace("{n}", &view.add_failed.to_string()));
        }
        if children.editable {
            ui.add_space(8.);
            if ui.button(i18n::t("Add existing room")).clicked() {
                view.adding = Some(AddPick::default());
            }
        }
    });
    let space = view.scope.clone();
    if let Some(user) = promote {
        session.moderation_failed = false;
        session.moderate_in(space.clone(), user, matrix_engine::operations::Moderation::SetPower(100));
    }
    if closed || back {
        session.space_view = None;
    }
    // A row click opens nothing here: the profile card belongs to the room panel.
    if let Some(act) = member.filter(|a| !matches!(a, crate::members::Act::Profile(_))) {
        session.member_act(act);
    }
    for room in add {
        session.room_action(room, crate::session::RoomAction::AddTo(space.clone()));
    }
    if let Some(room) = remove {
        session.room_action(room, crate::session::RoomAction::RemoveFrom(space));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_pick_row_shows_an_alias_but_never_a_room_id() {
        use eframe::egui;
        let texts = |id: &str| {
            let ctx = crate::icons::test_context();
            let mut out = ctx.run_ui(Default::default(), |ui| { super::pick_row(ui, "Orto", id, false, &matrix_desktop::DARK); });
            out.textures_delta.clear();
            out.shapes.iter().filter_map(|c| match &c.shape { egui::Shape::Text(t) => Some(t.galley.text().to_owned()), _ => None }).collect::<String>()
        };
        assert_eq!(texts("!1tLUv:x.org"), "Orto");
        assert!(texts("#orto:x.org").contains("(#orto:x.org)"));
    }

    #[test]
    fn delete_and_promote_follow_the_last_admin_and_the_other_members() {
        use matrix_engine::operations::SpaceChildren;
        let c = |last_owner, editable, other_members| SpaceChildren { last_owner, editable, other_members, ..Default::default() };
        assert!(super::can_delete(&c(true, true, 0)) && !super::can_delete(&c(true, false, 3)) && !super::can_delete(&c(false, true, 3)));
        assert!(super::can_promote(&c(true, true, 1)) && !super::can_promote(&c(true, true, 0)) && !super::can_promote(&c(false, true, 5)));
        assert!(super::name_confirmed("  Casa ", "Casa") && !super::name_confirmed("casa", "Casa") && !super::name_confirmed("", "") && !super::name_confirmed("Cas", "Casa"));
    }

    #[test]
    fn only_joined_rooms_outside_the_space_can_be_added() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        use matrix_engine::operations::{SpaceChild, SpaceChildren};
        let scope = |id: &str| RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) };
        let room = |id: &str, is_space, invited| matrix_desktop::SidebarRoom {
            scope: scope(id),
            name: id.to_owned(),
            initials: String::new(),
            preview: String::new(),
            time: "",
            color: 0,
            unread: 0,
            info: matrix_engine::RoomInfo { is_space, invited, ..Default::default() },
        };
        let rooms = [room("!free:x", false, false), room("!child:x", false, false), room("!space:x", true, false), room("!invite:x", false, true)];
        let children = SpaceChildren { children: vec![SpaceChild { scope: scope("!child:x"), name: "c".into(), avatar_url: None, joined: true }], editable: true, last_owner: false, other_members: 0 };
        assert_eq!(super::candidates(&rooms, &children).iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["!free:x"]);
    }

    #[test]
    fn filter_ignores_case_and_accents_and_reads_name_and_id() {
        assert!(super::matches_filter("", "x", "y") && super::matches_filter("  ", "x", "y"));
        assert!(super::matches_filter("CAFFÈ", "Il caffe", "!a:x") && super::matches_filter("lucà", "Gruppo", "@Luca:mecomsrl.com"));
        assert!(!super::matches_filter("zzz", "Gruppo", "!a:x"));
    }

    #[test]
    fn id_label_prefers_dm_user_then_canonical_alias_then_room_id() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        let room = |dm: Option<&str>, aliases: &[&str]| matrix_desktop::SidebarRoom {
            scope: RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:x") },
            name: String::new(),
            initials: String::new(),
            preview: String::new(),
            time: "",
            color: 0,
            unread: 0,
            info: matrix_engine::RoomInfo { dm_user_id: dm.map(Into::into), aliases: aliases.iter().map(|a| (*a).into()).collect(), ..Default::default() },
        };
        assert_eq!(super::id_label(&room(Some("@luca:x"), &["#a:x"])), "@luca:x");
        assert_eq!(super::id_label(&room(None, &["#a:x", "#b:x"])), "#a:x");
        assert_eq!(super::id_label(&room(None, &[])), "!r:x");
    }

    #[test]
    fn toggle_ticks_and_unticks() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        let a = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!a:x") };
        let mut c = vec![];
        super::toggle(&mut c, &a);
        assert_eq!(c, [a.clone()]);
        super::toggle(&mut c, &a);
        assert!(c.is_empty());
    }

    #[test]
    fn leave_eligibility() {
        use matrix_domain::{AccountId, RoomId, RoomScope};
        use matrix_engine::operations::{SpaceChild, SpaceChildren};
        let scope = |id: &str| RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) };
        let room = |id: &str, is_space, invited, children: &[&str]| matrix_desktop::SidebarRoom {
            scope: scope(id),
            name: id.to_owned(),
            initials: String::new(),
            preview: String::new(),
            time: "",
            color: 0,
            unread: 0,
            info: matrix_engine::RoomInfo { is_space, invited, children: children.iter().map(|c| RoomId::new(*c)).collect(), ..Default::default() },
        };
        let none = SpaceChildren::default();
        let space = scope("!s:x");
        // No children of the user's: free to leave.
        let rooms = [room("!s:x", true, false, &["!c:x"]), room("!other:x", false, false, &[])];
        assert_eq!(super::leave_block(&rooms, &space, &none), None);
        // Child in the list (joined or invited), or joined per the hierarchy.
        let with_child = [room("!s:x", true, false, &["!c:x"]), room("!c:x", false, true, &[])];
        assert_eq!(super::leave_block(&with_child, &space, &none), Some(super::LeaveBlock::OwnRooms));
        let hierarchy = SpaceChildren { children: vec![SpaceChild { scope: scope("!c:x"), name: "c".into(), avatar_url: None, joined: true }], ..Default::default() };
        assert_eq!(super::leave_block(&rooms, &space, &hierarchy), Some(super::LeaveBlock::OwnRooms));
        // Last admin, only once the rooms are out of the way.
        let last = SpaceChildren { last_owner: true, ..Default::default() };
        assert_eq!(super::leave_block(&rooms, &space, &last), Some(super::LeaveBlock::LastAdmin));
        assert_eq!(super::leave_block(&with_child, &space, &last), Some(super::LeaveBlock::OwnRooms));
        // Already left: the space is gone from the list.
        assert_eq!(super::leave_block(&[room("!other:x", false, false, &[])], &space, &last), None);
    }
}

#[cfg(test)]
mod add_existing_tests {
    use super::*;
    use matrix_domain::{AccountId, RoomId};
    use matrix_engine::operations::{SpaceChild, SpaceChildren};

    fn scope(id: &str) -> RoomScope {
        RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) }
    }

    fn room(id: &str, name: &str, dm: Option<&str>, aliases: &[&str]) -> SidebarRoom {
        SidebarRoom {
            scope: scope(id),
            name: name.to_owned(),
            initials: String::new(),
            preview: String::new(),
            time: "",
            color: 0,
            unread: 0,
            info: matrix_engine::RoomInfo { dm_user_id: dm.map(Into::into), aliases: aliases.iter().map(|a| (*a).into()).collect(), ..Default::default() },
        }
    }

    /// The rows the dialog shows: the same pipeline as `window` (candidates, then the filter).
    fn visible<'a>(rooms: &'a [SidebarRoom], children: &SpaceChildren, filter: &str) -> Vec<&'a str> {
        candidates(rooms, children).into_iter().filter(|r| matches_filter(filter, &r.name, id_label(r))).map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn filter_finds_accented_names_from_plain_text_and_back() {
        assert!(matches_filter("Perche", "Perché", "!a:x"));
        assert!(matches_filter("perché", "PERCHE", "!a:x"));
        assert!(matches_filter("PERCHÉ", "perche", "!a:x"));
        // Composed and decomposed forms of the same letter agree.
        assert!(matches_filter("perche\u{301}", "Perch\u{e9}", "!a:x"));
        assert!(matches_filter("perch\u{e9}", "Perche\u{301}", "!a:x"));
        // A match inside the name, not only a prefix; the filter is trimmed.
        assert!(matches_filter("  erch ", "Perché", "!a:x"));
    }

    #[test]
    fn filter_reads_the_id_too_ignoring_case() {
        assert!(matches_filter("MECOMSRL", "Gruppo", "@luca:mecomsrl.com"));
        assert!(matches_filter("#CASA", "Gruppo", "#casa:x.org"));
        assert!(matches_filter("!AbC", "", "!abc:x"));
        assert!(!matches_filter("luca", "Gruppo", "@marco:x"));
    }

    #[test]
    fn filter_edge_cases_no_result_special_characters_and_huge_ids() {
        assert!(!matches_filter("zzz", "", ""));
        // Regex and glob characters are literal text, never patterns.
        for special in [".*", "[a-z]", "(", ")", "\\", "?", "*", "%", "_", "^$", "a|b", "c++", "{n}", "\u{0}", "😀"] {
            assert!(!matches_filter(special, "abc", "!abc:x"), "{special:?} must not match");
        }
        assert!(matches_filter("c++", "Corso C++", "!a:x") && matches_filter("😀", "Gruppo 😀", "!a:x") && matches_filter("[a-z]", "x [a-z] y", "!a:x"));
        // An ID of 10k characters: found by a piece from its tail, no panic; a longer filter than the text is no match.
        let id = format!("!{}:matrix.example.org", "a1B2".repeat(2_500));
        assert!(matches_filter("A1B2:MATRIX", "n", &id));
        assert!(matches_filter(&id.to_uppercase(), "n", &id));
        assert!(!matches_filter(&format!("{id}x"), "n", &id));
        assert!(!matches_filter(&"q".repeat(20_000), "n", &id));
        // Only whitespace is the same as no filter.
        assert!(matches_filter("\t \n", "", ""));
    }

    #[test]
    fn id_label_edge_cases() {
        assert_eq!(id_label(&room("!r:x", "n", Some("@luca:x"), &[])), "@luca:x");
        assert_eq!(id_label(&room("!r:x", "n", Some("@luca:x"), &["#a:x"])), "@luca:x");
        assert_eq!(id_label(&room("!r:x", "n", None, &["#canon:x", "#alt:x"])), "#canon:x");
        assert_eq!(id_label(&room("!r:x", "n", None, &[])), "!r:x");
        // Empty aliases are dropped; an alternative alias is shown when there is no canonical one.
        assert_eq!(id_label(&room("!r:x", "n", None, &[""])), "!r:x");
        assert_eq!(id_label(&room("!r:x", "n", None, &["", "#alt:x"])), "#alt:x");
        let long = format!("!{}:x", "z".repeat(5_000));
        assert_eq!(id_label(&room(&long, "n", None, &[])), long);
    }

    #[test]
    fn the_filter_narrows_the_rows_and_empty_or_no_match_is_handled() {
        let rooms = [room("!1:x", "Perché no", None, &[]), room("!2:x", "Casa", None, &["#casa:x.org"]), room("!3:x", "Luca", Some("@luca:mecom.com"), &[])];
        let none = SpaceChildren::default();
        assert_eq!(visible(&rooms, &none, ""), ["Perché no", "Casa", "Luca"]);
        assert_eq!(visible(&rooms, &none, "perche"), ["Perché no"]);
        assert_eq!(visible(&rooms, &none, "X.ORG"), ["Casa"]);
        assert_eq!(visible(&rooms, &none, "@luca"), ["Luca"]);
        assert!(visible(&rooms, &none, "nessuno").is_empty());
        assert!(visible(&[], &none, "").is_empty());
    }

    #[test]
    fn rooms_already_in_the_space_stay_out_of_the_list_whatever_the_filter() {
        let rooms = [room("!in:x", "Perché", None, &[]), room("!out:x", "Perché due", None, &[])];
        let children = SpaceChildren { children: vec![SpaceChild { scope: scope("!in:x"), name: "Perché".into(), avatar_url: None, joined: true }], editable: true, last_owner: false, other_members: 0 };
        assert_eq!(visible(&rooms, &children, "perche"), ["Perché due"]);
        assert_eq!(visible(&rooms, &children, ""), ["Perché due"]);
        assert!(visible(&rooms, &children, "!in:x").is_empty());
    }

    #[test]
    fn the_selection_survives_a_filter_change_and_hidden_rooms_stay_selected() {
        let rooms = [room("!a:x", "Alfa", None, &[]), room("!b:x", "Beta", None, &[]), room("!c:x", "Gamma", None, &[])];
        let none = SpaceChildren::default();
        let mut pick = AddPick::default();
        toggle(&mut pick.chosen, &scope("!a:x"));
        pick.filter = "beta".into();
        assert_eq!(visible(&rooms, &none, &pick.filter), ["Beta"]); // Alfa is hidden…
        toggle(&mut pick.chosen, &scope("!b:x"));
        pick.filter = "zzz".into();
        assert!(visible(&rooms, &none, &pick.filter).is_empty());
        pick.filter.clear();
        assert_eq!(visible(&rooms, &none, &pick.filter).len(), 3);
        assert_eq!(pick.chosen, [scope("!a:x"), scope("!b:x")]); // …yet still picked, in tick order.
        // Unticking a visible room leaves the hidden one alone.
        pick.filter = "beta".into();
        toggle(&mut pick.chosen, &scope("!b:x"));
        assert_eq!(pick.chosen, [scope("!a:x")]);
    }

    #[test]
    fn many_ticks_make_n_distinct_selections_and_adding_takes_them_all() {
        let mut chosen = Vec::new();
        assert!(chosen.is_empty()); // «Aggiungi» disabled: `!chosen.is_empty()` is the condition in `window`.
        for i in 0..50 {
            toggle(&mut chosen, &scope(&format!("!r{i}:x")));
        }
        // Two ticks on the same room cancel out; the same room ID of another account is another room.
        toggle(&mut chosen, &scope("!r7:x"));
        toggle(&mut chosen, &RoomScope { account_id: AccountId::new(2), room_id: RoomId::new("!r7:x") });
        assert_eq!(chosen.len(), 50);
        assert_eq!(chosen.iter().collect::<std::collections::HashSet<_>>().len(), 50);
        // What «Aggiungi (N)» sends: the whole list, once, and the pick is empty afterwards.
        let sent = std::mem::take(&mut chosen);
        assert_eq!(sent.len(), 50);
        assert!(chosen.is_empty());
    }

    /// One frame of `pick_row` in a `width` wide panel, with the clicks given; `(toggled, row height)`.
    fn row(name: &str, id: &str, width: f32, click: Option<f32>) -> (bool, f32) {
        let ctx = crate::icons::test_context();
        let t = matrix_desktop::Theme::Day.tokens();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.));
        let (mut toggled, mut height) = (false, 0.);
        let mut frame = |events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                ui.set_width(width - 20.);
                let top = ui.cursor().top();
                toggled |= pick_row(ui, name, id, false, &t);
                height = ui.min_rect().bottom() - top;
            });
            output.textures_delta.clear();
        };
        frame(vec![]);
        if let Some(x) = click {
            let at = egui::pos2(x, ui_top() + 8.);
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            frame(vec![egui::Event::PointerMoved(at)]);
            frame(vec![button(true)]);
            frame(vec![button(false)]);
        }
        (toggled, height)
    }

    fn ui_top() -> f32 {
        8.
    }

    #[test]
    fn a_row_with_a_huge_id_or_name_renders_and_clicking_it_toggles() {
        for (name, id, width) in [("Casa", "!a:x", 340.), ("Casa", &"x".repeat(10_000), 340.), (&"N".repeat(5_000), &"y".repeat(5_000), 340.), ("", "", 340.), ("Casa", "!a:x", 40.)] {
            let (toggled, height) = row(name, id, width, None);
            assert!(!toggled, "no click, no toggle");
            assert!(height.is_finite() && height < 200., "the row stays compact: {height}");
        }
        let long = "x".repeat(10_000);
        assert!(row("Casa", "!a:x", 340., Some(14.)).0, "the checkbox ticks");
        assert!(row("Casa", &long, 340., Some(14.)).0 && row("Casa", &long, 340., Some(40.)).0 && row("Casa", &long, 340., Some(320.)).0, "stacked row: whole width");
    }

    // Inline layout (name and ID on one line): the name, the ID and the empty part on the right all tick the row.
    #[test]
    fn clicking_anywhere_on_a_one_line_row_toggles_it() {
        for x in [40., 80., 250., 320.] {
            assert!(row("Casa", "!a:x", 340., Some(x)).0, "click at x={x} must tick the row");
        }
    }

    #[test]
    fn n_ticked_rooms_send_n_commands_and_stale_ones_are_dropped() {
        let rooms: Vec<_> = (0..5).map(|i| room(&format!("!r{i}:x"), "n", None, &[])).collect();
        let mut chosen: Vec<_> = rooms.iter().map(|r| r.scope.clone()).collect();
        let none = SpaceChildren::default();
        assert_eq!(submit(chosen.clone(), &rooms, &none), chosen);
        // One room became a child meanwhile, another is no longer known: neither is sent.
        let child = SpaceChildren { children: vec![SpaceChild { scope: scope("!r1:x"), name: String::new(), avatar_url: None, joined: true }], ..Default::default() };
        chosen.push(scope("!gone:x"));
        assert_eq!(submit(chosen, &rooms, &child).len(), 4);
    }

    #[test]
    fn only_refusals_of_this_windows_add_are_counted_and_cancel_keeps_them() {
        let mut v = SpaceView { scope: scope("!s:x"), members_page: false, children: None, members: None, query: String::new(), adding: None, add_failed: 0, promote: false };
        assert!(v.count_failed_add(&scope("!s:x"), true) && v.count_failed_add(&scope("!s:x"), true));
        assert!(!v.count_failed_add(&scope("!s:x"), false), "not from «Aggiungi (N)»");
        assert!(!v.count_failed_add(&scope("!other:x"), true), "another space");
        assert_eq!(v.add_failed, 2);
    }

    /// The «Add existing room» rows under a finger: only a still tap on the checkbox or on the rest of the row ticks.
    fn pick_pad() -> crate::touch_list::pad::Pad {
        let t = matrix_desktop::Theme::Day.tokens();
        crate::touch_list::pad::Pad::new(move |ui, range, seen| {
            for i in range {
                let ticked = ui.allocate_ui(egui::vec2(ui.available_width(), crate::touch_list::pad::ROW_H), |ui| pick_row(ui, &format!("Casa {i}"), "!a:x", false, &t)).inner;
                seen.tapped.set(seen.tapped.get() | ticked);
            }
        })
    }

    #[test]
    fn pick_rows_tick_on_a_still_tap_but_not_on_a_drag_or_the_finger_that_stops_a_fling() {
        for x in [20., 200.] {
            let (row, away) = (egui::pos2(x, 90.), egui::vec2(0., 20.));
            let mut pad = pick_pad();
            pad.down(row);
            pad.drag(row, row - away, 4);
            pad.wait(0.2);
            pad.up(row - away);
            assert!(!pad.seen.tapped.get() && pad.offset > 0., "x={x}: dragging the list ticks nothing");
            let mut pad = pick_pad();
            pad.fling();
            pad.down(row);
            pad.wait(0.2);
            pad.up(row);
            assert!(!pad.seen.tapped.get(), "x={x}: the finger that stops a fling ticks nothing");
            let mut pad = pick_pad();
            pad.down(row);
            pad.wait(0.15);
            pad.up(row);
            assert!(pad.seen.tapped.get(), "x={x}: a still tap ticks");
        }
    }
}
