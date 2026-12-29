//! «Edit» and the edit form follow the power levels: no rights (or not yet known), one right, all of them, and a live change.
use super::*;
use matrix_engine::{EditRights, ModerationRights};
use matrix_engine::operations::OperationCommand;

const NONE: EditRights = EditRights { name: false, topic: false, avatar: false, access: false };
const NAME: EditRights = EditRights { name: true, topic: false, avatar: false, access: false };
const ACCESS: EditRights = EditRights { name: false, topic: false, avatar: false, access: true };
const ALL: EditRights = EditRights { name: true, topic: true, avatar: true, access: true };

fn levels(s: &mut Session, edit_rights: EditRights) {
    let info = RoomInfo { joined_members: 2, preview: Some("x".into()), topic: Some("Tema".into()), edit_rights, ..Default::default() };
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: bots(), name: "Bots".into(), unread: 0, info })));
}

/// The labels (or values) of every node the accessibility tree names, after `draw` settled.
fn seen(mut draw: impl FnMut(&mut egui::Ui)) -> Vec<String> {
    let ctx = crate::icons::test_context();
    ctx.enable_accesskit();
    let mut seen = vec![];
    for _ in 0..3 {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 900.))), ..Default::default() };
        let mut out = ctx.run_ui(input, &mut draw);
        out.textures_delta.clear();
        seen = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter_map(|(_, n)| n.label().or(n.value()).map(str::to_owned)).collect();
    }
    seen
}

fn info_page(s: &Session) -> Vec<String> {
    let room = s.sidebar.rooms().iter().find(|r| r.scope == bots()).expect("room");
    let (mut input, mut status) = (String::new(), matrix_desktop::StatusChoice::default());
    seen(|ui| {
        let mut aliases = crate::info::AliasView { data: None, error: None, input: &mut input, action: None };
        crate::info::show(ui, room, None, false, None, None, "@me:t.invalid", None, &mut aliases, (&mut status, 0), false, None, &s.avatars, None, &matrix_desktop::DARK);
    })
}

fn form(s: &mut Session) -> Vec<String> {
    seen(|ui| crate::roomedit::window(ui.ctx(), s, None, &matrix_desktop::DARK))
}

fn has(seen: &[String], label: &str) -> bool {
    seen.iter().any(|l| l == label)
}

#[test]
fn the_pencil_needs_a_right_and_follows_the_levels_live() {
    let mut s = session();
    // Not known yet: the summary carries the default.
    assert!(!has(&info_page(&s), "Edit"), "unknown rights offer «Edit»");
    for (rights, offered) in [(NONE, false), (NAME, true), (ACCESS, true), (ALL, true), (NONE, false)] {
        levels(&mut s, rights);
        assert_eq!(has(&info_page(&s), "Edit"), offered, "{rights:?}");
    }
}

#[test]
fn the_form_does_not_open_without_a_right() {
    let mut s = session();
    levels(&mut s, NONE);
    s.open_edit_of(&bots());
    assert!(s.edit.is_none());
}

#[test]
fn the_form_has_only_the_editable_fields_and_closes_when_the_last_right_goes() {
    let mut s = session();
    levels(&mut s, ALL);
    s.open_edit_of(&bots());
    let all = form(&mut s);
    assert!(has(&all, "Bots") && has(&all, "Tema") && has(&all, "Choose photo…"), "{all:?}");
    levels(&mut s, NAME);
    let name = form(&mut s);
    assert!(has(&name, "Bots") && !has(&name, "Tema") && !has(&name, "Choose photo…"), "{name:?}");
    levels(&mut s, NONE);
    form(&mut s);
    assert!(s.edit.is_none());
}

