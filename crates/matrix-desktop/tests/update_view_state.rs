#![cfg(any(target_os = "linux", target_os = "windows"))]
//! View/state of the update offer (AUTO_UPDATE.md §3): dot + row from one state, «Più tardi», guard, channels.
//! One process-global state (`shared_state`, `dismiss_indicator`): the order lives in a single test.
use matrix_desktop::update::{self, channel::Channel, stage::Ready};
use std::cell::Cell;

#[test]
fn ready_shows_dot_row_and_label_until_later() {
    assert_eq!(update::announced(), None, "nothing staged: no dot, no row");
    update::shared_state().lock().unwrap().ready =
        Some(Ready { version: "1.2.3".into(), build: 9, path: "x".into(), size: 1, sha256: String::new() });
    // Dot (menu button) and row (drawer) both read announced().
    let v = update::announced().expect("Ready -> dot and row");
    assert_eq!(update::indicator_row(&v), "Update available · 1.2.3");
    assert_eq!(update::indicator_label(&v), "Update available, version 1.2.3");
    update::dismiss_indicator();
    assert_eq!(update::announced(), None, "«Più tardi» hides dot and row");
    assert!(update::shared_state().lock().unwrap().ready.is_some(), "the update stays ready");
}

#[test]
fn unsent_text_defers_and_never_installs() {
    let calls = Cell::new(0);
    let spy = || { calls.set(calls.get() + 1); Err("Update failed: folder not writable".into()) };
    assert_eq!(update::install_unless_unsent(true, spy), "Update postponed: message not sent");
    assert_eq!(calls.get(), 0, "install_staged must not run");
    assert_eq!(update::install_unless_unsent(false, spy), "Update failed: folder not writable");
    assert_eq!(calls.get(), 1);
}

#[test]
fn check_switch_only_on_self_updating_channels() {
    let p = || "x".into();
    for (c, shown) in [
        (Channel::AppImage { target: p() }, true),
        (Channel::WindowsPortable { exe: p() }, true),
        (Channel::MacStore, false),
        (Channel::Flatpak, false),
        (Channel::SystemPackage, false),
        (Channel::Unknown, false),
    ] {
        assert_eq!(c.self_updates(), shown, "{c:?}");
    }
}

#[test]
fn the_lock_is_held_through_the_install_and_unknown_means_busy() {
    use std::{convert::Infallible, rc::Rc};
    // The lock is a token that records when it is dropped.
    struct Token(Rc<Cell<i32>>);
    impl Drop for Token { fn drop(&mut self) { self.0.set(self.0.get() - 1) } }
    let run = |granted: bool| {
        let (held, held_at_install) = (Rc::new(Cell::new(0)), Cell::new(None));
        let line = update::install_locked(
            || granted.then(|| { held.set(held.get() + 1); Token(held.clone()) }),
            || -> Result<Infallible, String> { held_at_install.set(Some(held.get())); Err("Update failed: error".into()) },
        );
        (line, held.get(), held_at_install.get())
    };
    // Idle: installs with the lock held; the failed install releases it.
    assert_eq!(run(true), ("Update failed: error".into(), 0, Some(1)));
    // Busy or unknown state (`None`): never installed.
    assert_eq!(run(false), ("Update postponed: message not sent".into(), 0, None));
}
