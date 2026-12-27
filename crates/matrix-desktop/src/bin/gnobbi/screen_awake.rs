//! Keeps the phone's screen on while somebody asks (today the picture/video viewer). Desktop: bookkeeping only.
//! One flag in the system, so every requester goes through here. Android clears it itself in the background
//! (`MainActivity.onPause`); iOS says so through `set_away`.
use std::{cell::RefCell, collections::BTreeSet};

#[derive(Default)]
struct Awake {
    holders: BTreeSet<&'static str>,
    away: bool,
}

impl Awake {
    fn on(&self) -> bool {
        !self.away && !self.holders.is_empty()
    }
}

// UI thread only (on iOS that is the main thread, where the lifecycle observers run too).
thread_local! { static STATE: RefCell<Awake> = RefCell::default(); }

fn change(f: impl FnOnce(&mut Awake)) {
    STATE.with_borrow_mut(|s| {
        let was = s.on();
        f(s);
        if s.on() != was {
            apply(s.on());
        }
    });
}

/// `who` wants the screen on, or no longer does.
pub fn set(who: &'static str, wanted: bool) {
    change(|s| {
        if wanted { s.holders.insert(who); } else { s.holders.remove(who); }
    });
}

/// iOS: the app left the foreground or came back.
#[cfg(any(target_os = "ios", test))]
pub fn set_away(away: bool) {
    change(|s| s.away = away);
}

#[cfg(test)]
pub fn is_on() -> bool {
    STATE.with_borrow(Awake::on)
}

#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(unused_variables))]
fn apply(on: bool) {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    log::info!("gnobbi screen awake: {on}");
    #[cfg(target_os = "ios")]
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        objc2_ui_kit::UIApplication::sharedApplication(mtm).setIdleTimerDisabled(on);
    }
    #[cfg(target_os = "android")]
    crate::mobile::keep_screen_on(on);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_requester_and_the_background() {
        set("viewer", true);
        assert!(is_on());
        set("call", true);
        set("viewer", false);
        assert!(is_on(), "the other request stays");
        set_away(true);
        assert!(!is_on(), "background");
        set_away(false);
        assert!(is_on(), "back in the foreground");
        set("call", false);
        assert!(!is_on());
    }
}
