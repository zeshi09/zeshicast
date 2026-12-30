//! Worker threads that push back to the main loop (R4.1).
//!
//! Before this module, every background job copied the same shape: spawn a
//! thread, send the result into an `mpsc` channel, and poll the channel from a
//! `glib::timeout_add_local` timer. The timers woke the main loop for nothing
//! while the job was running and kept the channel plumbing at each call site.
//!
//! Here the worker pushes its result into a small async mailbox and wakes the
//! main context only when a value is ready, so the main loop sleeps in between.
//! A `Worker` also carries a generation counter: starting a newer job on the
//! same `Worker` supersedes the older one, and a late result is dropped.

use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use gtk::glib;

use crate::app::apps_refresh::AppsWatch;

/// Monotonic generation counter; `Arc` because worker threads read it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Generation(Arc<AtomicU64>);

impl Generation {
    /// Starts a new generation and returns its number.
    pub(crate) fn begin(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Has anything started since `generation`?
    pub(crate) fn is_current(&self, generation: u64) -> bool {
        self.0.load(Ordering::SeqCst) == generation
    }
}

struct Inner<T> {
    queue: VecDeque<T>,
    waker: Option<Waker>,
    closed: bool,
    senders: usize,
}

/// Single-producer mailbox from a worker thread to the main context.
struct Mailbox<T> {
    inner: Mutex<Inner<T>>,
}

impl<T> Mailbox<T> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                queue: VecDeque::new(),
                waker: None,
                closed: false,
                senders: 0,
            }),
        })
    }

    /// Creates a sender and counts it, so the consumer sees the stream end
    /// when the last sender is dropped.
    fn pusher(self: &Arc<Self>) -> Pusher<T> {
        if let Ok(mut inner) = self.inner.lock() {
            inner.senders += 1;
        }
        Pusher {
            mailbox: Arc::clone(self),
        }
    }

    fn push(&self, value: T) -> bool {
        let waker = {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if inner.closed {
                return false;
            }
            inner.queue.push_back(value);
            inner.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
        true
    }

    fn close(&self) {
        let waker = {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.closed = true;
            inner.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn poll(&self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(value) = inner.queue.pop_front() {
            return Poll::Ready(Some(value));
        }
        if inner.closed {
            return Poll::Ready(None);
        }
        inner.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

struct Recv<T> {
    mailbox: Arc<Mailbox<T>>,
}

impl<T> Recv<T> {
    /// Awaits one value; `None` once the sender is gone and the queue is empty.
    async fn next(&mut self) -> Option<T> {
        std::future::poll_fn(|cx| self.mailbox.poll(cx)).await
    }
}

impl<T> Drop for Recv<T> {
    /// Nobody will read any more: refuse later values instead of queueing
    /// them for ever.
    fn drop(&mut self) {
        let (queued, waker) = {
            let mut inner = self.mailbox.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.closed = true;
            (std::mem::take(&mut inner.queue), inner.waker.take())
        };
        // Outside the lock: a queued value may own a sender of this mailbox.
        drop(queued);
        drop(waker);
    }
}

/// Sending half of a pushed stream; cheap to clone and safe to move to a
/// worker thread (and to share when wrapped in `Arc`).
pub(crate) struct Pusher<T> {
    mailbox: Arc<Mailbox<T>>,
}

impl<T> Clone for Pusher<T> {
    /// Counted like the first sender: `Drop` uncounts every one, and an
    /// uncounted clone closed the stream for the senders still alive.
    fn clone(&self) -> Self {
        self.mailbox.pusher()
    }
}

impl<T> Pusher<T> {
    /// Hands `value` to the main thread without blocking. Returns `false`
    /// once the receiver is gone.
    pub(crate) fn send(&self, value: T) -> bool {
        self.mailbox.push(value)
    }
}

impl<T> Drop for Pusher<T> {
    fn drop(&mut self) {
        let close = {
            let mut inner = self.mailbox.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.senders = inner.senders.saturating_sub(1);
            inner.senders == 0 && !inner.closed
        };
        if close {
            self.mailbox.close();
        }
    }
}

/// Handle for cancelling a job: once cancelled, its result is dropped
/// instead of being handed to the main-thread callback.
#[derive(Clone, Default)]
pub(crate) struct JobHandle {
    cancelled: Rc<std::cell::Cell<bool>>,
}

impl JobHandle {
    #[cfg(test)]
    pub(crate) fn cancel(&self) {
        self.cancelled.set(true);
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.get()
    }
}

/// Runs `work` on a worker thread and hands its result to `on_ui` on the
/// main thread. A panic in `work` is swallowed and simply delivers nothing.
pub(crate) fn spawn_blocking_then<T, W, F>(work: W, on_ui: F) -> JobHandle
where
    T: Send + 'static,
    W: FnOnce() -> T + Send + 'static,
    F: FnOnce(T) + 'static,
{
    spawn_on(&glib::MainContext::default(), None, work, on_ui)
}

/// Runs `work` on a worker thread and hands its result to `on_ui` on `ctx`.
///
/// With a generation token the delivery is skipped once the worker finished
/// late and `generation` has moved on.
pub(crate) fn spawn_on<T, W, F>(
    ctx: &glib::MainContext,
    token: Option<(Generation, u64)>,
    work: W,
    on_ui: F,
) -> JobHandle
where
    T: Send + 'static,
    W: FnOnce() -> T + Send + 'static,
    F: FnOnce(T) + 'static,
{
    let mailbox = Mailbox::new();
    let worker_mailbox = Arc::clone(&mailbox);
    let spawned = std::thread::Builder::new()
        .name("zeshicast-worker".to_string())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work));
            if let Ok(value) = result {
                worker_mailbox.push(value);
            }
            worker_mailbox.close();
        });
    let cancel = JobHandle::default();
    if spawned.is_err() {
        mailbox.close();
        return cancel;
    }
    let future_cancel = cancel.clone();
    ctx.spawn_local(async move {
        let mut on_ui = Some(on_ui);
        let mut receiver = Recv { mailbox };
        if let Some(value) = receiver.next().await {
            let current = token
                .as_ref()
                .is_none_or(|(generation, number)| generation.is_current(*number));
            if current
                && !future_cancel.is_cancelled()
                && let Some(on_ui) = on_ui.take()
            {
                on_ui(value);
            }
        }
    });
    cancel
}

