//! A run's stop request, the wake its event bus gives it, and the clock the program reads.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::signals::terminate_signals;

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

/// How far a run is: at its plan, leaving its plugins, or past `stop`, with the code it ends with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum RunStage {
    #[default]
    AtItsPlan,
    Leaving,
    Stopped(u32),
}

#[derive(Default)]
struct StopState {
    requested: bool,
    /// Set once the run's event bus woke it, until the serving run delivers. It lives beside the stop because a serving
    /// run waits on the stop's condition alone.
    events_waiting: bool,
    /// How far the run is, for whoever bounds its end.
    stage: RunStage,
    /// How many terminate signals had been heard when the run reached [`RunStage::Stopped`].
    signals_until_stopped: u32,
    /// What the run waits on that may never end.
    holding: Option<String>,
}

/// How a host program is asked to end a run: once requested, it stays requested. Cloning it shares it, so the one
/// who started a run and the run itself hold the same request.
#[derive(Clone, Default)]
pub struct StopRequest {
    shared: Arc<(Mutex<StopState>, Condvar)>,
    /// Has what the run's thread waits in give up, while it waits where it hears no stop.
    gives_up: Arc<Mutex<Option<GiveUp>>>,
}

type GiveUp = Box<dyn Fn() + Send>;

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

    /// Requests the stop; a later request changes nothing. It takes a lock, so it is never called from a POSIX signal
    /// handler.
    pub fn request(&self) {
        // In this order, and the hook called under its lock: each closes a race that no steady test can show.
        self.state().requested = true;
        self.shared.1.notify_all();
        self.give_up();
    }

    fn giving_up(&self) -> MutexGuard<'_, Option<GiveUp>> {
        self.gives_up
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn give_up(&self) {
        if let Some(gives_up) = self.giving_up().as_ref() {
            gives_up();
        }
    }

    /// Runs `wait`, which hears no stop itself, the request calling `gives_up` meanwhile, at once when it was made
    /// already. No call of `gives_up` runs once this returned.
    pub(super) fn while_giving_up<Answer>(
        &self,
        gives_up: impl Fn() + Send + 'static,
        wait: impl FnOnce() -> Answer,
    ) -> Answer {
        *self.giving_up() = Some(Box::new(gives_up));
        if self.is_requested() {
            self.give_up();
        }
        let answer = wait();
        *self.giving_up() = None;
        answer
    }

    /// Whether the stop is requested.
    pub fn is_requested(&self) -> bool {
        self.state().requested
    }

    /// Tells whoever waits on the request how far its run is.
    pub(super) fn reach(&self, stage: RunStage) {
        let mut state = self.state();
        state.stage = stage;
        state.signals_until_stopped = terminate_signals();
        drop(state);
        self.shared.1.notify_all();
    }

    /// Whether a terminate signal was heard once the run had ended.
    pub(super) fn is_asked_after_the_run(&self) -> bool {
        let state = self.state();
        matches!(state.stage, RunStage::Stopped(_))
            && state.signals_until_stopped != terminate_signals()
    }

    pub(super) fn stage(&self) -> RunStage {
        self.state().stage
    }

    /// Notes `line` as what the run waits on until `wait` ended.
    pub(super) fn while_holding<Answer>(
        &self,
        line: &str,
        wait: impl FnOnce() -> Answer,
    ) -> Answer {
        self.note_holding(Some(line.to_owned()));
        let answer = wait();
        self.note_holding(None);
        answer
    }

    /// Notes what the run waits on that may never end, or nothing any more.
    pub(super) fn note_holding(&self, holding: Option<String>) {
        self.state().holding = holding;
    }

    /// What the run waits on that may never end.
    pub(super) fn holding(&self) -> Option<String> {
        self.state().holding.clone()
    }

    /// Waits at most `longest` for the request or the run's own end, answering whether either came.
    pub(super) fn wait_for_an_end(&self, longest: Duration) -> bool {
        let goes_on =
            |state: &mut StopState| !state.requested && state.stage == RunStage::AtItsPlan;
        let (state, _) = self
            .shared
            .1
            .wait_timeout_while(self.state(), longest, goes_on)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.requested || state.stage != RunStage::AtItsPlan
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// How often a request made while `stop` waits, and one made after, had the wait give up.
    fn give_ups_during_and_after(stop: &StopRequest) -> (usize, usize) {
        let given_up = Arc::new(AtomicUsize::new(0));
        let counted = given_up.clone();
        let gives_up = move || {
            counted.fetch_add(1, Ordering::SeqCst);
        };
        stop.while_giving_up(gives_up, || stop.request());
        let during = given_up.load(Ordering::SeqCst);
        stop.request();
        (during, given_up.load(Ordering::SeqCst) - during)
    }

    #[test]
    fn a_request_after_the_wait_has_nothing_give_up() {
        assert_eq!(give_ups_during_and_after(&StopRequest::new()), (1, 0));
    }

    #[test]
    fn a_wait_begun_after_the_request_gives_up_at_once() {
        let stop = StopRequest::new();
        stop.request();
        assert_eq!(give_ups_during_and_after(&stop), (2, 0));
    }
}
