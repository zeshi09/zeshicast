//! Injectable time and the restart policy for background helper processes.
//!
//! Code that decides "has enough time passed?" takes a [`Clock`] (or plain
//! `Duration`s) instead of calling `Instant::now()` itself, so tests move time
//! by hand rather than sleeping. [`FakeClock`] is that hand; TTL caches (R8.4)
//! reuse the same trait.
//!
//! [`Backoff`] is the pure restart policy for respawn loops (`niri msg
//! event-stream`, `wl-paste --watch`): exponential delay between restarts, and
//! give up when the process keeps dying immediately (C19).

use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// A source of monotonic time.
pub(crate) trait Clock {
    fn now(&self) -> Instant;
}

/// An `Instant` captured once per process, to build test timelines from
/// (`origin() + offset`) without reading the clock inside a test: the
/// `Instant`-taking APIs only ever compare and subtract, so any fixed base
/// works. It lives outside `#[cfg(test)]` so the reading is not a test's.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn origin() -> Instant {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    *ORIGIN.get_or_init(Instant::now)
}

/// The real clock.
pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// A clock that only moves when told to; it never reads real time.
#[cfg(test)]
pub(crate) struct FakeClock {
    start: Instant,
    elapsed: std::cell::Cell<Duration>,
}

#[cfg(test)]
impl FakeClock {
    pub(crate) fn new() -> Self {
        Self {
            start: origin(),
            elapsed: std::cell::Cell::new(Duration::ZERO),
        }
    }

    pub(crate) fn advance(&self, by: Duration) {
        self.elapsed.set(self.elapsed.get() + by);
    }
}

#[cfg(test)]
impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.start + self.elapsed.get()
    }
}

/// What a respawn loop should do after its process exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    RetryAfter(Duration),
    GiveUp,
}

/// Exponential backoff with a "lived long enough" reset.
///
/// A run shorter than `healthy_after` counts as an immediate exit and extends
/// the streak; after `max_quick_exits` of them in a row the policy gives up. A
/// run that lived at least `healthy_after` clears the streak.
#[derive(Debug, Clone)]
pub(crate) struct Backoff {
    base: Duration,
    max: Duration,
    healthy_after: Duration,
    max_quick_exits: u32,
    quick_exits: u32,
}

impl Backoff {
    pub(crate) fn new(
        base: Duration,
        max: Duration,
        healthy_after: Duration,
        max_quick_exits: u32,
    ) -> Self {
        Self {
            base,
            max,
            healthy_after,
            max_quick_exits,
            quick_exits: 0,
        }
    }

    /// The policy for event-stream watchers: 1 s doubling to 1 min, a run of
    /// 10 s is healthy, five immediate exits in a row end the watcher.
    pub(crate) fn for_watchers() -> Self {
        Self::new(
            Duration::from_secs(1),
            Duration::from_secs(60),
            Duration::from_secs(10),
            5,
        )
    }

    /// Record an exit of a process that ran for `lived`.
    pub(crate) fn on_exit(&mut self, lived: Duration) -> Decision {
        if lived >= self.healthy_after {
            self.quick_exits = 0;
        } else {
            self.quick_exits += 1;
        }
        if self.quick_exits >= self.max_quick_exits {
            return Decision::GiveUp;
        }
        // streak 0 (a healthy run) and 1 both wait the base delay.
        let doublings = self.quick_exits.saturating_sub(1).min(16);
        let delay = self.base.saturating_mul(1 << doublings).min(self.max);
        Decision::RetryAfter(delay)
    }
}

/// Run `run_once` repeatedly until it returns `false` or the policy gives up.
/// `run_once` returns whether the loop should continue (`false` = nobody is
/// listening any more); `sleep` is injected so tests do not wait.
pub(crate) fn supervise(
    clock: &impl Clock,
    backoff: &mut Backoff,
    mut run_once: impl FnMut() -> bool,
    mut sleep: impl FnMut(Duration),
) {
    loop {
        let started = clock.now();
        if !run_once() {
            return;
        }
        match backoff.on_exit(clock.now().saturating_duration_since(started)) {
            Decision::RetryAfter(delay) => sleep(delay),
            Decision::GiveUp => return,
        }
    }
}