/// Runs `work` on a worker thread; every value it sends reaches `on_ui` on
/// `ctx`, in order, as long as `generation` has not moved on.
pub(crate) fn spawn_streaming<T, W, F>(
    ctx: &glib::MainContext,
    (generation, number): (Generation, u64),
    work: W,
    mut on_ui: F,
) where
    T: Send + 'static,
    W: FnOnce(&Pusher<T>) + Send + 'static,
    F: FnMut(T) + 'static,
{
    let (pusher, _job) = push_events_on(ctx, move |value| {
        if generation.is_current(number) {
            on_ui(value);
        }
    });
    let spawned = std::thread::Builder::new()
        .name("zeshicast-worker".to_string())
        .spawn(move || {
            // A panic ends the stream; what was sent before it still counts.
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&pusher))).is_ok()
        });
    if let Err(error) = spawned {
        log::warn!("could not start a worker thread: {error}");
    }
}

/// P3-2: picks up installed and removed applications. The folders are compared
/// and read on a worker, and the rows on screen are left alone, so nothing
/// moves under the cursor: the next search sees the new list.
pub(crate) fn refresh_apps(launcher: &Rc<std::cell::RefCell<crate::app::Zeshicast>>) {
    thread_local! {
        static WATCH: std::cell::RefCell<AppsWatch> = std::cell::RefCell::default();
    }
    let Some(check) = WATCH.with_borrow(AppsWatch::begin) else {
        return;
    };
    let launcher = Rc::clone(launcher);
    spawn_blocking_then(check, move |found| {
        if let Some(found) = found {
            WATCH.with_borrow_mut(|watch| watch.finish(found, &mut launcher.borrow_mut()));
        }
    });
}

