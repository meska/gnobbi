//! The top bar in the app: where it is drawn, what a tap on it and the chat menu do, the separate window.
use super::*;
use super::top_bar::{Action, Phase, TopBar};
use crate::session::Session;
use matrix_desktop::{DemoHistory, Preferences, i18n, models};
use matrix_domain::{AccountId, RoomId};
use matrix_engine::{RoomInfo, RoomListDiff, RoomSummary};

const EN: &str = "see you tomorrow at the office";

fn scope() -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!r:x") } }

fn event() -> DemoEvent {
    let mut e = crate::timeline::test_media("$1:x", matrix_engine::history::MediaKind::File, "File", None);
    (e.media, e.text, e.outgoing) = (None, EN.into(), false);
    e.id.scope = scope();
    e
}

fn dirs(path: &std::path::Path) -> AppDirs {
    AppDirs { config: path.join("c"), data: path.join("d"), cache: path.join("k") }
}

fn install(dirs: &AppDirs) {
    for m in models::MODELS.iter().filter(|m| m.id == "opus-mt-en-it") { std::fs::create_dir_all(models::path(dirs, m).unwrap()).unwrap(); }
}

fn session(dirs: &AppDirs) -> Session {
    let mut s = Session::start(dirs, dirs.data.join("root"), None).expect("session");
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    s.account = Some(AccountId::new(1));
    s.sidebar.apply_diff(RoomListDiff::Upsert(Box::new(RoomSummary { scope: scope(), name: "Team".into(), unread: 0, info: RoomInfo { joined_members: 3, preview: Some("x".into()), ..Default::default() } })));
    s.sidebar.select_outside_view(&scope());
    s.drive_history();
    s.messages = Some(DemoHistory::seeded(scope(), event()));
    s
}

/// Every labelled node of the last of a few frames, with its centre and right edge.
fn frames(ctx: &egui::Context, width: f32, events: Vec<Vec<egui::Event>>, draw: &mut dyn FnMut(&mut egui::Ui)) -> Vec<(String, egui::Pos2, f32)> {
    let mut nodes = Vec::new();
    for events in std::iter::repeat_n(Vec::new(), 4).chain(events).chain(std::iter::repeat_n(Vec::new(), 2)) {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.))), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| draw(ui));
        out.textures_delta.clear();
        if let Some(update) = out.platform_output.accesskit_update {
            nodes = update.nodes.into_iter().filter_map(|(_, n)| {
                let r = n.bounds()?;
                Some((n.label().or(n.value())?.to_string(), egui::pos2(((r.x0 + r.x1) / 2.) as f32, ((r.y0 + r.y1) / 2.) as f32), r.x1 as f32))
            }).collect();
        }
    }
    nodes
}

fn find(nodes: &[(String, egui::Pos2, f32)], label: &str) -> Option<(egui::Pos2, f32)> {
    nodes.iter().find(|n| n.0 == label).map(|n| (n.1, n.2))
}

fn tap(at: egui::Pos2) -> Vec<Vec<egui::Event>> {
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    vec![vec![egui::Event::PointerMoved(at)], vec![press(true)], vec![press(false)]]
}

fn to_italian() -> String { i18n::t("Translate to {language}").replace("{language}", crate::transcription::language_name("it")) }

struct Fixture { _tmp: tempfile::TempDir, app: crate::App, ctx: egui::Context }

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let d = dirs(tmp.path());
        install(&d);
        let mut app = crate::App::new(Some(&d), d.data.join("root"), None, None, false);
        app.session = Some(session(&d));
        app.prefs.translate_to = Some("it".into());
        let ctx = crate::icons::test_context();
        ctx.enable_accesskit();
        Fixture { _tmp: tmp, app, ctx }
    }

    fn draw(&mut self, width: f32, events: Vec<Vec<egui::Event>>) -> Vec<(String, egui::Pos2, f32)> {
        let app = &mut self.app;
        // What `App::logic` does before every frame.
        app.session.as_mut().unwrap().translate.configure(&app.prefs, Some("it"));
        let mut frame = eframe::Frame::_new_kittest();
        frames(&self.ctx, width, events, &mut |ui| eframe::App::ui(app, ui, &mut frame))
    }
}

#[test]
fn the_bar_is_over_the_chat_only_and_a_tap_on_it_is_saved() {
    let mut f = Fixture::new();
    let nodes = f.draw(1280., vec![]);
    let (at, _) = find(&nodes, &to_italian()).unwrap_or_else(|| panic!("no bar: {:?}", nodes.iter().map(|n| &n.0).collect::<Vec<_>>()));
    f.draw(1280., tap(at));
    assert!(f.app.prefs.translate_rooms.contains("!r:x"));
    // Beside the chat, info keeps its own column: the bar stops before it.
    f.app.prefs.translate_rooms.clear();
    f.app.session.as_mut().unwrap().info_open = true;
    let nodes = f.draw(1280., vec![]);
    let (_, right) = find(&nodes, &to_italian()).expect("the bar beside info");
    assert!(right <= 1280. - 300., "{right}");
    // One column: the info page is alone.
    let nodes = f.draw(436., vec![]);
    assert!(find(&nodes, &to_italian()).is_none(), "over info");
}

