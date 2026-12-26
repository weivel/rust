//! The bounded end of the command line's process: a thread of its own turns a terminate signal into the stop request,
//! then ends the process once its run took too long to leave, wherever a plugin holds the program's threads. The
//! process is ended through functions declared by hand, since `std::process::exit` runs the exit handlers of libraries,
//! which may be what hangs.

use std::io::Write;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use super::command_line::process_exit_code;
use super::options::FAILED_RUN_EXIT;
use super::signals::{listen, terminate_asked};
use super::stop::{RunStage, StopRequest};

const POLL: Duration = Duration::from_millis(20);

/// What saying why the process ends, and writing out its streams, may take before it ends without.
const LAST_WORDS: Duration = Duration::from_secs(1);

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
        if terminate_asked() {
            stop.request();
        }
    }
}

/// What has not ended.
fn what_holds(stop: &StopRequest) -> String {
    match (stop.stage(), stop.leaving()) {
        (RunStage::Stopped(_), _) => {
            "the run ended, but something a plugin or a library left holds the process".to_owned()
        }
        (_, Some(manifest)) => format!("{manifest} has not left"),
        (RunStage::Leaving, None) => "its plugins left, but the run did not end".to_owned(),
        (RunStage::AtItsPlan, None) => "the run is still at its plan".to_owned(),
    }
}

/// How far the telling of why the process ends is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Telling {
    NotDue,
    Due,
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

    fn await_due(&self) {
        let _due = self
            .changed
            .wait_while(self.telling(), |telling| *telling == Telling::NotDue)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }

    /// Has them told, waiting for that no longer than [`LAST_WORDS`].
    fn have_them_told(&self) {
        self.reach(Telling::Due);
        let _told = self
            .changed
            .wait_timeout_while(self.telling(), LAST_WORDS, |telling| {
                *telling != Telling::Told
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
}

/// Says what has not ended and writes out every stream once that is due, on a thread of its own, since a pipe nobody
/// reads or a stream a plugin holds would never let it go on.
fn tell(stop: &StopRequest, bound: Duration, last_words: &LastWords) {
    last_words.await_due();
    eprintln!(
        "weivel-host: the run did not end within {} milliseconds, so its process is ended: {}",
        bound.as_millis(),
        what_holds(stop)
    );
    let _ = std::io::stdout().flush();
    c_streams::write_out();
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
/// streams still hold, and exits with the run's code once it is known, with [`FAILED_RUN_EXIT`] before. Answers `false`
/// when no thread could be started.
pub(super) fn bound_the_end(stop: StopRequest, bound: Duration) -> bool {
    if !listen() {
        eprintln!(
            "weivel-host: the terminate signals could not be hooked, so only the run itself ends it"
        );
    }
    let Some(last_words) = start_the_teller(&stop, bound) else {
        return false;
    };
    std::thread::Builder::new()
        .name("weivel-host-ending".to_owned())
        .spawn(move || {
            await_the_end_of_the_plan(&stop);
            let since = platform::awake();
            while let Some(left) = bound
                .checked_sub(platform::awake().saturating_sub(since))
                .filter(|left| !left.is_zero())
            {
                std::thread::sleep(left);
            }
            let exit = match stop.stage() {
                RunStage::Stopped(exit) => exit,
                _ => FAILED_RUN_EXIT,
            };
            last_words.have_them_told();
            platform::end_process(process_exit_code(exit));
        })
        .is_ok()
}
