//! The bounded end of the command line's process: a thread of its own turns a terminate signal into the stop request,
//! then ends the process once its run took too long to leave, wherever a plugin holds the program's threads. It is ended
//! the same way once its run ended and what its plugins left had its time. That goes through functions
//! declared by hand, since `std::process::exit` runs the exit handlers of libraries, which may be what hangs.

use std::io::Write;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use super::command_line::process_exit_code;
use super::options::FAILED_RUN_EXIT;
use super::signals::{listen, terminate_signals};
use super::stop::{RunStage, StopRequest};
use crate::host::{await_the_retired, is_held_by_a_plugins_library, what_plugins_left};

const POLL: Duration = Duration::from_millis(20);

/// What saying why the process ends, and writing out its streams, may take before it ends without.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// What plugins left behind has once the run ended: a thread, a drop, a library that unloads, a call into the host.
const LEFT_BEHIND: Duration = Duration::from_secs(2);

#[cfg(unix)]
mod platform {
    use std::ffi::c_int;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    unsafe extern "C" {
        fn _exit(code: c_int) -> !;
    }

    /// How long the machine was awake since the first call, as `Instant` counts on POSIX systems.
    pub(super) fn awake() -> Duration {
        static SINCE: OnceLock<Instant> = OnceLock::new();
        SINCE.get_or_init(Instant::now).elapsed()
    }

    /// Ends this process where it stands: no handler runs.
    pub(super) fn end_process(code: u8) -> ! {
        // SAFETY: the call takes a number and never returns.
        unsafe { _exit(code.into()) }
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::time::Duration;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryUnbiasedInterruptTime(hundreds_of_nanoseconds: *mut u64) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
    }

    /// How long the machine was awake since it started: `Instant` counts its sleep too on Windows.
    pub(super) fn awake() -> Duration {
        let mut hundreds_of_nanoseconds = 0;
        // SAFETY: the pointer is to a live value the call fills.
        unsafe { QueryUnbiasedInterruptTime(&mut hundreds_of_nanoseconds) };
        Duration::from_micros(hundreds_of_nanoseconds / 10)
    }

    /// Ends this process where it stands: no handler runs, and no lock of a library whose own end hangs is waited for,
    /// as `ExitProcess` would.
    pub(super) fn end_process(code: u8) -> ! {
        // SAFETY: the handle is this process's own, which is always valid.
        unsafe { TerminateProcess(GetCurrentProcess(), code.into()) };
        loop {
            std::thread::park();
        }
    }
}

mod c_streams {
    use std::ffi::{c_int, c_void};

    unsafe extern "C" {
        fn fflush(stream: *mut c_void) -> c_int;
    }

    /// Writes out every stream of the C library, which a library of the run may have written to.
    pub(super) fn write_out() {
        // SAFETY: a null stream names every open one.
        unsafe { fflush(std::ptr::null_mut()) };
    }
}

fn await_the_end_of_the_plan(stop: &StopRequest) {
    while !stop.wait_for_an_end(POLL) {
        if terminate_signals() > 0 {
            stop.request();
        }
    }
}

/// Waits until `bound` passed, a terminate signal came once the run had ended, or a plugin's library that never unloads
/// kept the ended run from unloading its own.
fn await_a_cause(stop: &StopRequest, bound: Duration) -> Cause {
    let since = platform::awake();
    let mut ended_at = None;
    while platform::awake().saturating_sub(since) < bound {
        if stop.is_asked_after_the_run() {
            return Cause::AskedAfterTheRun;
        }
        if matches!(stop.stage(), RunStage::Stopped(_)) {
            let ended_at = *ended_at.get_or_insert_with(platform::awake);
            if platform::awake().saturating_sub(ended_at) >= LEFT_BEHIND
                && is_held_by_a_plugins_library(LEFT_BEHIND)
            {
                return Cause::LeftBehind;
            }
        }
        std::thread::sleep(POLL);
    }
    Cause::TheBound
}

/// What has not ended.
fn what_holds(stop: &StopRequest) -> String {
    match (stop.stage(), stop.holding()) {
        (RunStage::Stopped(_), _) => what_plugins_left().unwrap_or_else(|| {
            "the run ended, but something a plugin or a library left holds the process".to_owned()
        }),
        (_, Some(holding)) => holding,
        (RunStage::Leaving, None) => "the run left its plan, but did not end".to_owned(),
        (RunStage::AtItsPlan, None) => "the run is still at its plan".to_owned(),
    }
}

/// Why the process is ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cause {
    TheBound,
    /// A terminate signal that came once the run had ended.
    AskedAfterTheRun,
    /// What plugins left behind took longer than [`LEFT_BEHIND`].
    LeftBehind,
}

/// How far the telling of why the process ends is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Telling {
    NotDue,
    Due(Cause),
    Told,
}

