//! Focus of the composers after the message menu's «Reply», «Reply in thread», «Edit» (and the entries that must not touch it).
//! Frames are driven headless in the order `shell` draws them (thread panel, chat composer, overlays) and the entry is applied
//! through `touch_menu::apply`, the call both the desktop menu and the phone sheet end in.
use super::*;
use crate::touch_menu::{apply, Action};
use matrix_domain::{AccountId, RoomId, RoomScope, ScopedTimelineId};

const CHAT: &str = "composer-text";
const THREAD_FIELD: &str = "composer-text-thread";

fn id(name: &str) -> egui::Id { egui::Id::new(name) }
fn has_focus(ctx: &egui::Context, name: &str) -> bool { ctx.memory(|m| m.has_focus(id(name))) }

/// A real app (no network) with an open room of three messages, the first one selected as a click on its menu leaves it.
fn app() -> App {
    let dir = std::env::temp_dir().join(format!("gnobbi-focus-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut app = App::new(Some(&dirs), dir.join("root"), None, None, false);
    let _ = std::fs::remove_dir_all(&dir);
    let s = app.session.as_mut().expect("session");
    let scope = RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!room:t.invalid") };
    s.messages = Some(matrix_desktop::DemoHistory::new(scope.clone(), 3));
    let target = ScopedTimelineId { scope, id: matrix_domain::TimelineId::Server(matrix_domain::EventId::new("$demo-1:fixture.invalid")) };
    assert!(s.ops.select(target), "selecting the message");
    app
}

/// One frame at 1280 pt: `before` is applied ahead of the panels (the thread opens in the frame it is drawn), `after` where the menu draws.
fn frame(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>, before: Option<Action>, after: Option<Action>) {
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280., 800.))), events, ..Default::default() };
    let t = app.tokens.clone();
    let mut out = ctx.run_ui(input, |ui| {
        if let Some(a) = before { apply(ui.ctx(), app.session.as_mut().unwrap(), a); }
        app.thread_panel(ui, &t, false, None);
        app.composer_bar(ui, &t, false);
        if let Some(a) = after { apply(ui.ctx(), app.session.as_mut().unwrap(), a); }
    });
    out.textures_delta.clear();
}

/// A window with the text focus, both composers laid out, nothing focused.
fn ready() -> (egui::Context, App) {
    let ctx = crate::icons::test_context();
    let mut app = app();
    frame(&ctx, &mut app, vec![egui::Event::WindowFocused(true)], None, None);
    for _ in 0..3 { frame(&ctx, &mut app, vec![], None, None); }
    assert!(!has_focus(&ctx, CHAT) && !has_focus(&ctx, THREAD_FIELD), "nothing is focused before the action");
    (ctx, app)
}

fn settle(ctx: &egui::Context, app: &mut App) { for _ in 0..3 { frame(ctx, app, vec![], None, None); } }

/// Types «ciao» as the platform does: one text event.
fn type_ciao(ctx: &egui::Context, app: &mut App) { frame(ctx, app, vec![egui::Event::Text("ciao".into())], None, None); }

fn thread_draft(app: &App) -> String { app.session.as_ref().unwrap().thread.as_ref().map(|t| t.draft.clone()).unwrap_or_default() }
fn chat_draft(app: &App) -> String { app.session.as_ref().unwrap().draft.clone() }

#[test]
fn reply_focuses_the_chat_composer_and_typing_lands_there() {
    let (ctx, mut app) = ready();
    frame(&ctx, &mut app, vec![], None, Some(Action::Reply));
    settle(&ctx, &mut app);
    assert!(app.session.as_ref().unwrap().target.as_ref().is_some_and(|(_, m)| *m == composer::Mode::Reply), "reply mode");
    assert!(has_focus(&ctx, CHAT), "the chat composer has the focus");
    type_ciao(&ctx, &mut app);
    assert_eq!(chat_draft(&app), "ciao");
}

