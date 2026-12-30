//! Search flow: debounce keystrokes, drop stale results (M-1).
//!
//! Typing in the palette used to run a full search — including providers that
//! fork processes — synchronously from `connect_changed`, once per keystroke.
//! This module owns the two pieces of state that make that behaviour correct:
//!
//! * a **debounce timer**, so a burst of keystrokes starts one search instead of
//!   ten (re-arming cancels the pending callback);
//! * a **generation counter**, so the result of a slow search that finishes
//!   after a newer one was started cannot overwrite the newer result.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib;

use crate::action::Action;

/// How long the entry has to stay unchanged, inside a burst of keystrokes,
/// before the search runs. Was 80 ms; measure.sh showed keystroke → results
/// at 108 ms, almost all of it this delay plus the poll below (Q2.4).
pub(crate) const SEARCH_DEBOUNCE: Duration = Duration::from_millis(50);

/// Leading-edge debounce (Q2.4): a keystroke after a pause of at least
/// [`SEARCH_DEBOUNCE`] searches at once; only keystrokes inside a burst wait,
/// so the burst still runs one search instead of ten.
#[must_use]
pub(crate) fn debounce_delay(since_previous_keystroke: Option<Duration>) -> Duration {
    match since_previous_keystroke {
        Some(gap) if gap < SEARCH_DEBOUNCE => SEARCH_DEBOUNCE,
        _ => Duration::ZERO,
    }
}

/// What a press of Enter in the search root should do (R2.1, T#3).
///
/// `rendered_query` is the query the list on screen was built for, `entry_text`
/// is what the field holds now, and `enter_pending` says whether an earlier
/// Enter is already waiting for the fresh list of this exact text (an Enter
/// deferred for other text never carries over).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnterDecision {
    /// The list matches the text: run the selected row now.
    Run,
    /// The list is stale and no Enter is waiting yet: defer and arm the timer.
    Defer,
    /// The list is stale and an Enter is already waiting: leave that one alone.
    KeepWaiting,
}

#[must_use]
pub(crate) fn enter_decision(
    rendered_query: &str,
    entry_text: &str,
    enter_pending: bool,
) -> EnterDecision {
    if rendered_query == entry_text {
        EnterDecision::Run
    } else if enter_pending {
        EnterDecision::KeepWaiting
    } else {
        EnterDecision::Defer
    }
}

/// How opening the palette refreshes the root list (R4.6, G7).
///
/// Showing used to run `set_text("")` -- whose `changed` handler starts a
/// search -- and then a second, synchronous search of its own: two renders and
/// one of them blocking the main thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShowRefresh {
    /// Clearing the text changes the entry, and its `changed` handler already
    /// queues the (single) search for the empty query.
    ViaEntryChange,
    /// The entry is empty already, so clearing it emits nothing: ask the flow.
    Explicit,
}

#[must_use]
pub(crate) fn show_refresh(entry_text_before_clear: &str) -> ShowRefresh {
    if entry_text_before_clear.is_empty() {
        ShowRefresh::Explicit
    } else {
        ShowRefresh::ViaEntryChange
    }
}

thread_local! {
    static SHARED: SearchFlow = SearchFlow::new();
}

/// The one flow of the palette. Keystrokes and refreshes (show, pin, forms)
/// share its generation counter, so whichever starts last wins and an older
/// result can never overwrite a newer list (R2.1, R4.6).
pub(crate) fn shared() -> SearchFlow {
    SHARED.with(SearchFlow::clone)
}

/// How long the slow providers may hold back the list before the rows of the
/// others are shown on their own (P3-1). Usually everything answers sooner and
/// the list is rendered once.
const QUICK_LIST_PATIENCE: Duration = Duration::from_millis(30);

/// Which list a search delivers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Slow providers are still to answer; the same query is delivered again.
    Quick,
    Complete,
}

