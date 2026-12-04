//! Live regression: run the ignored test with a fresh Synapse fixture and FIXTURE_AUTH_CONFIG
//! containing url, ca, alice_mxid, alice_password, bob_mxid and bob_password.
use super::*;
use eframe::App as _;
use matrix_engine::sdk::{Client, reqwest::Certificate, ruma::{
    api::client::room::create_room::v3::{Request, RoomPreset},
    assign, events::room::message::RoomMessageEventContent,
}};
use std::time::{Duration, Instant};

#[test]
#[ignore = "requires disposable Synapse (FIXTURE_AUTH_CONFIG)"]
fn reading_three_messages_clears_room_and_account_badges() {
    let _only = suspend::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = std::path::PathBuf::from(std::env::var_os("FIXTURE_AUTH_CONFIG").expect("disposable fixture"));
    let config: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let field = |key: &str| config[key].as_str().expect("missing fixture field");
    let ca = std::fs::read(field("ca")).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let login = |who: &str| rt.block_on(async {
        let c = Client::builder().homeserver_url(field("url"))
            .add_root_certificates(vec![Certificate::from_pem(&ca).unwrap()]).build().await.unwrap();
        c.matrix_auth().login_username(field(&format!("{who}_mxid")), field(&format!("{who}_password"))).send().await.unwrap();
        c
    });
    let (alice, bob) = (login("alice"), login("bob"));
    let room = rt.block_on(async {
        let room = bob.create_room(assign!(Request::new(), {
            name: Some("Unread receipt regression".to_owned()), preset: Some(RoomPreset::PrivateChat),
            invite: vec![alice.user_id().unwrap().to_owned()], is_direct: false,
            creation_content: Some(matrix_engine::sdk::ruma::serde::Raw::from_json_string(r#"{"m.federate":false}"#.to_owned()).unwrap()),
        })).await.unwrap();
        alice.join_room_by_id(room.room_id()).await.unwrap();
        room
    });
    let root = std::env::temp_dir().join(format!("gnobbi-unread-live-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    let _cleanup = Cleanup(root.clone());
    let dirs = matrix_desktop::AppDirs { config: root.join("c"), data: root.join("d"), cache: root.join("k") };
    let mut session = Session::start(&dirs, root.join("profile"), Some(ca)).unwrap();
    session.homeserver = field("url").into();
    session.user = field("alice_mxid").into();
    session.password = field("alice_password").into();
    session.phrase = "synthetic test profile phrase".into();
    let mut app = App::new(None, root.join("profile"), None, None, false);
    app.session = Some(session);
    app.list_open = true;
    let ctx = crate::icons::test_context();
    let mut frame = eframe::Frame::_new_kittest();
    let (wake, wait) = std::sync::mpsc::channel();
    let worker_wake = ctx.clone();
    matrix_engine::wake::set(move || worker_wake.request_repaint());
    ctx.set_request_repaint_callback(move |req| { let _ = wake.send(Instant::now() + req.delay); });
    let mut paint = |app: &mut App, events| {
        let input = egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.))), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| { app.logic(ui.ctx(), &mut frame); app.ui(ui, &mut frame); });
        out.textures_delta.clear();
        Instant::now() + out.viewport_output[&egui::ViewportId::ROOT].repaint_delay.min(Duration::from_secs(60))
    };
    let mut submitted = false;
    let ready = Instant::now() + Duration::from_secs(90);
    let scope = loop {
        paint(&mut app, vec![]);
        let s = app.session.as_mut().unwrap();
        if !submitted && matches!(s.status(), FormStatus::Prompt(_)) { s.submit(); submitted = true; }
        if s.recovering() { s.defer_recovery(); }
        if s.sync == Some(matrix_engine::RoomSyncStatus::Ready)
            && let Some(row) = s.sidebar.rooms().iter().find(|r| r.scope.room_id.as_str() == room.room_id().as_str())
        {
            assert!(app.list_open && !s.reading.0, "room must not be visible before the three messages");
            break row.scope.clone();
        }
        assert!(Instant::now() < ready, "login or initial room sync did not finish");
        std::thread::sleep(Duration::from_millis(20));
    };
    let last = rt.block_on(async {
        for n in 1..3 { room.send(RoomMessageEventContent::text_plain(format!("Unread {n}"))).await.unwrap(); }
        room.send(RoomMessageEventContent::text_plain("Unread 3")).await.unwrap().response.event_id
    });
    let counts = |app: &App| {
        let s = app.session.as_ref().unwrap();
        (s.sidebar.rooms().iter().find(|r| r.scope == scope).unwrap().unread, s.unread_total())
    };
    let ready = Instant::now() + Duration::from_secs(30);
    while counts(&app) != (3, 3) {
        assert!(Instant::now() < ready, "three unread messages did not reach both badges: {:?}", counts(&app));
        paint(&mut app, vec![]);
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!("Before opening: room=3 account=3");
    let s = app.session.as_mut().unwrap();
    s.sidebar.select(&scope);
    s.opened = true;
    let ready = Instant::now() + Duration::from_secs(30);
    loop {
        paint(&mut app, vec![]);
        let s = app.session.as_ref().unwrap();
        if s.heights.position().is_some() && s.messages.as_ref().is_some_and(|m| m.events().iter().any(|e| {
            matches!(&e.id.id, matrix_domain::TimelineId::Server(id) if id.as_str() == last.as_str())
        })) { break; }
        assert!(Instant::now() < ready, "last server event not laid out");
        std::thread::sleep(Duration::from_millis(20));
    }
    while wait.try_recv().is_ok() {}
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut next = paint(&mut app, vec![
        egui::Event::PointerMoved(egui::pos2(220., 400.)),
        egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., -4000.), modifiers: egui::Modifiers::NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown },
    ]);
    while counts(&app) != (0, 0) {
        let now = Instant::now();
        if now >= deadline { break; }
        if next <= now { next = paint(&mut app, vec![]); }
        else if let Ok(request) = wait.recv_timeout(next.min(deadline) - now) { next = next.min(request); }
    }
    let got = counts(&app);
    eprintln!("After bottom, no further input: room={} account={} bottom={}", got.0, got.1, app.session.as_ref().unwrap().heights.at_bottom);
    assert_eq!(got, (0, 0), "room and account badges did not clear within 2 s");
}
