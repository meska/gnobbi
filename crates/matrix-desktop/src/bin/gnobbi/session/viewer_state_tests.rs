//! The viewer's state PER ELEMENT as the session and `LiveMedia` keep it (not the drawing). Engine answers are fed by hand.
//! The viewer holds ONE slot (`Viewer::go` rebuilds it, `LiveMedia` has one `large` lane): what was read for an element left is not kept, coming back reads again.
use super::*;
use matrix_domain::{AccountId, RoomId, RoomScope};
use matrix_engine::media::{DownloadedPng, MediaCommand, MediaError, MediaEvent, MediaVariant, Preview};

fn scope() -> RoomScope { RoomScope { account_id: AccountId::new(1), room_id: RoomId::new("!bots:t.invalid") } }

fn session() -> Session {
    let dir = std::env::temp_dir().join(format!("gnobbi-viewer-state-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    let dirs = AppDirs { config: dir.join("c"), data: dir.join("d"), cache: dir.join("k") };
    let mut s = Session::start(&dirs, dir.join("root"), None).expect("session");
    s.sidebar = matrix_desktop::Sidebar::connected(AccountId::new(1));
    s.draft_scope = Some(scope());
    s
}

fn id(n: &str) -> EventId { EventId::new(format!("${n}:t.invalid")) }
fn item(n: &str) -> crate::viewer::Item { crate::viewer::Item { id: id(n), video: false, name: format!("{n}.png") } }

/// What the session sent to the engine since the last call: the original reads, as (tag, event).
fn asked(s: &mut Session) -> Vec<(matrix_engine::RequestTag, EventId)> {
    let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(16).unwrap());
    s.media.flush(&mut tx);
    std::iter::from_fn(|| rx.try_recv().ok()).filter_map(|c| match c { MediaCommand::Download { tag, event, original: true, .. } => Some((tag, event)), _ => None }).collect()
}

/// The engine's answer for a read (`Ok` = the picture), delivered the way the session takes it.
fn answer(s: &mut Session, ctx: &egui::Context, (tag, event): (matrix_engine::RequestTag, EventId), result: Result<(), MediaError>) {
    let result = result.map(|()| DownloadedPng { variant: MediaVariant::Original, bytes: Vec::new(), preview: Preview { width: 1, height: 1, rgba: vec![0, 0, 0, 255], anim: None } });
    s.media.apply(MediaEvent::Downloaded { tag, event, result });
    s.drive_media(ctx);
}

fn shown(s: &Session) -> (EventId, bool, bool) { let v = s.viewer.as_ref().unwrap(); (v.id.clone(), v.shows_original(), v.failed) }

/// An element that failed (in view, or while the user was already on another one) is asked for again when the user comes back, and its content arrives.
#[test]
fn an_element_that_failed_is_asked_again_on_return_and_its_content_arrives() {
    let (mut s, ctx) = (session(), crate::icons::test_context());
    s.open_viewer(id("a"), false, "a.png".into());
    let first = asked(&mut s).pop().expect("first read of A");
    answer(&mut s, &ctx, first, Err(MediaError::Failed)); // fails in view: a retry is waiting
    s.viewer_go(&item("b"));
    let b = asked(&mut s).pop().expect("B is read");
    // A's failure of the read that was still running when the user left arrives late: it must not touch B.
    s.viewer_go(&item("a"));
    let again = asked(&mut s);
    assert_eq!(again.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>(), vec![id("a")], "back on A a new read is sent");
    answer(&mut s, &ctx, b, Err(MediaError::Failed)); // B's old, cancelled read: ignored
    assert!(!s.viewer.as_ref().unwrap().failed && s.viewer.as_ref().unwrap().retry_wait(std::time::Instant::now()).is_none(), "a dead read of B changes nothing on A");
    answer(&mut s, &ctx, again.into_iter().next().unwrap(), Ok(()));
    assert_eq!(shown(&s), (id("a"), true, false), "A shows its picture");
}

/// A late result of an element left never lands on the one on screen; coming back reads the element again, once, and its content arrives.
#[test]
fn a_late_result_never_lands_on_another_element_and_coming_back_reads_again() {
    let (mut s, ctx) = (session(), crate::icons::test_context());
    s.open_viewer(id("a"), false, "a.png".into());
    let a = asked(&mut s).pop().unwrap();
    s.viewer_go(&item("b"));
    let b = asked(&mut s).pop().unwrap();
    answer(&mut s, &ctx, a, Ok(())); // A's read finishes after the user is on B
    assert_eq!(shown(&s), (id("b"), false, false), "A's picture never lands on B");
    answer(&mut s, &ctx, b, Ok(()));
    assert_eq!(shown(&s), (id("b"), true, false), "B gets its own");
    s.viewer_go(&item("a"));
    assert_eq!(shown(&s), (id("a"), false, false), "A's late picture was not kept");
    let again = asked(&mut s);
    assert_eq!(again.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>(), vec![id("a")], "back on A ONE new read of A");
    answer(&mut s, &ctx, again.into_iter().next().unwrap(), Ok(()));
    assert_eq!(shown(&s), (id("a"), true, false), "and its content arrives");
}

/// «Retry» through the session: a real click on the button `show_viewer` draws starts a fresh visit (one read of the same event), still bounded.
#[test]
fn retry_click_on_a_failed_picture_starts_one_fresh_visit_and_stays_bounded() {
    let (mut s, ctx) = (session(), crate::icons::test_context());
    s.open_viewer(id("a"), false, "a.png".into());
    let later = std::time::Instant::now() + std::time::Duration::from_secs(600);
    let fail_all = |s: &mut Session, mut pending: Vec<(matrix_engine::RequestTag, EventId)>| {
        let mut reads = 0;
        while let Some(read) = pending.pop() { reads += 1; answer(s, &ctx, read, Err(MediaError::Failed)); s.viewer_retry(&ctx, later); pending = asked(s); }
        reads
    };
    let first = asked(&mut s);
    assert_eq!(fail_all(&mut s, first), 3, "one read and two retries");
    assert!(s.viewer.as_ref().unwrap().failed);
    ctx.enable_accesskit();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(436., 800.));
    let mut frame = |s: &mut Session, events: Vec<egui::Event>| {
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| { s.show_viewer(ui.ctx()); });
        out.textures_delta.clear();
        out
    };
    let mut at = None;
    for _ in 0..3 {
        if let Some(update) = frame(&mut s, vec![]).platform_output.accesskit_update {
            for (_, node) in update.nodes { if node.label() == Some(i18n::t("Retry")) && let Some(b) = node.bounds() { at = Some(egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32)); } }
        }
    }
    let p = at.expect("the failed picture draws a Retry button");
    let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(&mut s, vec![egui::Event::PointerMoved(p)]);
    frame(&mut s, vec![button(true)]);
    frame(&mut s, vec![button(false)]);
    assert!(!s.viewer.as_ref().unwrap().failed, "the click clears the error");
    let sent = asked(&mut s);
    assert_eq!(sent.iter().map(|(_, e)| e.clone()).collect::<Vec<_>>(), vec![id("a")], "ONE read, of the same event");
    assert_eq!(fail_all(&mut s, sent), 3, "a fresh visit: three reads, not a fourth");
    assert!(s.viewer.as_ref().unwrap().failed, "and the error again");
}

