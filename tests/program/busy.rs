//! A stop while the plan's imports connect to an endpoint whose listener is alive and takes no connection.

use std::ffi::{CString, c_char, c_void};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use weivel_rust::context::{HostLog, LogRecord};
use weivel_rust::core::LogLevel;
use weivel_rust::program::{RunHostOptions, StopRequest, start_host};

use crate::child::Program;
use crate::endpoint::Endpoint;
use crate::{POINTING_TESTS, record, run_directory, support, write};

/// Far less than the five seconds a connect waits for a busy endpoint, and more than a loaded machine needs to end.
const AT_ONCE: Duration = Duration::from_secs(2);
/// How long a connection nobody takes is waited for before the listener is called full.
const FILLING: Duration = Duration::from_millis(200);

type Listen = unsafe extern "C" fn(*const c_char, *mut *mut c_void, *mut c_void) -> u32;
type Close = unsafe extern "C" fn(*mut c_void);

#[cfg(windows)]
type Client = std::fs::File;
#[cfg(unix)]
type Client = std::os::unix::net::UnixStream;

fn connects(endpoint: &str) -> std::io::Result<Client> {
    #[cfg(windows)]
    return std::fs::File::options()
        .read(true)
        .write(true)
        .open(endpoint);
    #[cfg(unix)]
    return Client::connect(endpoint);
}

/// A listener of the standard that accepts nothing, and the connections that fill it.
struct BusyListener {
    listener: *mut c_void,
    _clients: Vec<Client>,
}

impl BusyListener {
    fn at(endpoint: &str) -> BusyListener {
        let named = CString::new(endpoint).expect("the endpoint holds no NUL");
        let mut listener = std::ptr::null_mut();
        // SAFETY: `wire_endpoint.h` declares the function as one of this type; no refusal is asked for.
        let outcome = unsafe {
            let listen = std::mem::transmute::<*mut c_void, Listen>(support::standard_function(
                c"weivel_standard_wire_listen",
            ));
            listen(named.as_ptr(), &mut listener, std::ptr::null_mut())
        };
        assert_eq!(outcome, 0, "the endpoint is listened at");
        let clients = std::iter::from_fn(|| connects_in_time(endpoint)).collect();
        BusyListener {
            listener,
            _clients: clients,
        }
    }
}

impl Drop for BusyListener {
    fn drop(&mut self) {
        // SAFETY: as above, and the listener's one reference is given back once.
        unsafe {
            let close = std::mem::transmute::<*mut c_void, Close>(support::standard_function(
                c"weivel_standard_wire_listener_close",
            ));
            close(self.listener);
        }
    }
}

/// One more connection to `endpoint`, or `None` once it is full: a system refuses the next or leaves it waiting, on a
/// thread that ends with the listener.
fn connects_in_time(endpoint: &str) -> Option<Client> {
    let (tell, told) = mpsc::channel();
    let endpoint = endpoint.to_owned();
    std::thread::spawn(move || {
        let _ = tell.send(connects(&endpoint));
    });
    told.recv_timeout(FILLING).ok()?.ok()
}

#[derive(Default)]
struct Lines(Mutex<Vec<(LogLevel, String)>>);

impl HostLog for Lines {
    fn write(&self, record: &LogRecord) {
        self.0
            .lock()
            .unwrap()
            .push((record.level, record.text.clone()));
    }
}

const SECRET: &str = "a-secret-of-at-least-thirty-two-bytes";

fn requests_while_the_run_connects(stop: StopRequest) {
    std::thread::sleep(Duration::from_millis(500));
    stop.request();
}

#[test]
fn a_stop_while_the_imports_connect_ends_the_run_at_once() {
    let busy = Endpoint::make("busy");
    ends_at_once_when_asked(requests_while_the_run_connects, &[&busy, &busy], &busy);
}

/// The plan is carried out up to `started` all the same, as `host.h` says, and connects to nothing.
#[test]
fn a_stop_before_the_run_leaves_no_import_waiting() {
    let busy = Endpoint::make("busy-before");
    ends_at_once_when_asked(|stop| stop.request(), &[&busy, &busy], &busy);
}

#[test]
fn a_stop_gives_up_the_import_after_a_reachable_one() {
    let reachable = Endpoint::make("reachable");
    let mut exporter = Program::start(
        "busy-exporter",
        &format!(
            r#"{{"mode": "serve", "plugins": [], "exports": [{{"capabilities": ["stub-host.relay"],
                "endpoint": "{}", "secret": "{SECRET}"}}]}}"#,
            reachable.in_json()
        ),
    );
    exporter.await_that("the exporter ticked", |exporter| {
        record(&exporter.directory).contains(&"tick 1 first".to_owned())
    });
    let busy = Endpoint::make("busy-after");
    ends_at_once_when_asked(requests_while_the_run_connects, &[&reachable, &busy], &busy);
}

fn plan_of(imports: &[&Endpoint]) -> String {
    let imports: Vec<String> = imports
        .iter()
        .map(|endpoint| {
            let endpoint = endpoint.in_json();
            format!(r#"{{"endpoint": "{endpoint}", "secret": "{SECRET}"}}"#)
        })
        .collect();
    let imports = imports.join(", ");
    format!(r#"{{"mode": "serve", "exit": 6, "plugins": [], "imports": [{imports}]}}"#)
}

/// Runs a plan of `imports`, those from `busy` never taken, stopped by `asks` on a thread of its own and once more after
/// its end.
fn ends_at_once_when_asked(
    asks: impl FnOnce(StopRequest) + Send + 'static,
    imports: &[&Endpoint],
    busy: &Endpoint,
) {
    let _alone = POINTING_TESTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _busy = BusyListener::at(&busy.name);
    let directory = run_directory("busy");
    write(&directory.join("stub-host.json"), &plan_of(imports));
    let mut options = RunHostOptions::new(
        support::stub_host_library(),
        support::shared_library("weivel_core"),
        support::shared_library("weivel_standard"),
    );
    let lines = Arc::new(Lines::default());
    options.arguments = vec![directory.to_string_lossy().into_owned()];
    options.log = Some(lines.clone());
    let stop = options.stop.clone();
    let stop_after_the_end = stop.clone();
    let asking = std::thread::spawn(move || {
        asks(stop);
        Instant::now()
    });
    let code = start_host(options).ended().wait();
    let ended = Instant::now();
    stop_after_the_end.request();
    let asked = asking.join().expect("the stop is requested");
    let took = ended.saturating_duration_since(asked);
    assert!(took < AT_ONCE, "the run ended {took:?} after the stop");
    assert_eq!(code, 6);
    assert_eq!(record(&directory), ["start", "started 0", "stop"]);
    let given_up: Vec<(LogLevel, String)> = imports
        .iter()
        .filter(|import| import.name == busy.name)
        .map(|import| {
            let line = format!(
                "The import from {} was given up, since the run ends",
                import.name
            );
            (LogLevel::INFO, line)
        })
        .collect();
    assert_eq!(*lines.0.lock().unwrap(), given_up);
    let _ = std::fs::remove_dir_all(&directory);
}
