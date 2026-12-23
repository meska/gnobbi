//! RED tests, state of ONE viewer element: «Share» only with the full content, and the retry cadence that must stay.
use super::*;
use eframe::egui::vec2;
use matrix_engine::media::MediaError;

fn press_share(v: &mut Viewer) -> bool {
    crate::mobile::FORCE_TOUCH.set(true);
    let mut got = Vec::new();
    crate::media_cards::probe::press(vec2(436., 800.), Some(i18n::t("Share")), |ui| { got.push(v.show(ui.ctx(), None, &[], None)); });
    crate::mobile::FORCE_TOUCH.set(false);
    got.iter().any(|a| matches!(a, Action::Open))
}

fn picture() -> Preview { Preview { width: 1, height: 1, rgba: vec![0, 0, 0, 255], anim: None } }

/// «Condividi» hands the file to the system, so it must not be live while the element has no complete content:
/// not while the first read is running, not between retries, not once it has failed. (Today the first state is live.)
#[test]
fn share_is_off_in_every_state_without_the_full_content_and_on_with_it() {
    let ctx = crate::icons::test_context();
    let new = || Viewer::new(EventId::new("$a"), false, "a.png".into());
    let mut loading = new();
    let mut retrying = new();
    retrying.set_original(&ctx, Err(MediaError::Failed));
    let mut failed = new();
    for _ in 0..3 { failed.set_original(&ctx, Err(MediaError::Failed)); }
    assert!(failed.failed);
    let mut back = new(); // the element left and reached again: the state starts over, the share must too
    back.set_original(&ctx, Err(MediaError::Failed));
    back.go(&Item { id: EventId::new("$a"), video: false, name: "a.png".into() });
    let mut full = new();
    full.set_original(&ctx, Ok(picture()));
    let live = [("first read running", press_share(&mut loading)), ("waiting for a retry", press_share(&mut retrying)), ("failed", press_share(&mut failed)), ("reached again, not read yet", press_share(&mut back))];
    let wrongly_on: Vec<_> = live.iter().filter(|(_, on)| *on).map(|(n, _)| *n).collect();
    assert!(wrongly_on.is_empty(), "Share is live without the full content: {wrongly_on:?}");
    assert!(press_share(&mut full), "Share stays live with the full content");
}

/// Regression: two retries only, about 1 s then about 3 s after each failure, never a third.
#[test]
fn the_retry_waits_are_one_then_three_seconds_and_there_are_two() {
    let ctx = crate::icons::test_context();
    let mut v = Viewer::new(EventId::new("$a"), false, "a.png".into());
    let waits = |v: &Viewer| v.retry_wait(Instant::now()).unwrap();
    v.set_original(&ctx, Err(MediaError::Failed));
    let first = waits(&v);
    assert!(first > Duration::from_millis(900) && first <= Duration::from_secs(1), "first wait {first:?}");
    v.set_original(&ctx, Err(MediaError::Deadline));
    let second = waits(&v);
    assert!(second > Duration::from_millis(2900) && second <= Duration::from_secs(3), "second wait {second:?}");
    v.set_original(&ctx, Err(MediaError::Failed));
    assert!(v.failed && v.retry_wait(Instant::now()).is_none(), "no third retry");
}