#[test]
fn edit_focuses_the_chat_composer_and_typing_lands_there() {
    let (ctx, mut app) = ready();
    frame(&ctx, &mut app, vec![], None, Some(Action::Edit));
    settle(&ctx, &mut app);
    assert!(app.session.as_ref().unwrap().target.as_ref().is_some_and(|(_, m)| *m == composer::Mode::Edit), "edit mode");
    assert!(has_focus(&ctx, CHAT), "the chat composer has the focus");
    type_ciao(&ctx, &mut app);
    assert!(chat_draft(&app).ends_with("ciao"), "{:?}", chat_draft(&app));
}

#[test]
fn reply_in_thread_focuses_the_thread_composer_not_the_chat_one() {
    // The menu draws after the panels: the thread opens in the next frame. Or the thread opens ahead of the panels, in the same frame.
    for (before, after) in [(None, Some(Action::Thread)), (Some(Action::Thread), None)] {
        let (ctx, mut app) = ready();
        frame(&ctx, &mut app, vec![], before, after);
        settle(&ctx, &mut app);
        assert!(app.session.as_ref().unwrap().thread.is_some(), "the thread is open");
        assert!(has_focus(&ctx, THREAD_FIELD), "the thread composer has the focus (before: {before:?})", before = before.is_some());
        assert!(!has_focus(&ctx, CHAT), "the chat composer does not");
        type_ciao(&ctx, &mut app);
        assert_eq!((thread_draft(&app).as_str(), chat_draft(&app).as_str()), ("ciao", ""));
    }
}

#[test]
fn the_focus_is_asked_once_and_the_user_can_move_it() {
    let (ctx, mut app) = ready();
    frame(&ctx, &mut app, vec![], None, Some(Action::Thread));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, THREAD_FIELD));
    // The user clicks into the chat composer: it keeps the focus in the following frames.
    ctx.memory_mut(|m| m.request_focus(id(CHAT)));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, CHAT) && !has_focus(&ctx, THREAD_FIELD), "the old request is not applied again");
    // And again for the other way: Reply, then the user leaves the field.
    frame(&ctx, &mut app, vec![], None, Some(Action::Reply));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, CHAT));
    ctx.memory_mut(|m| m.request_focus(id(THREAD_FIELD)));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, THREAD_FIELD) && !has_focus(&ctx, CHAT), "the reply's request is not applied again");
    ctx.memory_mut(|m| m.surrender_focus(id(THREAD_FIELD)));
    settle(&ctx, &mut app);
    assert!(!has_focus(&ctx, CHAT) && !has_focus(&ctx, THREAD_FIELD), "nobody takes the focus back");
}

#[test]
fn other_entries_leave_the_focus_alone() {
    for action in [Action::Copy, Action::Forward] {
        let (ctx, mut app) = ready();
        frame(&ctx, &mut app, vec![], None, Some(action));
        settle(&ctx, &mut app);
        assert!(!has_focus(&ctx, CHAT) && !has_focus(&ctx, THREAD_FIELD), "{action:?} must not focus a composer");
    }
    // The composer the user is in keeps it when an unrelated entry is chosen.
    let (ctx, mut app) = ready();
    ctx.memory_mut(|m| m.request_focus(id(CHAT)));
    settle(&ctx, &mut app);
    frame(&ctx, &mut app, vec![], None, Some(Action::Copy));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, CHAT));
}

/// Control: the harness itself sees a focus and delivers the text, so a red test above means the app, not the frames.
#[test]
fn harness_control_a_plain_focus_request_takes_the_text() {
    let (ctx, mut app) = ready();
    frame(&ctx, &mut app, vec![], Some(Action::Thread), None);
    ctx.memory_mut(|m| m.request_focus(id(THREAD_FIELD)));
    settle(&ctx, &mut app);
    assert!(has_focus(&ctx, THREAD_FIELD) && !has_focus(&ctx, CHAT));
    type_ciao(&ctx, &mut app);
    assert_eq!((thread_draft(&app).as_str(), chat_draft(&app).as_str()), ("ciao", ""));
    ctx.memory_mut(|m| m.request_focus(id(CHAT)));
    settle(&ctx, &mut app);
    type_ciao(&ctx, &mut app);
    assert_eq!(chat_draft(&app), "ciao");
}