/// Creates a push channel: values sent from any thread are handed to `on_ui`
/// on the main context, in order. The stream ends when the last `Pusher` is
/// dropped or the job is cancelled.
pub(crate) fn push_events<T, F>(on_ui: F) -> (Pusher<T>, JobHandle)
where
    T: Send + 'static,
    F: FnMut(T) + 'static,
{
    push_events_on(&glib::MainContext::default(), on_ui)
}

/// Like [`push_events`], and also runs `on_end` on the main context once the
/// last `Pusher` is gone and every queued value was delivered.
pub(crate) fn push_events_with_end<T, F, E>(on_ui: F, on_end: E) -> (Pusher<T>, JobHandle)
where
    T: Send + 'static,
    F: FnMut(T) + 'static,
    E: FnOnce() + 'static,
{
    push_events_with_end_on(&glib::MainContext::default(), on_ui, on_end)
}

fn push_events_on<T, F>(ctx: &glib::MainContext, on_ui: F) -> (Pusher<T>, JobHandle)
where
    T: Send + 'static,
    F: FnMut(T) + 'static,
{
    push_events_with_end_on(ctx, on_ui, || {})
}

fn push_events_with_end_on<T, F, E>(
    ctx: &glib::MainContext,
    mut on_ui: F,
    on_end: E,
) -> (Pusher<T>, JobHandle)
where
    T: Send + 'static,
    F: FnMut(T) + 'static,
    E: FnOnce() + 'static,
{
    let mailbox = Mailbox::new();
    let pusher = mailbox.pusher();
    let cancel = JobHandle::default();
    let future_cancel = cancel.clone();
    let stream_mailbox = Arc::clone(&mailbox);
    ctx.spawn_local(async move {
        let mut receiver = Recv {
            mailbox: stream_mailbox,
        };
        while let Some(value) = receiver.next().await {
            if future_cancel.is_cancelled() {
                return;
            }
            on_ui(value);
        }
        if !future_cancel.is_cancelled() {
            on_end();
        }
    });
    (pusher, cancel)
}

/// Wakes the main context at most once per burst of changes (R4.7). `wake` is
/// safe to call from any thread; `on_ui` runs on the main loop once after the
/// first call and not again until that run finished.
pub(crate) struct Wakeup {
    pending: Arc<std::sync::atomic::AtomicBool>,
    pusher: Mutex<Pusher<()>>,
}

impl Wakeup {
    pub(crate) fn wake(&self) {
        if self.pending.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Ok(pusher) = self.pusher.lock() {
            pusher.send(());
        }
    }
}

/// Creates a coalescing [`Wakeup`] whose `on_ui` runs on the main context.
pub(crate) fn coalesced_wakeup(on_ui: impl FnMut() + 'static) -> Arc<Wakeup> {
    coalesced_wakeup_on(&glib::MainContext::default(), on_ui)
}

fn coalesced_wakeup_on(ctx: &glib::MainContext, mut on_ui: impl FnMut() + 'static) -> Arc<Wakeup> {
    let pending = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pending_ui = Arc::clone(&pending);
    let (pusher, _job) = push_events_with_end_on(
        ctx,
        move |()| {
            pending_ui.store(false, Ordering::SeqCst);
            on_ui();
        },
        || {},
    );
    Arc::new(Wakeup {
        pending,
        pusher: Mutex::new(pusher),
    })
}

