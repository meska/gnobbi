//! Every room/space chooser: the list takes the height of the screen (no pixel cap), the buttons sit at the bottom
//! and each row has the picture, or the initials, before the name.
use crate::session::Session;
use eframe::egui::{self, Rect, Vec2, accesskit::Role, epaint::Shape};
use matrix_desktop::{AppDirs, DARK};
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::operations::{SearchState, SpaceChildren, SpaceChoices, SpaceRef, UserHit};
use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};

const PHONE: Vec2 = Vec2::new(436., 900.);
const ROOMS: usize = 14;

fn scope(id: &str) -> RoomScope {
    RoomScope { account_id: AccountId::new(1), room_id: RoomId::new(id) }
}

/// Initials «QA», «QB», …: nothing else on these screens starts with a Q.
fn name(i: usize) -> String {
    format!("Quadro {}", char::from(b'A' + (i % 26) as u8))
}

fn session(spaces: bool, count: usize) -> Session {
    let dir = std::env::temp_dir().join(format!("gnobbi-picker-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
    let _ = std::fs::remove_dir_all(&dir);
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    for i in 0..count {
        let info = RoomInfo { is_space: spaces, joined_members: 3, preview: Some("x".into()), ..Default::default() };
        s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(&format!("!{i}:x")), name: name(i), unread: 0, info })));
    }
    s
}

struct Screen {
    /// `(role, name, rect)` as the screen reader sees it.
    nodes: Vec<(Role, String, Rect)>,
    /// Where each row's initials («Q…») are painted inside their clip: the rows really on screen.
    shown: Vec<Rect>,
}

impl Screen {
    fn node(&self, name: &str) -> Rect {
        self.nodes.iter().find(|n| n.1 == name).unwrap_or_else(|| panic!("no «{name}» in {:?}", self.nodes)).2
    }

    /// Rows named «Quadro …», drawn or clipped.
    fn rows(&self) -> Vec<Rect> {
        self.nodes.iter().filter(|n| n.1.starts_with("Quadro ")).map(|n| n.2).collect()
    }
}

fn run(size: Vec2, touch: bool, draw: impl FnMut(&egui::Context)) -> Screen {
    run_with(size, touch, None, draw)
}

fn run_with(size: Vec2, touch: bool, safe: Option<egui::SafeAreaInsets>, mut draw: impl FnMut(&egui::Context)) -> Screen {
    crate::mobile::FORCE_TOUCH.set(touch);
    let ctx = crate::icons::test_context();
    ctx.enable_accesskit();
    crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
    let mut out = egui::FullOutput::default();
    for frame in 0..8 {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)), time: Some(f64::from(frame)), safe_area_insets: safe, ..Default::default() };
        out = ctx.run_ui(input, |ui| draw(ui.ctx()));
        out.textures_delta.clear();
    }
    crate::mobile::FORCE_TOUCH.set(false);
    let shown = out.shapes.iter().filter_map(|c| match &c.shape {
        Shape::Text(t) if t.galley.text().len() == 2 && t.galley.text().starts_with('Q') => {
            let at = c.shape.visual_bounding_rect();
            c.clip_rect.contains_rect(at).then_some(at)
        }
        _ => None,
    }).collect();
    let nodes = out.platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes).filter_map(|(_, n)| {
        let b = n.bounds()?;
        Some((n.role(), n.label().or(n.value())?.to_owned(), Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
    }).collect();
    Screen { nodes, shown }
}

/// «Add to a space» over `count` spaces.
fn space_picker(size: Vec2, touch: bool, count: usize) -> Screen {
    let mut s = session(true, count);
    let room = scope("!room:x");
    let addable = (0..count).map(|i| SpaceRef { scope: scope(&format!("!{i}:x")), name: name(i), editable: true }).collect();
    s.space_choices = Some((room.clone(), Some(SpaceChoices { addable, containing: Vec::new() })));
    s.space_pick = Some((room, None));
    run(size, touch, |ctx| crate::list::space_picker(ctx, &mut s, &DARK))
}

/// «Add existing room» of a space, over `count` rooms.
fn add_room(size: Vec2, touch: bool, count: usize) -> Screen {
    let mut s = session(false, count);
    let space = scope("!space:x");
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: space.clone(), name: "Spazio".into(), unread: 0, info: RoomInfo { is_space: true, ..Default::default() } })));
    s.sidebar.set_space(Some(space.clone()));
    s.open_space(space, false);
    let view = s.space_view.as_mut().expect("space window");
    view.children = Some(Ok(SpaceChildren { editable: true, ..Default::default() }));
    view.adding = Some(crate::space::AddPick { focused: true, ..Default::default() });
    run(size, touch, |ctx| crate::space::window(ctx, &mut s, &DARK))
}