/// Schedules `callback` after `delay` and returns its cancel handle.
///
/// The real implementation is `glib::timeout_add_local_once`; tests substitute a
/// fake, so the coalescing rule can be checked deterministically — without a
/// main loop, and without depending on wall-clock timing.
type ArmFn = Rc<dyn Fn(Duration, Box<dyn FnOnce()>) -> Box<dyn Fn()>>;

type CancelFn = Box<dyn Fn()>;

/// One-shot timer that can be re-armed; arming again cancels the pending
/// callback, which is what coalesces a keystroke burst.
#[derive(Clone)]
struct Debounce {
    arm: ArmFn,
    pending: Rc<RefCell<Option<CancelFn>>>,
}

impl Debounce {
    fn new() -> Self {
        Self {
            arm: Rc::new(|delay, callback| {
                let id = glib::timeout_add_local_once(delay, callback);
                let slot = std::cell::Cell::new(Some(id));
                Box::new(move || {
                    if let Some(id) = slot.take() {
                        id.remove();
                    }
                })
            }),
            pending: Rc::new(RefCell::new(None)),
        }
    }

    #[cfg(test)]
    fn with_arm_fn(arm: ArmFn) -> Self {
        Self {
            arm,
            pending: Rc::new(RefCell::new(None)),
        }
    }

    fn arm(&self, delay: Duration, callback: impl FnOnce() + 'static) {
        self.cancel();
        let pending = Rc::clone(&self.pending);
        let cancel = (self.arm)(
            delay,
            Box::new(move || {
                *pending.borrow_mut() = None;
                callback();
            }),
        );
        *self.pending.borrow_mut() = Some(cancel);
    }

    fn cancel(&self) {
        if let Some(cancel) = self.pending.borrow_mut().take() {
            cancel();
        }
    }
}

/// Debounce + generation for one search entry.
#[derive(Clone)]
pub(crate) struct SearchFlow {
    generation: crate::ui::worker::Generation,
    debounce: Debounce,
    /// When the previous request arrived, for [`debounce_delay`].
    last_request: Rc<std::cell::Cell<Option<std::time::Instant>>>,
}

impl SearchFlow {
    pub(crate) fn new() -> Self {
        Self {
            generation: crate::ui::worker::Generation::default(),
            debounce: Debounce::new(),
            last_request: Rc::default(),
        }
    }

    /// Test constructor: replaces the glib timer with `arm`.
    #[cfg(test)]
    fn with_arm_fn(arm: ArmFn) -> Self {
        Self {
            generation: crate::ui::worker::Generation::default(),
            debounce: Debounce::with_arm_fn(arm),
            last_request: Rc::default(),
        }
    }

    /// The synchronous variant of [`Self::request_off_thread`]: only the last
    /// query of a burst is searched, and `deliver` runs only if no newer query
    /// arrived while `search` ran. Kept for the coalescing tests, which need no
    /// thread and no timing.
    #[cfg(test)]
    pub(crate) fn request(
        &self,
        query: String,
        search: impl FnOnce(&str) -> Vec<Action> + 'static,
        deliver: impl FnOnce(Vec<Action>) + 'static,
    ) {
        self.request_after(SEARCH_DEBOUNCE, query, search, deliver);
    }

    #[cfg(test)]
    fn request_after(
        &self,
        delay: Duration,
        query: String,
        search: impl FnOnce(&str) -> Vec<Action> + 'static,
        deliver: impl FnOnce(Vec<Action>) + 'static,
    ) {
        let generation = self.generation.clone();
        let token = self.generation.begin();
        self.debounce.arm(delay, move || {
            if !generation.is_current(token) {
                return;
            }
            let actions = search(&query);
            if generation.is_current(token) {
                deliver(actions);
            }
        });
    }