/// The telling, shared by the thread that tells and the one that ends the process: a condition rather than a channel,
/// whose first use registers a thread's exit handler, which on glibc waits for the lock an unloading library holds.
struct LastWords {
    telling: Mutex<Telling>,
    changed: Condvar,
}

impl LastWords {
    fn telling(&self) -> MutexGuard<'_, Telling> {
        self.telling
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn reach(&self, telling: Telling) {
        *self.telling() = telling;
        self.changed.notify_all();
    }

    /// Only the first cause is told.
    fn begin(&self, cause: Cause) {
        let mut telling = self.telling();
        if *telling == Telling::NotDue {
            *telling = Telling::Due(cause);
            self.changed.notify_all();
        }
    }

    fn await_due(&self) -> Cause {
        let mut telling = self.telling();
        loop {
            if let Telling::Due(cause) = *telling {
                return cause;
            }
            telling = self
                .changed
                .wait(telling)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }

    /// Has them told, waiting for that no longer than [`LAST_WORDS`].
    fn have_them_told(&self, cause: Cause) {
        self.begin(cause);
        let _told = self
            .changed
            .wait_timeout_while(self.telling(), LAST_WORDS, |telling| {
                *telling != Telling::Told
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
}

fn write_out_every_stream() {
    let _ = std::io::stdout().flush();
    c_streams::write_out();
}

/// Says what has not ended and writes out every stream once that is due, on a thread of its own, since a pipe nobody
/// reads or a stream a plugin holds would never let it go on.
fn tell(stop: &StopRequest, bound: Duration, last_words: &LastWords) {
    let why = match last_words.await_due() {
        Cause::TheBound => format!(
            "the run did not end within {} milliseconds",
            bound.as_millis()
        ),
        Cause::AskedAfterTheRun => "asked to end after its run".to_owned(),
        Cause::LeftBehind => format!(
            "the run ended, but not within {} milliseconds what a plugin left",
            LEFT_BEHIND.as_millis()
        ),
    };
    eprintln!(
        "weivel-host: {why}, so its process is ended: {}",
        what_holds(stop)
    );
    write_out_every_stream();
    last_words.reach(Telling::Told);
}

/// The thread that tells is started before the run, as on Windows one that starts while a library's own end hangs waits
/// for that end; `None` when it could not be started.
fn start_the_teller(stop: &StopRequest, bound: Duration) -> Option<Arc<LastWords>> {
    let last_words = Arc::new(LastWords {
        telling: Mutex::new(Telling::NotDue),
        changed: Condvar::new(),
    });
    let stop = stop.clone();
    let telling = last_words.clone();
    std::thread::Builder::new()
        .name("weivel-host-last-words".to_owned())
        .spawn(move || tell(&stop, bound, &telling))
        .ok()?;
    Some(last_words)
}

/// Hooks the platform's terminate signals as `stop`'s request, then ends this process once `bound` passed since the stop
/// was requested or the run began to leave: it says on standard error what has not ended, writes out what the process's
/// streams still hold, and exits with the run's code once it is known, with [`FAILED_RUN_EXIT`] before. A
/// terminate signal that comes once the run has ended does the same at once. Answers `None` when no thread could be
/// started.
pub(super) fn bound_the_end(stop: StopRequest, bound: Duration) -> Option<BoundedEnd> {
    if !listen() {
        eprintln!(
            "weivel-host: the terminate signals could not be hooked, so only the run itself ends it"
        );
    }
    let last_words = start_the_teller(&stop, bound)?;
    let bounded = BoundedEnd {
        last_words: last_words.clone(),
    };
    std::thread::Builder::new()
        .name("weivel-host-ending".to_owned())
        .spawn(move || {
            await_the_end_of_the_plan(&stop);
            last_words.have_them_told(await_a_cause(&stop, bound));
            let exit = match stop.stage() {
                RunStage::Stopped(exit) => exit,
                _ => FAILED_RUN_EXIT,
            };
            platform::end_process(process_exit_code(exit));
        })
        .ok()?;
    Some(bounded)
}

/// Ends this process with `exit`'s code where it stands, once every stream is written out.
pub(super) fn end_now(exit: u32) -> ! {
    write_out_every_stream();
    platform::end_process(process_exit_code(exit))
}

/// The end of a process whose time [`bound_the_end`] counts.
pub(super) struct BoundedEnd {
    last_words: Arc<LastWords>,
}

impl BoundedEnd {
    /// Ends this process with `exit`'s code once nothing is left of the run's plugins, or once that took longer than
    /// [`LEFT_BEHIND`], which it then says.
    pub(super) fn end_after_what_plugins_left(self, exit: u32) -> ! {
        if await_the_retired(LEFT_BEHIND) {
            end_now(exit);
        }
        self.last_words.have_them_told(Cause::LeftBehind);
        platform::end_process(process_exit_code(exit))
    }
}
