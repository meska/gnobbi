//! The sign-in form (first login and «add account»): text typed after a tap or after Next lands in the field that has the focus.
use super::*;

fn app() -> App {
    let dir = std::env::temp_dir().join(format!("gnobbi-signin-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let app = App::new(Some(&dirs), dir.join("root"), None, None, false);
    let _ = std::fs::remove_dir_all(&dir);
    app
}

fn field(label: &str) -> egui::Id { egui::Id::NULL.with(("signin-field", i18n::t(label))) }

fn frame(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>) {
    let t = app.tokens.clone();
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), events, ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| {
        if let Some(s) = app.session.as_mut() { s.poll(ui.ctx(), false, false); }
        app.sign_in(ui, &t);
    });
    out.textures_delta.clear();
}

fn tap(ctx: &egui::Context, id: egui::Id) -> Vec<egui::Event> {
    let pos = ctx.read_response(id).expect("field drawn").rect.center();
    [true, false].map(|pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }).into()
}

fn enter() -> Vec<egui::Event> {
    [true, false].map(|pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: Default::default() }).into()
}

fn settle(ctx: &egui::Context, app: &mut App, events: Vec<egui::Event>) {
    frame(ctx, app, events);
    for _ in 0..3 { frame(ctx, app, vec![]); }
}

fn typed(ctx: &egui::Context, app: &mut App, text: &str) {
    settle(ctx, app, vec![egui::Event::Text(text.into())]);
}

fn form(app: &mut App) -> &mut Session { app.session.as_mut().expect("session") }

#[test]
fn every_sign_in_field_takes_the_text_typed_after_a_tap_or_next() {
    for prefilled in [false, true] {
        crate::mobile::FORCE_TOUCH.set(true);
        let ctx = crate::icons::test_context();
        let mut app = app();
        if prefilled { form(&mut app).homeserver = "gnobbi.chat".into(); }
        // The worker answers with the prompt a moment after the start.
        for _ in 0..200 {
            frame(&ctx, &mut app, vec![]);
            if matches!(form(&mut app).status(), FormStatus::Prompt(_)) { break; }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(matches!(form(&mut app).status(), FormStatus::Prompt(_)), "the form asks for a sign-in: {:?}", form(&mut app).status());
        for _ in 0..4 { frame(&ctx, &mut app, vec![]); }
        assert_eq!(ctx.memory(|m| m.focused()), Some(field("Username or Matrix ID")), "prefilled {prefilled}: the user name has the focus when the form opens");
        typed(&ctx, &mut app, "ann");
        assert_eq!(form(&mut app).user, "ann", "prefilled {prefilled}: first field");
        // Next goes on to Server, then to Password.
        settle(&ctx, &mut app, enter());
        assert_eq!(ctx.memory(|m| m.focused()), Some(field("Server")), "prefilled {prefilled}: Next from the user name");
        typed(&ctx, &mut app, "x.org");
        assert!(form(&mut app).homeserver.ends_with("x.org"), "prefilled {prefilled}: server");
        settle(&ctx, &mut app, enter());
        typed(&ctx, &mut app, "pw");
        assert_eq!(form(&mut app).password, "pw", "prefilled {prefilled}: password");
        // A tap on each field in turn, in any order.
        for (label, read) in [("Password", 2), ("Username or Matrix ID", 0), ("Server", 1)] {
            settle(&ctx, &mut app, tap(&ctx, field(label)));
            assert_eq!(ctx.memory(|m| m.focused()), Some(field(label)), "prefilled {prefilled}: tap on {label}");
            typed(&ctx, &mut app, "z");
            let s = form(&mut app);
            let text = [&s.user, &s.homeserver, &s.password][read];
            assert!(text.ends_with('z'), "prefilled {prefilled}: «{label}» did not get the text: {text:?}");
        }
        crate::mobile::FORCE_TOUCH.set(false);
    }
}

/// AutoFill writes the fields behind egui's back: what is typed next goes after the filled value, not in the middle of it.
#[test]
fn typing_after_autofill_goes_to_the_end_of_both_fields() {
    crate::mobile::FORCE_TOUCH.set(true);
    let ctx = crate::icons::test_context();
    let mut app = app();
    for _ in 0..200 {
        frame(&ctx, &mut app, vec![]);
        if matches!(form(&mut app).status(), FormStatus::Prompt(_)) { break; }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    for _ in 0..4 { frame(&ctx, &mut app, vec![]); }
    // The cursor of the password field is left after two characters, that of the user name at the start.
    settle(&ctx, &mut app, tap(&ctx, field("Password")));
    typed(&ctx, &mut app, "ab");
    settle(&ctx, &mut app, tap(&ctx, field("Username or Matrix ID")));
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("winit_autofill_credentials"), (Some("alice".to_owned()), Some("segreta".to_owned()))));
    settle(&ctx, &mut app, vec![]);
    typed(&ctx, &mut app, "z");
    assert_eq!(form(&mut app).user, "alicez");
    settle(&ctx, &mut app, enter()); // to Server
    settle(&ctx, &mut app, enter()); // to Password
    typed(&ctx, &mut app, "z");
    assert_eq!(form(&mut app).password, "segretaz");
    crate::mobile::FORCE_TOUCH.set(false);
}