    /// Debounced search on a worker thread (M-1).
    ///
    /// `snapshot` builds the search inputs on the main thread when the delay
    /// elapses, `search` runs off it, and `deliver` runs back on the main thread
    /// -- only if no newer query was started in the meantime. Providers fork
    /// processes, so this is what keeps typing responsive while a search runs.
    /// `search` returns the complete list and may hand out a quick one before.
    pub(crate) fn request_off_thread<Data, Snapshot, Search, Deliver>(
        &self,
        query: String,
        snapshot: Snapshot,
        search: Search,
        mut deliver: Deliver,
    ) where
        Data: Send + 'static,
        Snapshot: FnOnce() -> Data + 'static,
        Search: FnOnce(&Data, &str, &dyn Fn(Vec<Action>)) -> Vec<Action> + Send + 'static,
        Deliver: FnMut(Vec<Action>, Phase) + 'static,
    {
        let now = std::time::Instant::now();
        let gap = self
            .last_request
            .replace(Some(now))
            .map(|previous| now.duration_since(previous));
        let generation = self.generation.clone();
        // R2.1: a new keystroke starts a new generation *before* the debounce,
        // so a result that belonged to an older query can no longer be
        // delivered, and an armed timer cannot run a superseded search.
        let token = self.generation.begin();
        self.debounce.arm(debounce_delay(gap), move || {
            if !generation.is_current(token) {
                return;
            }
            let data = snapshot();
            // R4.1: the worker pushes its lists back to the main loop instead
            // of a timer polling a channel; the generation token drops a list
            // that is stale by the time it arrives (M-1). A panicking search
            // delivers nothing more and leaves the previous rows on screen.
            crate::ui::worker::spawn_streaming(
                &glib::MainContext::default(),
                (generation.clone(), token),
                move |pusher| {
                    let list = search(&data, &query, &|list| {
                        pusher.send((list, Phase::Quick));
                    });
                    pusher.send((list, Phase::Complete));
                },
                move |(list, phase)| deliver(list, phase),
            );
        });
    }

