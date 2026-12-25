//! Polls a stream with one waker for its whole life.
//!
//! The room list of matrix-sdk-ui waits for its filter in an `async_cell::AsyncCell` (0.2.3, no fixed release):
//! a poll with a waker that is not `will_wake` with the stored one chains both, and from then on every poll adds
//! a link. Waking or dropping that chain recurses once per link and overflows the stack.

use futures_util::Stream;
use futures_util::task::AtomicWaker;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

/// Forwards to the waker of the latest poll.
struct Latest(AtomicWaker);

impl Wake for Latest {
    fn wake(self: Arc<Self>) {
        self.0.wake();
    }
}

pub(crate) struct StableWaker<S> {
    inner: S,
    latest: Arc<Latest>,
    waker: Waker,
}

impl<S> StableWaker<S> {
    pub(crate) fn new(inner: S) -> Self {
        let latest = Arc::new(Latest(AtomicWaker::new()));
        let waker = Waker::from(latest.clone());
        Self { inner, latest, waker }
    }
}

impl<S: Stream + Unpin> Stream for StableWaker<S> {
    type Item = S::Item;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<S::Item>> {
        // Register first: a wake during the inner poll must reach this caller.
        self.latest.0.register(cx.waker());
        let this = &mut *self;
        Pin::new(&mut this.inner).poll_next(&mut Context::from_waker(&this.waker))
    }
}

#[cfg(test)]
mod tests {
    use super::StableWaker;
    use futures_util::{Stream, stream};
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Wake, Waker};

    const CHILD: &str = "STABLE_WAKER_CHILD";

    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    // An overflow aborts the whole process, so it runs in a child: this test binary again.
    #[test]
    fn a_million_wakers_do_not_overflow_a_2mib_stack() {
        if std::env::var_os(CHILD).is_none() {
            let name = "stable_waker::tests::a_million_wakers_do_not_overflow_a_2mib_stack";
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", name, "--nocapture"])
                .env(CHILD, "1")
                .output()
                .unwrap();
            let log = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "child died: {:?}\n{log}", out.status);
            assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"), "child ran no test");
            return;
        }
        let run = || {
            let cell = async_cell::sync::AsyncCell::<u8>::shared();
            let mut waiting = StableWaker::new(Box::pin(stream::once(cell.take_shared())));
            let mut last = None;
            for _ in 0..1_000_000 {
                // A new waker each time, never `will_wake` with the previous one.
                let count = Arc::new(Count(AtomicUsize::new(0)));
                let waker = Waker::from(count.clone());
                assert!(Pin::new(&mut waiting).poll_next(&mut Context::from_waker(&waker)).is_pending());
                last = Some(count);
            }
            cell.set(1); // wakes the whole chain
            assert_eq!(last.unwrap().0.load(Ordering::SeqCst), 1, "the latest waker is woken");
            let waker = Waker::from(Arc::new(Count(AtomicUsize::new(0))));
            let next = Pin::new(&mut waiting).poll_next(&mut Context::from_waker(&waker));
            assert_eq!(next, std::task::Poll::Ready(Some(1)));
        };
        std::thread::Builder::new().stack_size(2 << 20).spawn(run).unwrap().join().unwrap();
    }
}
