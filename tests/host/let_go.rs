//! A plugin's library once the host let go of it: a thread that ran its code ends, and another file takes its place.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use weivel_rust::core::{Answer, EdgeSource};
use weivel_rust::host::{ActivationState, Entry, HostOptions, HostScheduler};

use crate::opening::{self, How};
use crate::support::loaded::{is_loaded, load_for_good};
use crate::support::shared_library;
use crate::{kept_host, manifest};

/// How long the system has to unload the library once the host let go of it.
const UNLOADING: Duration = Duration::from_secs(1);
const NO_LIBRARY: &str = "names no library this process can load";
const NO_SYMBOL: &str = "exports no entry symbol";

/// A folder of its own for one library, removed with it.
struct Place {
    directory: PathBuf,
}

impl Place {
    fn new(name: &str) -> Place {
        let directory =
            std::env::temp_dir().join(format!("weivel-rust-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("the folder is made");
        Place { directory }
    }

    fn library(&self) -> PathBuf {
        self.directory.join("plugin.so")
    }

    fn library_by_a_dotted_path(&self) -> PathBuf {
        self.directory.join("./plugin.so")
    }

    /// Puts a copy of the library `name` in the place of the one here, whose file stays what it was.
    fn put(&self, name: &str) {
        let replacing = self.directory.join("replacing");
        std::fs::copy(shared_library(name), &replacing).expect("the library is copied");
        std::fs::rename(&replacing, self.library()).expect("it takes the place");
    }

    fn put_the_plugins(&self) {
        self.put("weivel_test_plugins");
    }

    fn put_one_without_a_plugin(&self) {
        self.put("weivel_standard_echo");
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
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

fn load(library: &Path, symbol: &str) -> Result<Arc<dyn Entry>, Answer> {
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let loaded = host.load_entry(library, Some(symbol));
    host.destroy().wait();
    loaded
}

fn expect_a_refusal(library: &Path, symbol: &str, reason: &str) {
    match load(library, symbol) {
        Err(Answer::Mistake(why)) => assert!(why.contains(reason), "{why}"),
        Err(other) => panic!("{} answered {other:?}", library.display()),
        Ok(_) => panic!("{} was loaded", library.display()),
    }
}

fn await_the_unloading_of(library: &Path) {
    let since = Instant::now();
    while is_loaded(library) && since.elapsed() < UNLOADING {
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_library_put_in_the_place_of_a_plugins_is_the_one_loaded_next() {
    let place = Place::new("replaced");
    place.put_the_plugins();
    run_a_plugin_of(&place.library());
    place.put_one_without_a_plugin();
    expect_a_refusal(&place.library(), "thread_naming_entry", NO_SYMBOL);
    place.put_the_plugins();
    run_a_plugin_of(&place.library());
}

#[test]
fn a_replaced_library_is_found_however_its_path_is_written() {
    let place = Place::new("dotted");
    let (plain, dotted) = (place.library(), place.library_by_a_dotted_path());
    for (first, next) in [(&dotted, &dotted), (&dotted, &plain), (&plain, &dotted)] {
        place.put_the_plugins();
        run_a_plugin_of(first);
        place.put_one_without_a_plugin();
        expect_a_refusal(next, "thread_naming_entry", NO_SYMBOL);
    }
}

#[test]
fn a_library_loaded_by_another_part_of_the_process_does_not_hide_the_one_put_in_its_place() {
    let place = Place::new("held");
    for held in [place.library(), place.library_by_a_dotted_path()] {
        place.put_the_plugins();
        load_for_good(&held);
        place.put_one_without_a_plugin();
        expect_a_refusal(&place.library(), "thread_naming_entry", NO_SYMBOL);
    }
}

#[test]
fn a_removed_library_is_not_loaded_again() {
    let place = Place::new("removed");
    place.put_the_plugins();
    run_a_plugin_of(&place.library());
    assert!(is_loaded(&place.library()));
    std::fs::remove_file(place.library()).expect("the library is removed");
    expect_a_refusal(&place.library(), "thread_naming_entry", NO_LIBRARY);
}

#[test]
fn a_library_without_the_entry_symbol_is_unloaded() {
    let place = Place::new("symbolless");
    place.put_one_without_a_plugin();
    expect_a_refusal(&place.library(), "thread_naming_entry", NO_SYMBOL);
    assert!(!is_loaded(&place.library()));
}

#[test]
fn a_library_whose_entry_symbol_answered_no_table_stays_loaded() {
    let place = Place::new("tableless");
    place.put_the_plugins();
    expect_a_refusal(
        &place.library(),
        "tableless_entry",
        "answered no entry table",
    );
    assert!(is_loaded(&place.library()));
}

#[test]
fn a_library_put_in_place_as_another_is_opened_is_not_known_by_the_others_name() {
    let place = Rc::new(Place::new("overtaken"));
    let aside = place.directory.join("aside");
    place.put_one_without_a_plugin();
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let (replaced, old) = (place.clone(), aside.clone());
    let mut is_replaced = false;
    let replace_once = move |_| {
        if !std::mem::replace(&mut is_replaced, true) {
            std::fs::rename(replaced.library(), &old).expect("the library is put aside");
            replaced.put_the_plugins();
        }
        None
    };
    let loaded = opening::with(replace_once, || {
        host.load_entry(&place.library(), Some("thread_naming_entry"))
    });
    assert!(loaded.is_ok());
    std::fs::rename(&aside, place.library()).expect("the library is put back");
    expect_a_refusal(&place.library(), "thread_naming_entry", NO_SYMBOL);
    drop(loaded);
    host.destroy().wait();
}

/// @implNote where the loader knows a library by its file alone, the second opening answers the file there by then.
#[test]
fn a_library_replaced_before_it_is_kept_is_opened_anew() {
    let place = Place::new("replaced-between");
    place.put_the_plugins();
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let mut has_answered_another = false;
    let answer_another_once = move |how: How| {
        let is_first = how.is_to_keep() && !std::mem::replace(&mut has_answered_another, true);
        is_first.then(|| shared_library("weivel_standard_echo"))
    };
    let loaded = opening::with(answer_another_once, || {
        host.load_entry(&place.library(), Some("thread_naming_entry"))
    });
    assert!(loaded.is_ok());
    drop(loaded);
    host.destroy().wait();
    await_the_unloading_of(&place.library());
    assert!(is_loaded(&place.library()));
}

#[test]
fn a_library_replaced_at_every_try_is_refused() {
    let place = Place::new("always-replaced");
    place.put_the_plugins();
    let (host, _) = kept_host(HostScheduler::NoClock, HostOptions::default());
    let answer_another = |how: How| {
        how.is_to_keep()
            .then(|| shared_library("weivel_standard_echo"))
    };
    let loaded = opening::with(answer_another, || {
        host.load_entry(&place.library(), Some("thread_naming_entry"))
    });
    assert!(matches!(loaded, Err(Answer::Mistake(why)) if why.contains(NO_LIBRARY)));
    host.destroy().wait();
}

#[test]
fn a_path_too_long_to_name_its_file_by_is_refused_as_that() {
    const LONGEST_PATH: usize = if cfg!(target_os = "macos") {
        1024
    } else {
        4096
    };
    let place = Place::new("long");
    place.put_the_plugins();
    let mut directory = place.directory.clone();
    while directory.as_os_str().len() + 130 < LONGEST_PATH {
        directory.push("d".repeat(99));
    }
    std::fs::create_dir_all(&directory).expect("the folders are made");
    let library = directory.join("plugin.so");
    std::fs::rename(place.library(), &library).expect("the library is moved");
    expect_a_refusal(&library, "thread_naming_entry", "is too long a path");
}

/// @implNote the loader of macOS looks for a bare name in the working directory too.
#[cfg(target_os = "linux")]
#[test]
fn a_bare_name_is_looked_for_where_the_system_looks_alone() {
    let place = Place::new("bare");
    let bare = Path::new("plugin.so");
    std::env::set_current_dir(&place.directory).expect("the folder is entered");
    for _ in 0..2 {
        place.put_the_plugins();
        expect_a_refusal(bare, "thread_naming_entry", NO_LIBRARY);
    }
    std::env::set_current_dir(crate::support::repository_root()).expect("the folder is left");
}

#[cfg(target_os = "linux")]
mod thread_end {
    use std::ffi::{c_int, c_uint, c_void};
    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::*;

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

    /// @implNote Rust's standard library in the plugin has the system run a function of the plugin's as the thread
    /// ends, after the thread's thread-locals, which kept the library loaded, are gone.
    #[test]
    fn a_thread_that_ran_a_plugins_code_ends_after_the_host_let_go_of_its_library() {
        let key = key_of_endings();
        let place = Place::new("thread-end");
        place.put_the_plugins();
        let library = place.library();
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
    }
}
