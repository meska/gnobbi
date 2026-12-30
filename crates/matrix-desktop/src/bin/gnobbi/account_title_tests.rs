//! Every window that joins or starts a chat shows, before its title, the account that will do it.
use crate::session::Session;
use eframe::egui::{self, Rect, accesskit::Role};
use matrix_desktop::{AppDirs, DARK, i18n};

fn session(name: &str) -> Session {
    let dir = std::env::temp_dir().join(format!("gnobbi-title-{name}-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
    let _ = std::fs::remove_dir_all(&dir);
    s.sidebar = matrix_desktop::Sidebar::connected(matrix_domain::AccountId::new(1));
    s.account_name = name.to_owned();
    s
}

/// `(role, name, rect)` after a few frames of `draw` on `ctx`, which keeps the window open between calls.
fn nodes(ctx: &egui::Context, width: f32, mut draw: impl FnMut(&mut egui::Ui)) -> Vec<(Role, String, Rect)> {
    let mut out = None;
    for _ in 0..3 {
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.))), ..Default::default() };
        let mut frame = ctx.run_ui(raw, |ui| draw(ui));
        frame.textures_delta.clear();
        out = Some(frame);
    }
    let all = out.unwrap().platform_output.accesskit_update.into_iter().flat_map(|u| u.nodes);
    all.filter_map(|(_, n)| {
        let b = n.bounds()?;
        Some((n.role(), n.label().or(n.value())?.to_owned(), Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
    }).collect()
}

/// The single account, then another one with the window still open: the picture is before the title and follows.
fn check(what: &str, title: &str, mut draw: impl FnMut(&mut egui::Ui, &mut Session)) {
    for width in [436., 1280.] {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        crate::metrics::apply(&ctx, &matrix_desktop::Preferences::default(), 1.);
        for (name, other) in [("Anna", "Bruno"), ("Bruno", "Anna")] {
            let mut s = session(name);
            let seen = nodes(&ctx, width, |ui| draw(ui, &mut s));
            let marks: Vec<_> = seen.iter().filter(|n| n.0 == Role::Image && (n.1 == name || n.1 == other)).collect();
            assert_eq!(marks.len(), 1, "{what} {width}: {seen:?}");
            assert_eq!(marks[0].1, name, "{what} {width}");
            let heading = seen.iter().find(|n| n.1 == title).unwrap_or_else(|| panic!("{what} {width}: no «{title}» in {seen:?}")).2;
            assert!(marks[0].2.right() <= heading.left() && marks[0].2.y_range().intersects(heading.y_range()), "{what} {width}: {:?} {heading:?}", marks[0].2);
        }
    }
}

#[test]
fn new_chat_names_the_account_on_every_tab() {
    for tab in ["direct", "room", "space", "join"] {
        check(tab, i18n::t("New chat"), |ui, s| {
            let mut form = crate::newchat::Form::default();
            match tab {
                "room" => form.open_creation(false),
                "space" => form.open_creation(true),
                "join" => form.prefill_join("#orto:example.org"),
                _ => {}
            }
            crate::newchat::show(ui.ctx(), s, &mut form, &DARK);
        });
    }
}

#[test]
fn explore_names_the_account() {
    check("explore", i18n::t("Explore public rooms"), |ui, s| {
        if s.explore.is_none() { s.open_explore(); }
        crate::explore::show(ui.ctx(), s, &DARK, None);
    });
}

#[test]
fn search_names_the_account() {
    check("search", i18n::t("Search"), |ui, s| crate::quick_search(ui.ctx(), s, &DARK));
}

#[test]
fn an_invitation_header_names_the_account_and_a_room_header_does_not() {
    use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};
    for invited in [true, false] {
        let mut s = session("Anna");
        let scope = matrix_domain::RoomScope { account_id: matrix_domain::AccountId::new(1), room_id: matrix_domain::RoomId::new("!orto:x") };
        let info = RoomInfo { invited, preview: Some("x".into()), ..Default::default() };
        s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope.clone(), name: "Orto".into(), unread: 0, info })));
        assert!(s.sidebar.select(&scope));
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let seen = nodes(&ctx, 436., |ui| crate::invite_account(ui, &s, &DARK));
        assert_eq!(seen.iter().any(|n| n.0 == Role::Image && n.1 == "Anna"), invited, "{seen:?}");
    }
}

#[test]
fn a_profile_card_names_the_account_that_would_write() {
    let profile = matrix_engine::operations::UserProfile { user_id: "@b:x".into(), name: "Bruno".into(), avatar: None, verified: None, ignored: None };
    let who = crate::list::AccountMark::test("Anna");
    for me in [false, true] {
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        let seen = nodes(&ctx, 436., |ui| {
            let (mut action, mut confirm, mut moderation, mut close) = (None, None, None, false);
            crate::info::card(ui, "@b:x", None, &profile, None, false, false, false, false, me, false, &crate::avatar::Avatar::Missing, &mut action, &mut confirm, &mut moderation, &mut close, None, &who, &DARK);
        });
        assert_eq!(seen.iter().any(|n| n.0 == Role::Image && n.1 == "Anna"), !me, "{seen:?}");
    }
}