/// How long `wl-paste --watch` must live before it counts as running without
/// having delivered an event.
#[cfg(any(feature = "gui", test))]
pub(crate) const WATCHER_PROVEN_AFTER: Duration = Duration::from_secs(3);

/// Whether a clipboard watcher should switch the gdk fallback off: it has
/// delivered an event, or has stayed alive long enough to be trusted. Setting
/// the flag on spawn alone left the clipboard unmonitored when `wl-paste`
/// died at once (no Wayland, missing protocol) (G11).
#[cfg(any(feature = "gui", test))]
pub(crate) fn watcher_counts_as_running(got_event: bool, lived: Duration) -> bool {
    got_event || lived >= WATCHER_PROVEN_AFTER
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUICK: Duration = Duration::from_millis(50);

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn delays_grow_exponentially_and_cap() {
        let mut backoff = Backoff::new(secs(1), secs(4), secs(10), 10);
        let delays: Vec<_> = (0..5).map(|_| backoff.on_exit(QUICK)).collect();
        assert_eq!(
            delays,
            [1, 2, 4, 4, 4].map(|n| Decision::RetryAfter(secs(n)))
        );
    }

    #[test]
    fn gives_up_after_n_quick_exits() {
        let mut backoff = Backoff::new(secs(1), secs(60), secs(10), 3);
        assert_eq!(backoff.on_exit(QUICK), Decision::RetryAfter(secs(1)));
        assert_eq!(backoff.on_exit(QUICK), Decision::RetryAfter(secs(2)));
        assert_eq!(backoff.on_exit(QUICK), Decision::GiveUp);
    }

    #[test]
    fn a_long_run_resets_the_streak() {
        let mut backoff = Backoff::new(secs(1), secs(60), secs(10), 3);
        backoff.on_exit(QUICK);
        backoff.on_exit(QUICK);
        assert_eq!(backoff.on_exit(secs(10)), Decision::RetryAfter(secs(1)));
        assert_eq!(backoff.on_exit(QUICK), Decision::RetryAfter(secs(1)));
    }

    #[test]
    fn a_huge_streak_does_not_overflow() {
        let mut backoff = Backoff::new(secs(1), secs(60), secs(10), u32::MAX);
        for _ in 0..100 {
            backoff.on_exit(QUICK);
        }
        assert_eq!(backoff.on_exit(QUICK), Decision::RetryAfter(secs(60)));
    }

    #[test]
    fn supervise_stops_after_repeated_immediate_exits() {
        let clock = FakeClock::new();
        let mut backoff = Backoff::new(secs(1), secs(60), secs(10), 3);
        let (mut runs, mut slept) = (0, Vec::new());
        supervise(
            &clock,
            &mut backoff,
            || {
                runs += 1;
                clock.advance(QUICK);
                true
            },
            |delay| {
                slept.push(delay);
                clock.advance(delay);
            },
        );
        assert_eq!(runs, 3);
        assert_eq!(slept, [secs(1), secs(2)]);
    }

    #[test]
    fn supervise_stops_when_nobody_listens() {
        let clock = FakeClock::new();
        let mut backoff = Backoff::for_watchers();
        let mut runs = 0;
        supervise(
            &clock,
            &mut backoff,
            || {
                runs += 1;
                runs < 2
            },
            |_| {},
        );
        assert_eq!(runs, 2);
    }

    #[test]
    fn the_watcher_counts_after_an_event_or_three_seconds() {
        assert!(!watcher_counts_as_running(false, Duration::ZERO));
        assert!(!watcher_counts_as_running(
            false,
            Duration::from_millis(2999)
        ));
        assert!(watcher_counts_as_running(false, secs(3)));
        assert!(watcher_counts_as_running(true, Duration::ZERO));
    }
}
