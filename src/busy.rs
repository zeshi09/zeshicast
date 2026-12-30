//! Background work the process must outlive (P5-3).
//!
//! Without a daemon the closed palette is all that keeps the process alive.
//! Work handed to a thread (an AI request, a script, an extension call) takes a
//! guard first, and the exit check waits until none is left. Unlike
//! `gio::ApplicationHoldGuard` it is `Send`, and needs no application.

use std::sync::atomic::{AtomicUsize, Ordering};

static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// One piece of unfinished work; dropping it ends it, a panic included.
#[must_use = "the work counts only while the guard lives"]
pub(crate) struct BusyGuard(&'static AtomicUsize);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Count a piece of work. Take it before spawning the thread and move it in,
/// so there is no gap in which the process may leave.
pub(crate) fn busy() -> BusyGuard {
    busy_on(&RUNNING)
}

fn busy_on(counter: &'static AtomicUsize) -> BusyGuard {
    counter.fetch_add(1, Ordering::SeqCst);
    BusyGuard(counter)
}

/// Whether any background work is unfinished.
pub fn background_work_running() -> bool {
    RUNNING.load(Ordering::SeqCst) > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_counts_until_its_guard_is_dropped_on_any_thread() {
        // Its own counter: the process-wide one is shared with other tests.
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let first = busy_on(&COUNTER);
        let second = busy_on(&COUNTER);
        assert_eq!(COUNTER.load(Ordering::SeqCst), 2);
        let panicked = std::thread::spawn(move || {
            let _held = second;
            panic!("the worker died");
        })
        .join();
        assert!(panicked.is_err());
        assert_eq!(COUNTER.load(Ordering::SeqCst), 1);
        drop(first);
        assert_eq!(COUNTER.load(Ordering::SeqCst), 0);
    }
}