#[test]
fn a_hidden_bar_comes_back_from_the_chat_menu() {
    let mut f = Fixture::new();
    f.app.prefs.translate_hidden.insert("!r:x".into());
    let nodes = f.draw(1280., vec![]);
    assert!(find(&nodes, &to_italian()).is_none());
    let (dots, _) = find(&nodes, i18n::t("More")).expect("the header menu");
    let nodes = f.draw(1280., tap(dots));
    // A menu entry is read with its icon glyph first.
    let entry = nodes.iter().find(|n| n.0.ends_with(i18n::t("Show translation bar"))).expect("the entry of a hidden bar").1;
    let nodes = f.draw(1280., tap(entry));
    assert!(f.app.prefs.translate_hidden.is_empty());
    assert!(find(&nodes, &to_italian()).is_some(), "the bar is back");
}

#[test]
fn a_separate_window_shows_the_bar_and_translates_its_room() {
    let tmp = tempfile::tempdir().unwrap();
    let d = dirs(tmp.path());
    install(&d);
    let mut s = session(&d);
    s.open_window(scope());
    s.windows.iter_mut().next().unwrap().1.messages = Some(DemoHistory::seeded(scope(), event()));
    let prefs = Preferences { translate_rooms: ["!r:x".to_owned()].into(), ..Default::default() };
    s.translate.configure(&prefs, Some("it"));
    let ctx = crate::icons::test_context();
    ctx.enable_accesskit();
    let nodes = frames(&ctx, 520., vec![], &mut |ui| { crate::chat_window::show(ui.ctx(), &mut s, std::path::Path::new("root"), &prefs, Some(&d), &matrix_desktop::DARK); });
    assert!(find(&nodes, &format!("{}, {}", i18n::t("In progress"), i18n::t("Show original"))).is_some(), "{:?}", nodes.iter().map(|n| &n.0).collect::<Vec<_>>());
    assert!(s.translate.orders.iter().any(|o| matches!(o, Order::Translate { .. })), "the window asks for the translation");
}

#[test]
fn the_composer_does_not_repeat_the_download_the_top_bar_offers() {
    let tmp = tempfile::tempdir().unwrap();
    let d = dirs(tmp.path());
    let prefs = Preferences { translate_rooms: ["!r:x".to_owned()].into(), ..Default::default() };
    let mut run = Run::default();
    run.configure(&prefs, Some("it"));
    let mut frame = run.frame();
    frame.seen(&event());
    run.take(frame);
    let Some(Order::Translate { job, .. }) = run.orders.pop() else { panic!("a job") };
    let pack: Vec<_> = models::MODELS.iter().filter(|m| m.id == "opus-mt-en-it").collect();
    run.on_update(TranslationUpdate::Missing { job, models: pack.clone() });
    let ctx = crate::icons::test_context();
    let events = [event()];
    let mut draw = |run: &mut Run| { frames(&ctx, 800., vec![], &mut |ui| run.top_bar_ui(ui, &prefs, &d, &scope(), events.iter(), &matrix_desktop::DARK)); };
    draw(&mut run);
    assert_eq!(run.shown, Some((scope(), TopBar { from: "en", to: "it", phase: Phase::Missing(pack.clone()) })));
    assert_eq!(run.bar(&d, &scope()), None, "one download button");
    // Without a top bar (put away) the composer keeps offering it.
    let prefs = Preferences { translate_hidden: ["!r:x".to_owned()].into(), ..prefs.clone() };
    run.configure(&prefs, Some("it"));
    frames(&ctx, 800., vec![], &mut |ui| run.top_bar_ui(ui, &prefs, &d, &scope(), events.iter(), &matrix_desktop::DARK));
    assert_eq!(run.bar(&d, &scope()), Some(Bar::Missing(pack)));
}

#[test]
fn a_choice_waits_for_the_preferences_and_a_logout_keeps_what_is_hidden() {
    let tmp = tempfile::tempdir().unwrap();
    let d = dirs(tmp.path());
    let mut prefs = Preferences { translate_hidden: ["!r:x".to_owned()].into(), ..Default::default() };
    let mut run = Run::default();
    run.configure(&prefs, Some("it"));
    run.reset();
    assert!(run.is_hidden("!r:x") && !run.is_hidden("!other:x"));
    run.ask_show_again(scope());
    run.apply(&mut prefs, &d);
    assert!(prefs.translate_hidden.is_empty() && !run.is_hidden("!r:x"));
    run.chosen.push((scope(), Some((TopBar { from: "en", to: "it", phase: Phase::Offer }, Action::Never))));
    run.apply(&mut prefs, &d);
    assert!(prefs.translate_skip.contains("en") && run.chosen.is_empty());
}

#[test]
fn a_language_never_translated_is_listed_in_the_settings_and_can_be_taken_off() {
    let ctx = crate::icons::test_context();
    ctx.enable_accesskit();
    let mut skip = BTreeSet::from(["en".to_owned(), "fr".to_owned()]);
    let nodes = frames(&ctx, 436., vec![], &mut |ui| crate::transcription::skip_rows(ui, &mut skip));
    let name = crate::transcription::language_name("fr");
    assert!(find(&nodes, name).is_some(), "{:?}", nodes.iter().map(|n| &n.0).collect::<Vec<_>>());
    let remove = format!("{}: {name}", i18n::t("Remove"));
    let (x, _) = find(&nodes, &remove).expect("its X");
    frames(&ctx, 436., tap(x), &mut |ui| crate::transcription::skip_rows(ui, &mut skip));
    assert_eq!(skip.into_iter().collect::<Vec<_>>(), ["en"]);
}