/// Sign-in: the purpose of each field with the password hidden and shown, and a paste (menu) or typed run (iOS keyboard) kept as is.
#[test]
fn sign_in_fields_keep_their_purpose_when_shown_and_take_pasted_text_unchanged() {
    use crate::exact_fields_tests::PASTED;
    use egui::IMEPurpose::{LoginPassword, Url, Username};
    let ctx = crate::icons::test_context();
    let mut app = app();
    for _ in 0..200 {
        frame(&ctx, &mut app, vec![]);
        if matches!(form(&mut app).status(), FormStatus::Prompt(_)) { break; }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    for _ in 0..4 { frame(&ctx, &mut app, vec![]); }
    for shown in [false, true] {
        ctx.data_mut(|d| d.insert_temp(egui::Id::new(("signin-eye", i18n::t("Password"))), shown));
        for (label, purpose) in [("Username or Matrix ID", Username), ("Server", Url), ("Password", LoginPassword)] {
            settle(&ctx, &mut app, tap(&ctx, field(label)));
            let t = app.tokens.clone();
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), ..Default::default() }, |ui| { app.sign_in(ui, &t); });
            out.textures_delta.clear();
            assert_eq!(out.platform_output.ime.map(|i| i.purpose), Some(purpose), "{label}, shown {shown}");
        }
        for events in [vec![egui::Event::Paste(PASTED.into())], PASTED.chars().map(|c| egui::Event::Text(c.into())).collect()] {
            form(&mut app).password.clear();
            settle(&ctx, &mut app, tap(&ctx, field("Password")));
            settle(&ctx, &mut app, events);
            assert!(form(&mut app).password == PASTED, "pasted password changed, shown {shown}");
        }
    }
}

/// Store rule for apps with user content: the terms are accepted by signing in, and the line is on the form.
#[test]
fn the_sign_in_form_shows_the_terms_line() {
    let ctx = crate::icons::test_context();
    let mut app = app();
    for _ in 0..200 {
        frame(&ctx, &mut app, vec![]);
        if matches!(form(&mut app).status(), FormStatus::Prompt(_)) { break; }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    for _ in 0..4 { frame(&ctx, &mut app, vec![]); }
    let t = app.tokens.clone();
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 900.))), ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| app.sign_in(ui, &t));
    out.textures_delta.clear();
    let line = i18n::t("By signing in you accept the Terms of Use");
    assert!(out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(text) if text.galley.text() == line)), "terms line not painted");
}

/// Safety net for keyboards that add a space after a dot: none reaches the server field, typed or pasted.
#[test]
fn the_server_field_takes_no_spaces() {
    let ctx = crate::icons::test_context();
    let mut app = app();
    for _ in 0..200 {
        frame(&ctx, &mut app, vec![]);
        if matches!(form(&mut app).status(), FormStatus::Prompt(_)) { break; }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    for _ in 0..4 { frame(&ctx, &mut app, vec![]); }
    form(&mut app).homeserver.clear();
    settle(&ctx, &mut app, tap(&ctx, field("Server")));
    for text in ["matrix.", " ", "example. ", "org"] { settle(&ctx, &mut app, vec![egui::Event::Text(text.into())]); }
    assert_eq!(form(&mut app).homeserver, "matrix.example.org");
    settle(&ctx, &mut app, vec![egui::Event::Paste(" .test \n".into())]);
    assert_eq!(form(&mut app).homeserver, "matrix.example.org.test");
}
