#![cfg(feature = "sdk")]
#![recursion_limit = "512"]

use matrix_engine::room_sync::RoomListWorker;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

/// The UI reads `is_done` only after a wake: one wake must come after the worker's `done` is set.
/// Own test binary: the wake hook is process-wide.
#[test]
fn a_wake_follows_the_worker_done_flag() {
    let (worker, _events) = RoomListWorker::spawn(std::future::pending).unwrap();
    let control = worker.control();
    let seen_done = Arc::new(AtomicBool::new(false));
    let (c, s) = (control.clone(), seen_done.clone());
    matrix_engine::wake::set(move || {
        if c.is_done() {
            s.store(true, Ordering::Release);
        }
    });
    control.stop();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !seen_done.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline, "no wake saw `done`: the UI would wait for the next unrelated repaint");
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(worker);
}
