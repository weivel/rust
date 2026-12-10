//! A run's stop request, the wake its event bus gives it, and the clock the program reads.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Milliseconds since the Unix epoch, as the program's clock reads; 0 for a clock set before it.
pub(super) fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// What a serving run's wait was ended by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WaitEnd {
    /// The stop was requested.
    Stopped,
    /// The time it waited for came.
    TimedOut,
    /// The event bus woke it.
    Woken,
}

#[derive(Default)]
struct StopState {
    requested: bool,
    /// Set once the run's event bus woke it, until the serving run delivers. It lives beside the stop because a serving
    /// run waits on the stop's condition alone.
    events_waiting: bool,
}

/// How a host program is asked to end a run: once requested, it stays requested. Cloning it shares it, so the one
/// who started a run and the run itself hold the same request.
#[derive(Clone, Default)]
pub struct StopRequest {
    shared: Arc<(Mutex<StopState>, Condvar)>,
}

impl std::fmt::Debug for StopRequest {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "StopRequest(requested: {})", self.is_requested())
    }
}

impl StopRequest {
    /// A request not yet made.
    pub fn new() -> StopRequest {
        StopRequest::default()
    }

    fn state(&self) -> MutexGuard<'_, StopState> {
        self.shared
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Requests the stop; a later request changes nothing.
    pub fn request(&self) {
        self.state().requested = true;
        self.shared.1.notify_all();
    }

    /// Whether the stop is requested.
    pub fn is_requested(&self) -> bool {
        self.state().requested
    }

    /// Marks events waiting and wakes whoever waits on the request, from any thread: what the run's event bus calls.
    pub(super) fn wake_for_events(&self) {
        self.state().events_waiting = true;
        self.shared.1.notify_all();
    }

    /// Forgets a wake an earlier run's bus left, as a new run's bus is made.
    pub(super) fn forget_events_waiting(&self) {
        self.state().events_waiting = false;
    }

    /// Waits until the stop is requested, the clock reads `until` or later, reading it again after every wait, or the
    /// event bus wakes the run, whose wake it then clears. A stop requested meanwhile wins, and then a time that has
    /// come, which leaves the wake set, so listeners waking the run without end never hold back a tick that is due.
    pub(super) fn wait_or_wake(&self, until: Option<i64>) -> WaitEnd {
        let has_come = |until: Option<i64>| until.is_some_and(|at| now_millis() >= at);
        let mut state = self.state();
        while !state.requested && !state.events_waiting && !has_come(until) {
            state = match until {
                Some(at) => {
                    let left = at.saturating_sub(now_millis()).max(1) as u64;
                    self.shared
                        .1
                        .wait_timeout(state, Duration::from_millis(left))
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .0
                }
                None => self
                    .shared
                    .1
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            };
        }
        if state.requested {
            return WaitEnd::Stopped;
        }
        if has_come(until) {
            return WaitEnd::TimedOut;
        }
        state.events_waiting = false;
        WaitEnd::Woken
    }
}