/// A phone: the buttons are at the bottom of the screen and every row is on screen above them.
fn check_phone(screen: &Screen, action: &str, rows: usize) {
    let button = screen.node(action);
    assert!(button.bottom() >= PHONE.y - 24. && button.bottom() <= PHONE.y, "the buttons sit at the bottom: {button:?}");
    let seen = screen.shown.iter().filter(|r| r.bottom() <= button.top()).count();
    assert_eq!(seen, rows, "the list uses the height of the screen, each row with its initials");
    assert!(screen.rows().iter().all(|r| r.height() >= 44.), "touch rows: {:?}", screen.rows());
}

/// A desktop window: the card grows with the window (more than the old 260/300 pt of rows) and never leaves it.
fn check_desktop(open: impl Fn(Vec2) -> Screen, action: &str) {
    for h in [500., 1000.] {
        let screen = open(Vec2::new(1280., h));
        let button = screen.node(action);
        assert!(button.bottom() <= h, "{h}: the buttons stay in the window: {button:?}");
        let span = screen.shown.iter().fold(0f32, |m, r| m.max(r.bottom())) - screen.shown.iter().fold(f32::MAX, |m, r| m.min(r.top()));
        assert!(span > if h > 600. { 450. } else { 150. }, "{h}: list {span} pt");
    }
}

#[test]
fn add_to_a_space_fills_a_phone_and_shows_avatars() {
    let screen = space_picker(PHONE, true, 12);
    check_phone(&screen, "Add", 12);
}

#[test]
fn add_to_a_space_grows_with_the_desktop_window() {
    check_desktop(|size| space_picker(size, false, 40), "Add");
    let few = space_picker(Vec2::new(1280., 1000.), false, 2);
    assert!(few.node("Add").bottom() < 700., "a short list makes a short card: {:?}", few.node("Add"));
}

#[test]
fn add_existing_room_fills_a_phone_and_shows_avatars() {
    let screen = add_room(PHONE, true, ROOMS - 2);
    check_phone(&screen, "Add (0)", ROOMS - 2);
}

#[test]
fn add_existing_room_grows_with_the_desktop_window() {
    check_desktop(|size| add_room(size, false, 40), "Add (0)");
}

/// «Invite» and the «Direct» tab of «New chat» share the people list: no pixel cap either.
#[test]
fn people_to_invite_fill_a_phone() {
    let mut s = session(false, 0);
    let hits = (0..14).map(|i| UserHit { user_id: format!("@{i}:x"), display_name: Some(name(i)), avatar_url: None }).collect();
    s.users = SearchState::Results { hits, direct: None };
    let screen = run(PHONE, true, |ctx| {
        crate::dialog::show(ctx, "people-test", "Invite", egui::Order::Foreground, true, |ui| {
            crate::newchat::people(ui, &mut s, &DARK);
        });
    });
    assert_eq!(screen.shown.len(), 14, "the list is not cut at 260 pt, each row with its initials");
}

