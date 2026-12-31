//! One column (436 pt, touch): a settings submenu is pushed and popped; once the slide is over, the page it returned to
//! (settings) must keep its opacity: it must not be drawn again as a new page that fades in.
//! Drawn as `shell` draws it, headless; the slide is awaited on its own condition, then `AFTER` more frames are watched.
use super::*;

const WIDTH: f32 = 436.;
const HEIGHT: f32 = 800.;
/// Frames watched after the slide, 10 ms apart: past every fade-in of the toolkit.
const AFTER: usize = 80;

fn app() -> App {
    let dir = std::env::temp_dir().join(format!("gnobbi-navop-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let app = App::new(Some(&dirs), dir.join("root"), None, None, false);
    let _ = std::fs::remove_dir_all(&dir);
    app
}

fn flat<'a>(s: &'a egui::Shape, out: &mut Vec<&'a egui::Shape>) {
    match s { egui::Shape::Vec(v) => v.iter().for_each(|s| flat(s, out)), s => out.push(s) }
}

/// Opacity (0..=255) of the topmost full-screen page fill of the frame, black dims (the shadow cast on what lies under) apart.
fn page_alpha(ctx: &egui::Context, app: &mut App) -> Option<u8> {
    let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(WIDTH, HEIGHT))), ..Default::default() };
    let t = app.tokens.clone();
    let mut out = ctx.run_ui(input, |ui| app.shell(ui, &t));
    out.textures_delta.clear();
    let mut all = Vec::new();
    out.shapes.iter().for_each(|c| flat(&c.shape, &mut all));
    all.iter()
        .filter_map(|s| match s { egui::Shape::Rect(r) if r.rect.width() >= WIDTH && r.rect.height() >= HEIGHT * 0.9 && r.fill.a() > 0 && r.fill != egui::Color32::from_black_alpha(r.fill.a()) => Some(r.fill.a()), _ => None })
        .next_back()
}

fn settle(ctx: &egui::Context, app: &mut App, frames: usize) -> Vec<Option<u8>> {
    (0..frames).map(|_| { std::thread::sleep(std::time::Duration::from_millis(10)); page_alpha(ctx, app) }).collect()
}

/// Every submenu of the settings that returns with «‹», in every case at 436 pt with touch.
#[test]
fn page_returned_to_keeps_its_opacity_after_the_slide() {
    type Open = fn(&mut crate::rail::State);
    let menus: &[(&str, Open)] = &[
        ("Account", |r| r.set_accounts(true)),
        ("Devices", |r| r.set_devices(true)),
        ("Customize", |r| r.set_customize(true)),
        ("About", |r| r.set_about(true)),
        ("Ignored users", |r| r.set_ignored(true)),
        #[cfg(feature = "stt-whisper")]
        ("Transcription", |r| r.set_speech_page(true)),
        #[cfg(feature = "calls")]
        ("Audio", |r| r.set_call_audio(true)),
        #[cfg(feature = "calls")]
        ("Call test", |r| r.set_call_test(true)),
    ];
    crate::mobile::FORCE_TOUCH.set(true);
    let mut failures = Vec::new();
    for &(name, open) in menus {
        let ctx = crate::icons::test_context();
        let mut app = app();
        settle(&ctx, &mut app, 3);
        app.rail.set_settings(true);
        let rest = settle(&ctx, &mut app, 40).pop().flatten();
        // The devices page is drawn only with the verification state of an account.
        if let Some(s) = &mut app.session { s.verification.get_or_insert_with(|| matrix_desktop::DeviceVerification::new(matrix_domain::AccountId::new(1))); }
        open(&mut app.rail);
        let mut seen = false;
        for _ in 0..40 {
            settle(&ctx, &mut app, 1);
            seen |= crate::rail::pages_open(&ctx).0 > 0.;
        }
        assert!(seen, "{name}: the submenu was never drawn");
        app.rail.set_settings(true); // «‹»
        // The slide is over when no one-column page is moving any more.
        let mut moving = 0;
        while moving < 200 && (moving < 3 || crate::rail::pages_open(&ctx).0 > 0.) {
            std::thread::sleep(std::time::Duration::from_millis(10));
            page_alpha(&ctx, &mut app);
            moving += 1;
        }
        assert!(moving < 200, "{name}: the slide never ends");
        let after = settle(&ctx, &mut app, AFTER);
        // Fully shown before the push, so fully shown for good after the pop.
        assert_eq!(rest, Some(255), "{name}: the page at rest is opaque");
        if let Some((i, a)) = after.iter().enumerate().find(|(_, a)| a < &&rest) {
            failures.push(format!("{name}: page opacity {rest:?} at rest, {a:?} at frame {i} after the slide"));
        }
    }
    crate::mobile::FORCE_TOUCH.set(false);
    assert!(failures.is_empty(), "opacity of the page dropped after the slide:\n{}", failures.join("\n"));
}
