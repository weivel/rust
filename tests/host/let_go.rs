//! A plugin's library once the host let go of it: a thread that ran its code ends, and another file takes its place.

use std::ffi::{c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use weivel_rust::core::{Answer, EdgeSource};
use weivel_rust::host::{ActivationState, HostOptions, HostScheduler};

use crate::support::loaded::is_loaded;
use crate::support::shared_library;
use crate::{kept_host, manifest};

/// How long the system has to unload the library once the host let go of it.
const UNLOADING: Duration = Duration::from_secs(1);

unsafe extern "C" {
    fn pthread_key_create(key: *mut c_uint, end: extern "C" fn(*mut c_void)) -> c_int;
    fn pthread_setspecific(key: c_uint, value: *const c_void) -> c_int;
}

/// What a thread does while it ends: tells that it does, then waits until it may go on.
struct Ending {
    begun: Sender<()>,
    go_on: Receiver<()>,
}

extern "C" fn wait_while_ending(ending: *mut c_void) {
    // SAFETY: the value is the box `Ending::of_this_thread` set, which the system hands over once.
    let ending = unsafe { Box::from_raw(ending.cast::<Ending>()) };
    let _ = ending.begun.send(());
    let _ = ending.go_on.recv();
}

/// A key whose end the system runs before that of every key made after it.
fn key_of_endings() -> c_uint {
    let mut key = 0;
    // SAFETY: the pointer is to a live value the call fills, and the function is this program's own.
    assert_eq!(
        unsafe { pthread_key_create(&mut key, wait_while_ending) },
        0
    );
    key
}

impl Ending {
    fn of_this_thread(self, key: c_uint) {
        // SAFETY: the key was made, and its end takes the box back.
        assert_eq!(
            unsafe { pthread_setspecific(key, Box::into_raw(Box::new(self)).cast()) },
            0
        );
    }
}

/// A copy of the test plugins' library, which no other test loads.
fn own_copy_of_the_plugins(name: &str) -> PathBuf {
    let copy = std::env::temp_dir().join(format!("weivel-rust-{name}-{}.so", std::process::id()));
    std::fs::copy(shared_library("weivel_test_plugins"), &copy).expect("the library is copied");
    copy
}

fn run_a_plugin_of(library: &Path) {
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let entry = host
        .load_entry(library, Some("thread_naming_entry"))
        .expect("the plugin loads");
    let plugin = host.register(manifest("naming", &[], &[]), entry).unwrap();
    let activation = host.activate(&[plugin], EdgeSource::SERVICES).unwrap();
    assert_eq!(activation.outcomes[0].wait().state, ActivationState::Active);
    host.destroy().wait();
}

fn await_the_unloading_of(library: &Path) {
    let since = Instant::now();
    while is_loaded(library) && since.elapsed() < UNLOADING {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// @implNote Rust's standard library in the plugin has the system run a function of the plugin's as the thread ends,
/// after the thread's thread-locals, which kept the library loaded, are gone.
#[test]
fn a_thread_that_ran_a_plugins_code_ends_after_the_host_let_go_of_its_library() {
    let key = key_of_endings();
    let library = own_copy_of_the_plugins("thread-end");
    let (begun, beginning) = channel();
    let (go_on, may_go_on) = channel();
    let ran = library.clone();
    let thread = std::thread::spawn(move || {
        run_a_plugin_of(&ran);
        Ending {
            begun,
            go_on: may_go_on,
        }
        .of_this_thread(key);
    });
    beginning.recv().expect("the thread ends");
    await_the_unloading_of(&library);
    go_on.send(()).expect("the thread waits");
    thread.join().expect("the thread ended");
    let _ = std::fs::remove_file(&library);
}

#[test]
fn a_library_put_in_the_place_of_a_plugins_is_the_one_loaded_next() {
    let library = own_copy_of_the_plugins("replaced");
    run_a_plugin_of(&library);
    let replacing = library.with_extension("new");
    std::fs::copy(shared_library("weivel_standard_echo"), &replacing).expect("it is copied");
    std::fs::rename(&replacing, &library).expect("it takes the place");
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let loaded = host.load_entry(&library, Some("thread_naming_entry"));
    assert!(matches!(loaded, Err(Answer::Mistake(why)) if why.contains("exports no entry symbol")));
    host.destroy().wait();
    let _ = std::fs::remove_file(&library);
}