    /// [`Self::request_off_thread`] for the root list.
    pub(crate) fn request_root_search(
        &self,
        query: String,
        snapshot: impl FnOnce() -> crate::search::snapshot::SearchData + 'static,
        deliver: impl FnMut(Vec<Action>, Phase) + 'static,
    ) {
        self.request_off_thread(
            query,
            snapshot,
            |data: &crate::search::snapshot::SearchData, query, quick| {
                data.search_in_phases(query, QUICK_LIST_PATIENCE, quick)
            },
            deliver,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_keystroke_after_a_pause_searches_at_once_a_burst_waits() {
        assert_eq!(debounce_delay(None), Duration::ZERO, "first keystroke");
        assert_eq!(
            debounce_delay(Some(Duration::from_millis(400))),
            Duration::ZERO
        );
        assert_eq!(debounce_delay(Some(SEARCH_DEBOUNCE)), Duration::ZERO);
        assert_eq!(
            debounce_delay(Some(Duration::from_millis(20))),
            SEARCH_DEBOUNCE
        );
    }

    #[test]
    fn a_newer_query_stops_the_stream_of_an_older_one() {
        let ctx = glib::MainContext::new();
        let generation = crate::ui::worker::Generation::default();
        let token = generation.begin();
        let seen: Rc<RefCell<Vec<Phase>>> = Rc::default();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (seen_c, newer) = (Rc::clone(&seen), generation.clone());
        crate::ui::worker::spawn_streaming(
            &ctx,
            (generation.clone(), token),
            move |pusher| {
                pusher.send(Phase::Quick);
                let _ = wait.recv();
                pusher.send(Phase::Complete);
            },
            move |phase| {
                seen_c.borrow_mut().push(phase);
                // The next keystroke arrives while slow providers still work.
                newer.begin();
                let _ = go.send(());
            },
        );
        // The closure above is dropped when the stream has ended.
        while Rc::strong_count(&seen) > 1 {
            ctx.iteration(true);
        }
        assert_eq!(*seen.borrow(), vec![Phase::Quick]);
    }

    /// Callbacks queued by the fake timer; cancelling empties a slot.
    type Queue = Rc<RefCell<Vec<Option<Box<dyn FnOnce()>>>>>;

    /// A stand-in for `glib::timeout_add_local_once`: callbacks wait in `queue`
    /// until the test fires them, and cancelling drops the queued callback.
    fn fake_timer(queue: Queue) -> ArmFn {
        Rc::new(move |_delay, callback| {
            let index = {
                let mut queue = queue.borrow_mut();
                queue.push(Some(callback));
                queue.len() - 1
            };
            let queue = Rc::clone(&queue);
            Box::new(move || {
                if let Some(slot) = queue.borrow_mut().get_mut(index) {
                    *slot = None;
                }
            })
        })
    }

    fn fire_survivors(queue: &Queue) {
        loop {
            let next = queue.borrow_mut().iter_mut().find_map(Option::take);
            match next {
                Some(callback) => callback(),
                None => break,
            }
        }
    }

    #[test]
    fn search_runs_off_the_main_thread() {
        let main_thread = std::thread::current().id();
        let (tx, rx) = std::sync::mpsc::channel();
        let _job = crate::ui::worker::spawn_blocking_then(
            move || {
                let _ = tx.send(std::thread::current().id());
            },
            |_| {},
        );
        let worker = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the worker ran");
        assert_ne!(
            worker, main_thread,
            "providers fork processes, so the search must not run on the main loop"
        );
    }

    #[test]
    fn a_panicking_search_does_not_wedge_the_flow() {
        let ctx = glib::MainContext::new();
        let delivered = Rc::new(Cell::new(false));
        let delivered_c = Rc::clone(&delivered);
        let _job = crate::ui::worker::spawn_on(
            &ctx,
            None,
            || -> Vec<Action> { panic!("provider blew up") },
            move |_| delivered_c.set(true),
        );
        // The result callback is dropped once the job's future has finished,
        // delivered or not: that is the signal the panic was dealt with.
        let expired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let expired_c = std::sync::Arc::clone(&expired);
        let guard = glib::timeout_source_new(
            Duration::from_secs(5),
            None,
            glib::Priority::DEFAULT,
            move || {
                expired_c.store(true, std::sync::atomic::Ordering::SeqCst);
                glib::ControlFlow::Break
            },
        );
        guard.attach(Some(&ctx));
        while Rc::strong_count(&delivered) > 1 && !expired.load(std::sync::atomic::Ordering::SeqCst)
        {
            ctx.iteration(true);
        }
        guard.destroy();
        assert_eq!(
            Rc::strong_count(&delivered),
            1,
            "the panicked job never finished"
        );
        assert!(
            !delivered.get(),
            "a panicking provider delivers nothing instead of hanging the palette"
        );
    }

    #[test]
    fn stale_results_are_discarded() {
        let generation = crate::ui::worker::Generation::default();
        let first = generation.begin();
        let second = generation.begin();

        assert!(
            !generation.is_current(first),
            "an older generation is stale"
        );
        assert!(generation.is_current(second));
    }

    #[test]
    fn debounce_coalesces_keystrokes() {
        // Ten keystrokes in a row must run one search, not ten.
        let queue = Rc::new(RefCell::new(Vec::new()));
        let flow = SearchFlow::with_arm_fn(fake_timer(Rc::clone(&queue)));
        let searches = Rc::new(Cell::new(0usize));
        let delivered = Rc::new(Cell::new(0usize));

        for _ in 0..10 {
            let searches = Rc::clone(&searches);
            let delivered = Rc::clone(&delivered);
            flow.request(
                "q".to_string(),
                move |_| {
                    searches.set(searches.get() + 1);
                    Vec::new()
                },
                move |_| delivered.set(delivered.get() + 1),
            );
        }

        assert_eq!(searches.get(), 0, "nothing runs before the delay elapses");
        assert_eq!(
            queue.borrow().iter().filter(|slot| slot.is_some()).count(),
            1,
            "only the last keystroke of the burst survives"
        );

        fire_survivors(&queue);
        assert_eq!(searches.get(), 1);
        assert_eq!(delivered.get(), 1);
    }

    #[test]
    fn a_result_that_became_stale_while_searching_is_not_shown() {
        // A newer query starts while the older search is still running: the
        // older result must be dropped instead of replacing the newer one.
        let queue: Queue = Rc::new(RefCell::new(Vec::new()));
        let flow = SearchFlow::with_arm_fn(fake_timer(Rc::clone(&queue)));
        let shown = Rc::new(RefCell::new(Vec::<i32>::new()));

        let flow_for_search = flow.clone();
        let queue_for_search = Rc::clone(&queue);
        let shown_outer = Rc::clone(&shown);
        flow.request(
            "slow".to_string(),
            move |_| {
                // The user keeps typing while this search runs: generation 2 is
                // started and finishes first.
                flow_for_search.request("fast".to_string(), |_| Vec::new(), |_| {});
                fire_survivors(&queue_for_search);
                Vec::new()
            },
            move |_| shown_outer.borrow_mut().push(1),
        );

        fire_survivors(&queue);
        assert!(
            shown.borrow().is_empty(),
            "a result whose generation is no longer current must not be rendered"
        );
    }

    #[test]
    fn show_renders_once_whatever_the_entry_held() {
        // Text present: clearing it fires `changed`, which owns the one search.
        assert_eq!(show_refresh("fire"), ShowRefresh::ViaEntryChange);
        // Already empty: nothing fires, so exactly one explicit refresh.
        assert_eq!(show_refresh(""), ShowRefresh::Explicit);
    }

    #[test]
    fn a_refresh_supersedes_an_older_keystroke_search() {
        // Pin / form refreshes share the keystroke generation: the older
        // request must not deliver once the refresh has started.
        let queue: Queue = Rc::new(RefCell::new(Vec::new()));
        let flow = SearchFlow::with_arm_fn(fake_timer(Rc::clone(&queue)));
        let shown = Rc::new(RefCell::new(Vec::<&'static str>::new()));

        let s = Rc::clone(&shown);
        flow.request(
            "f".to_string(),
            |_| Vec::new(),
            move |_| s.borrow_mut().push("key"),
        );
        let s = Rc::clone(&shown);
        flow.request(
            "f".to_string(),
            |_| Vec::new(),
            move |_| s.borrow_mut().push("refresh"),
        );
        fire_survivors(&queue);

        assert_eq!(*shown.borrow(), vec!["refresh"]);
    }

    #[test]
    fn enter_runs_only_the_list_it_is_looking_at() {
        use EnterDecision::{Defer, KeepWaiting, Run};
        assert_eq!(enter_decision("fire", "fire", false), Run);
        assert_eq!(enter_decision("fire", "fire", true), Run);
        assert_eq!(enter_decision("f", "fire", false), Defer);
        assert_eq!(enter_decision("f", "fire", true), KeepWaiting);
        assert_eq!(enter_decision("", "f", false), Defer);
    }

    #[test]
    fn a_keystroke_before_the_timer_fires_drops_the_armed_search() {
        // R2.1: the generation begins at the keystroke, not when the timer
        // fires; an older armed callback must neither search nor deliver.
        let queue: Queue = Rc::new(RefCell::new(Vec::new()));
        let flow = SearchFlow::with_arm_fn(fake_timer(Rc::clone(&queue)));
        let searches = Rc::new(Cell::new(0usize));
        let delivered = Rc::new(Cell::new(0usize));

        let s = Rc::clone(&searches);
        let d = Rc::clone(&delivered);
        flow.request(
            "f".to_string(),
            move |_| {
                s.set(s.get() + 1);
                Vec::new()
            },
            move |_| d.set(d.get() + 1),
        );
        // The user typed another key before the timer fired.
        let _ = flow.generation.begin();
        fire_survivors(&queue);

        assert_eq!(searches.get(), 0, "a superseded timer must not search");
        assert_eq!(delivered.get(), 0);
    }
}