/// Runs `work` on a worker thread with a [`Pusher`]; every value it pushes is
/// handed to `on_ui` on the main thread, in order. The stream ends when
/// `work` returns.
#[cfg(test)]
fn spawn_pushing_on<T, W, F>(ctx: &glib::MainContext, work: W, mut on_ui: F) -> JobHandle
where
    T: Send + 'static,
    W: FnOnce(Pusher<T>) + Send + 'static,
    F: FnMut(T) + 'static,
{
    let mailbox = Mailbox::new();
    let worker_mailbox = Arc::clone(&mailbox);
    let spawned = std::thread::Builder::new()
        .name("zeshicast-worker".to_string())
        .spawn(move || {
            let pusher = worker_mailbox.pusher();
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(pusher)));
            worker_mailbox.close();
        });
    let cancel = JobHandle::default();
    if spawned.is_err() {
        mailbox.close();
        return cancel;
    }
    let future_cancel = cancel.clone();
    ctx.spawn_local(async move {
        let mut receiver = Recv { mailbox };
        while let Some(value) = receiver.next().await {
            if future_cancel.is_cancelled() {
                return;
            }
            on_ui(value);
        }
    });
    cancel
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Duration;

    /// Pumps a private main context until `done` holds. Blocks on the context
    /// itself (no polling); a glib timeout source on the same context is the
    /// safety net that ends a stuck test after 5 s.
    fn pump_until(ctx: &glib::MainContext, done: impl Fn() -> bool) {
        let expired = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&expired);
        let guard = glib::timeout_source_new(
            Duration::from_secs(5),
            None,
            glib::Priority::DEFAULT,
            move || {
                flag.store(true, Ordering::SeqCst);
                glib::ControlFlow::Break
            },
        );
        guard.attach(Some(ctx));
        while !done() && !expired.load(Ordering::SeqCst) {
            ctx.iteration(true);
        }
        guard.destroy();
        assert!(done(), "the worker result never reached the main context");
    }

    #[test]
    fn a_result_runs_on_the_thread_that_owns_the_context() {
        let ctx = glib::MainContext::new();
        let main_thread = std::thread::current().id();
        let seen = Rc::new(Cell::new(None));
        let seen_c = Rc::clone(&seen);
        let done = Rc::new(Cell::new(false));
        let done_c = Rc::clone(&done);
        let _job = spawn_on(
            &ctx,
            None,
            move || {
                assert_ne!(std::thread::current().id(), main_thread);
                42
            },
            move |value| {
                seen_c.set(Some(value));
                done_c.set(true);
            },
        );
        pump_until(&ctx, || done.get());
        assert_eq!(seen.get(), Some(42));
    }

    #[test]
    fn a_superseded_job_drops_its_late_result() {
        let ctx = glib::MainContext::new();
        let generation = Generation::default();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let delivered = Rc::new(std::cell::RefCell::new(Vec::<&'static str>::new()));
        let finished = Rc::new(Cell::new(0usize));

        let d1 = Rc::clone(&delivered);
        let f1 = Rc::clone(&finished);
        let first_token = generation.begin();
        let _first = spawn_on(
            &ctx,
            Some((generation.clone(), first_token)),
            move || {
                let _ = release_rx.recv();
                "first"
            },
            move |value| {
                d1.borrow_mut().push(value);
                f1.set(f1.get() + 1);
            },
        );

        let d2 = Rc::clone(&delivered);
        let f2 = Rc::clone(&finished);
        let second_token = generation.begin();
        let _second = spawn_on(
            &ctx,
            Some((generation.clone(), second_token)),
            || "second",
            move |value| {
                d2.borrow_mut().push(value);
                f2.set(f2.get() + 1);
            },
        );

        pump_until(&ctx, || finished.get() == 1);
        release_tx.send(()).expect("release the first job");
        // The first job's callback is dropped once its future has run to the
        // end, delivered or not: only `finished` itself and the second job's
        // (already consumed) clone are left.
        pump_until(&ctx, || Rc::strong_count(&finished) == 1);
        assert_eq!(delivered.borrow().as_slice(), ["second"]);
        assert_eq!(finished.get(), 1);
    }

    #[test]
    fn a_cancelled_job_drops_its_result() {
        let ctx = glib::MainContext::new();
        let delivered = Rc::new(Cell::new(false));
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let job = spawn_on(
            &ctx,
            None,
            move || {
                let _ = release_rx.recv();
                7
            },
            {
                let delivered = Rc::clone(&delivered);
                move |_| delivered.set(true)
            },
        );
        job.cancel();
        release_tx.send(()).expect("release the job");
        // The callback (and its clone of `delivered`) is dropped when the
        // future finishes, so this is "the result arrived and was discarded".
        pump_until(&ctx, || Rc::strong_count(&delivered) == 1);
        assert!(!delivered.get());
    }

    #[test]
    fn a_cloned_pusher_keeps_the_stream_open() {
        let mailbox = Mailbox::<u32>::new();
        let first = mailbox.pusher();
        let second = first.clone();
        drop(first);
        assert!(second.send(1), "dropping one clone closed the stream");
        drop(second);
        assert!(!mailbox.push(2), "the last sender's drop ends the stream");
    }

    #[test]
    fn send_fails_once_the_receiver_is_dropped() {
        let mailbox = Mailbox::new();
        let pusher = mailbox.pusher();
        let receiver = Recv {
            mailbox: Arc::clone(&mailbox),
        };
        let queued = Arc::new(());
        assert!(pusher.send(Arc::clone(&queued)));
        drop(receiver);
        assert_eq!(Arc::strong_count(&queued), 1, "the queue is emptied");
        assert!(!pusher.send(Arc::clone(&queued)));
        assert_eq!(Arc::strong_count(&queued), 1);
    }

    #[test]
    fn send_fails_after_a_cancelled_stream_ends() {
        let ctx = glib::MainContext::new();
        let (pusher, job) = push_events_on(&ctx, |_: u32| panic!("cancelled"));
        job.cancel();
        // The stream notices the cancel on its next value and drops the
        // receiver.
        pusher.send(0);
        while ctx.iteration(false) {}
        assert!(!pusher.send(1));
    }

    #[test]
    fn push_events_delivers_from_another_thread_in_order() {
        let ctx = glib::MainContext::new();
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let done = Rc::new(Cell::new(false));
        let seen_c = Rc::clone(&seen);
        let done_c = Rc::clone(&done);
        let (pusher, job) = push_events_on(&ctx, move |n| {
            seen_c.borrow_mut().push(n);
            if n == 2 {
                done_c.set(true);
            }
        });
        let sender = std::thread::spawn(move || {
            pusher.send(0);
            pusher.send(1);
            pusher.send(2);
        });
        sender.join().expect("sender thread");
        pump_until(&ctx, || done.get());
        job.cancel();
        assert_eq!(*seen.borrow(), vec![0, 1, 2]);
    }

    #[test]
    fn a_pushed_stream_arrives_in_order_and_ends_when_work_returns() {
        let ctx = glib::MainContext::new();
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let ended = Rc::new(Cell::new(false));
        let seen_c = Rc::clone(&seen);
        let ended_c = Rc::clone(&ended);
        let _job = spawn_pushing_on(
            &ctx,
            |pusher| {
                for n in 0..5 {
                    pusher.send(n);
                }
            },
            move |n| {
                seen_c.borrow_mut().push(n);
                if n == 4 {
                    ended_c.set(true);
                }
            },
        );
        pump_until(&ctx, || ended.get());
        // The stream ends when `work` returns: the future then finishes and
        // drops `on_ui` (and its clone of `seen`) on this thread. Waiting for
        // that also keeps `ctx` alive until the worker's last wake: dropping
        // it earlier could leave the worker's waker holding the last
        // reference, so the still-pending future would be finalized on the
        // worker thread, which aborts.
        pump_until(&ctx, || Rc::strong_count(&seen) == 1);
        assert_eq!(*seen.borrow(), vec![0, 1, 2, 3, 4]);
    }
}