/// Phone 436×900 with the keyboard up: «New chat» → «Direct» opens on an empty search, then the results arrive. The keyboard is
/// already out of the safe area, so the list takes everything down to the keys and no row is cut with room to spare.
#[test]
fn search_results_that_arrive_late_fill_the_room_above_the_keyboard() {
    const KEYS: f32 = 336.;
    let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    for (size, touch, count) in [(PHONE, true, 1), (PHONE, true, 14), (Vec2::new(1280., 800.), false, 14)] {
        let keys = if touch { KEYS } else { 0. };
        let bottom = size.y - keys;
        let mut s = session(false, 0);
        let mut form = crate::newchat::Form::default();
        let insets = egui::SafeAreaInsets(egui::epaint::MarginF32 { top: 59., bottom: keys, ..Default::default() });
        crate::mobile::set_keyboard(keys);
        let screen = run_with(size, touch, touch.then_some(insets), |ctx| {
            if ctx.cumulative_frame_nr() == 4 {
                let hits = (0..count).map(|i| UserHit { user_id: format!("@{i}:x"), display_name: Some(name(i)), avatar_url: None }).collect();
                s.users = SearchState::Results { hits, direct: None };
            }
            crate::newchat::show(ctx, &mut s, &mut form, &DARK);
        });
        crate::mobile::set_keyboard(0.);
        let shown: Vec<_> = screen.shown.iter().filter(|r| r.bottom() <= bottom).collect();
        let last = shown.iter().fold(0f32, |m, r| m.max(r.bottom()));
        if count == 1 {
            assert_eq!(shown.len(), 1, "{size:?}: the one result is whole: {:?}", screen.rows());
        } else if touch {
            assert!(last >= bottom - 80., "{size:?}: {} rows, the list stops at {last}, the keys start at {bottom}", shown.len());
        } else {
            assert!(shown.len() >= 7, "{size:?}: a late list makes a tall card, {} rows", shown.len());
        }
    }
}

/// Phone 436×900: «Members» of a space takes the page down to the keyboard (or the bottom), also with «Banned» or the failure
/// line under it; the desktop card keeps its 360 pt.
#[test]
fn space_members_fill_the_room_above_the_keyboard() {
    use matrix_engine::operations::{BannedMember, Member, MemberPermissions};
    let _one = crate::mobile::KEYBOARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let open = |size: Vec2, touch: bool, keys: f32, banned: bool, failed: bool| {
        let mut s = session(false, 0);
        let space = scope("!space:x");
        s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: space.clone(), name: "Spazio".into(), unread: 0, info: RoomInfo { is_space: true, ..Default::default() } })));
        s.sidebar.set_space(Some(space.clone()));
        s.open_space(space.clone(), true);
        let rows = (0..24).map(|i| Member { user_id: format!("@{i}:x"), name: name(i), avatar: None, role: matrix_domain::role::MemberRole::Member }).collect();
        let view = s.space_view.as_mut().expect("space window");
        view.members = Some(crate::members::MemberList::new(space.clone(), rows, "@me:x", &Default::default(), Default::default()));
        view.promote = failed;
        s.moderation_failed = failed;
        if banned {
            let out = vec![BannedMember { user_id: "@z:x".into(), name: "Zeta".into(), avatar: None, reason: None }];
            s.admin = Some(crate::members::Admin { scope: space, perms: MemberPermissions { can_invite: false, can_kick: true, can_ban: true }, banned: Ok(out), dialog: None, inviting: false, busy: false, failed: false });
        }
        let insets = egui::SafeAreaInsets(egui::epaint::MarginF32 { top: 59., bottom: keys, ..Default::default() });
        crate::mobile::set_keyboard(keys);
        let screen = run_with(size, touch, touch.then_some(insets), |ctx| crate::space::window(ctx, &mut s, &DARK));
        crate::mobile::set_keyboard(0.);
        screen
    };
    let last = |screen: &Screen| screen.shown.iter().fold(0f32, |m, r| m.max(r.bottom()));
    for keys in [336., 0.] {
        let bottom = PHONE.y - keys;
        let plain = open(PHONE, true, keys, false, false);
        assert!(last(&plain) <= bottom && last(&plain) >= bottom - 80., "keys {keys}: the list stops at {}, the room ends at {bottom}", last(&plain));
        let banned = open(PHONE, true, keys, true, false);
        let title = banned.node("Banned");
        assert!(last(&banned) <= title.top() && last(&banned) >= title.top() - 96., "keys {keys}: the list stops at {}, «Banned» is at {title:?}", last(&banned));
        assert!(banned.node("Unban").bottom() <= bottom && title.top() >= bottom - 140., "keys {keys}: «Banned» sits at the end of the page: {title:?}");
        let failed = open(PHONE, true, keys, false, true).node("Failed");
        assert!(failed.bottom() <= bottom && failed.bottom() >= bottom - 40., "keys {keys}: the failure line sits at the end of the page: {failed:?}");
    }
    let card = open(Vec2::new(1280., 800.), false, 0., false, false);
    let span = last(&card) - card.shown.iter().fold(f32::MAX, |m, r| m.min(r.top()));
    assert!(span > 200. && span <= 360., "the card keeps its 360 pt of rows: {span}");
}