/// The visible element's read is never behind the app's own prefetch: with the channel to the engine full of it, the visible one goes first
/// when a slot frees, and a read left behind by a swipe is not sent at all.
#[test]
fn the_visible_original_goes_before_the_prefetch_when_the_channel_is_saturated() {
    let mut s = session();
    let cap = 1;
    let (mut tx, mut rx) = matrix_engine::bounded(std::num::NonZeroUsize::new(cap).unwrap());
    assert!(s.media.request_fetch(scope(), id("p"), 1 << 20, false));
    s.media.flush(&mut tx); // the prefetch fills the channel
    s.open_viewer(id("a"), false, "a.png".into());
    s.media.flush(&mut tx); // full: A waits
    s.viewer_go(&item("b")); // swiped on: only B counts
    let mut order = Vec::new();
    for _ in 0..4 {
        if let Ok(c) = rx.try_recv() { order.push(match c { MediaCommand::Prefetch { event, .. } => ("prefetch", event), MediaCommand::Download { event, original: true, .. } => ("original", event), _ => ("other", id("?")) }); }
        s.media.flush(&mut tx);
    }
    assert_eq!(order.first().map(|(k, e)| (*k, e.clone())), Some(("prefetch", id("p"))), "the prefetch already in the channel is first (it was sent before)");
    assert_eq!(order.get(1).map(|(k, e)| (*k, e.clone())), Some(("original", id("b"))), "then the visible original, ahead of any other prefetch: {order:?}");
    assert!(order.iter().all(|(_, e)| *e != id("a")), "the read of the element left is never sent: {order:?}");
}

/// Regression: retries stay bounded (the first read plus two) however the answers arrive.
#[test]
fn the_retries_stay_two_per_visit() {
    let (mut s, ctx) = (session(), crate::icons::test_context());
    s.open_viewer(id("a"), false, "a.png".into());
    let later = std::time::Instant::now() + std::time::Duration::from_secs(600);
    let mut reads = 0;
    let mut pending = asked(&mut s);
    for _ in 0..6 {
        let Some(read) = pending.pop() else { break };
        reads += 1;
        answer(&mut s, &ctx, read, Err(MediaError::Failed));
        s.viewer_retry(&ctx, later);
        pending = asked(&mut s);
    }
    assert_eq!(reads, 3, "one read and two retries, then the error stays");
    assert!(s.viewer.as_ref().unwrap().failed);
}