#[test]
fn changed_levels_ask_again_what_was_read_under_the_old_ones() {
    let mut s = session();
    levels(&mut s, ALL);
    s.admin_for(Some(bots()));
    s.aliases_requested = Some(bots());
    s.open_edit_of(&bots());
    s.space_view = Some(crate::space::SpaceView { scope: bots(), members_page: false, children: None, members: None, query: String::new(), adding: None, add_failed: 0, promote: false });
    s.draft_scope = Some(bots());
    s.op_queue.clear();
    let mut info = s.sidebar.rooms().iter().find(|r| r.scope == bots()).expect("room").info.clone();
    let upsert = |info: RoomInfo| RoomListDiff::Upsert(Box::new(RoomSummary { scope: bots(), name: "Bots".into(), unread: 0, info }));
    s.apply_room_diff(upsert(info.clone()));
    assert!(s.op_queue.is_empty(), "nothing changed, nothing asked");
    info.moderation = ModerationRights { pin: true, ..Default::default() };
    s.apply_room_diff(upsert(info));
    assert!(s.pins_may);
    let asked = |f: fn(&OperationCommand) -> bool| s.op_queue.iter().any(f);
    assert!(asked(|c| matches!(c, OperationCommand::MemberPermissions { .. })));
    assert!(asked(|c| matches!(c, OperationCommand::Aliases { .. })));
    assert!(asked(|c| matches!(c, OperationCommand::Access { set: None, .. })));
    assert!(asked(|c| matches!(c, OperationCommand::Visibility { set: None, .. })));
    assert!(asked(|c| matches!(c, OperationCommand::SpaceChildren { .. })));
}

#[test]
fn the_space_menu_has_edit_only_with_a_right() {
    for (rights, offered) in [(NONE, false), (ACCESS, true)] {
        let mut s = session();
        let info = RoomInfo { is_space: true, edit_rights: rights, ..Default::default() };
        s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: bots(), name: "Team".into(), unread: 0, info })));
        s.sidebar.set_space(Some(bots()));
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let mut shown: Vec<(String, egui::Pos2)> = vec![];
        let mut run = |events: Vec<egui::Event>, s: &mut Session, shown: &mut Vec<(String, egui::Pos2)>| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 900.))), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| crate::space::menu(ui, s, &matrix_desktop::DARK));
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                *shown = update.nodes.into_iter().filter_map(|(_, n)| {
                    let b = n.bounds()?;
                    Some((n.label()?.to_owned(), egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32)))
                }).collect();
            }
        };
        run(vec![], &mut s, &mut shown);
        let at = shown.iter().find(|(l, _)| l == "Space menu").expect("dots").1;
        for pressed in [true, false] {
            run(vec![egui::Event::PointerMoved(at), egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }], &mut s, &mut shown);
        }
        for _ in 0..2 {
            run(vec![], &mut s, &mut shown);
        }
        assert!(shown.iter().any(|(l, _)| l == "Space info"), "menu open: {shown:?}");
        assert_eq!(shown.iter().any(|(l, _)| l == "Edit"), offered, "{rights:?}: {shown:?}");
    }
}

#[test]
fn a_right_lost_with_the_form_open_hides_its_field_and_keeps_it_out_of_the_save() {
    use matrix_engine::operations::{AccessInfo, VisibilityInfo};
    const TOPIC: EditRights = EditRights { name: false, topic: true, avatar: false, access: false };
    const SWITCH: &str = "Show in the public directory";
    let mut s = session();
    levels(&mut s, ALL);
    s.open_edit_of(&bots());
    let e = s.edit.as_mut().expect("form");
    e.access = Some(AccessInfo { current: "invite".into(), offered: vec!["public".into(), "knock".into(), "invite".into()], can_change: true });
    e.visibility = Some(Ok(VisibilityInfo { listed: true, can_change: true }));
    (e.name, e.topic, e.join) = ("Altro".into(), "Nuovo".into(), "public".into());
    let all = form(&mut s);
    assert!(has(&all, "Altro") && has(&all, "Nuovo") && has(&all, "Public") && has(&all, SWITCH), "{all:?}");
    levels(&mut s, TOPIC);
    let topic = form(&mut s);
    assert!(has(&topic, "Nuovo"), "{topic:?}");
    for gone in ["Altro", "Bots", "Public", SWITCH] {
        assert!(!has(&topic, gone), "{gone}: {topic:?}");
    }
    let e = s.edit.as_ref().expect("form");
    assert_eq!((e.name.as_str(), e.topic.as_str(), e.join.as_str()), ("Bots", "Nuovo", "invite"), "what «Save» would send");
    levels(&mut s, NAME);
    form(&mut s);
    assert_eq!(s.edit.as_ref().expect("form").topic, "Tema");
}
