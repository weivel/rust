//! The end of the `weivel-host` process, whatever a plugin of it does: run as a child with a bound of its own, asked to
//! end by its platform's terminate signal or by its host library, with the test plugins' default entry.

use std::path::PathBuf;
use std::process::{Child, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use weivel_rust::program::FAILED_RUN_EXIT;

use crate::terminate::{Turn, terminate};
use crate::{json_text, record, run_directory, support, weivel_host_without_a_library, write};

const BOUND: Duration = Duration::from_millis(1500);
/// Longer than a run that ends by itself takes, on a machine under load too.
const LONGER_BOUND: Duration = Duration::from_secs(30);
/// What a machine under load may add to a run's start or end.
const ALLOWANCE: Duration = Duration::from_secs(15);
/// How long before the process ends a run's `stop` has to be called for its answer to be known by then.
const WELL_BEFORE: Duration = Duration::from_millis(200);
/// How often a run may miss the second it is to stop in, as when a machine under load wakes its plugin too late.
const MOST_TRIES: u32 = 8;
const RUN_EXIT: i32 = 7;
/// What the program gives what a plugin left behind once the run ended.
const GRACE: Duration = Duration::from_secs(2);

/// A run as a child, killed when a test fails before it ended.
struct Leaving {
    child: Child,
    directory: PathBuf,
    bound: Duration,
    since: Instant,
}

impl Drop for Leaving {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Leaving {
    /// Starts the run `name` with `bound`, its one plugin leaving as `leaves` says, in the mode `mode` with what a plan
    /// of that mode needs.
    fn start(name: &str, leaves: &str, mode: &str, bound: Duration) -> Leaving {
        let plan = format!(
            r#"{mode}, "plugins": [{{"name": "alpha", "directory": "alpha", "manifest": "alpha/manifest.json",
                "entry": "{}"}}]"#,
            json_text(&support::shared_library("weivel_test_plugins"))
        );
        Leaving::start_a_plan(name, leaves, &plan, bound)
    }

    /// Starts the run `name` of the `plan`, the test plugins' library told that it `leaves` so.
    fn start_a_plan(name: &str, leaves: &str, plan: &str, bound: Duration) -> Leaving {
        Leaving::start_a_plan_of(PLAIN, name, leaves, plan, bound)
    }

    /// Starts the run as [`Leaving::start_a_plan`] does, its plugin's manifest `manifest`.
    fn start_a_plan_of(
        manifest: &str,
        name: &str,
        leaves: &str,
        plan: &str,
        bound: Duration,
    ) -> Leaving {
        let directory = run_directory(name);
        write(&directory.join("alpha/manifest.json"), manifest);
        write(
            &directory.join("stub-host.json"),
            &format!(r#"{{"exit": {RUN_EXIT}, {plan}}}"#),
        );
        let written_to =
            |name: &str| std::fs::File::create(directory.join(name)).expect("the file is made");
        let mut command = weivel_host_without_a_library();
        let child = command
            .args(["--end-within", &bound.as_millis().to_string()])
            .arg(support::stub_host_library())
            .arg(&directory)
            .env("WEIVEL_TEST_PLUGIN_LEAVES", leaves)
            .stdout(written_to("output.txt"))
            .stderr(if ["late", "writing"].contains(&leaves) {
                Stdio::piped()
            } else {
                written_to("error.txt").into()
            })
            .spawn()
            .expect("weivel-host starts");
        Leaving {
            child,
            directory,
            bound,
            since: Instant::now(),
        }
    }

    /// Asks a serving run to end once it ticked.
    fn ask(self) -> Leaving {
        self.ask_once_written("record.txt", "tick 1 first")
    }

    /// Waits until the run wrote `line` into its file `name`.
    fn await_written(&self, name: &str, line: &str) {
        let file = self.directory.join(name);
        let since = Instant::now();
        while !std::fs::read_to_string(&file).is_ok_and(|text| text.lines().any(|at| at == line)) {
            assert!(
                since.elapsed() < ALLOWANCE,
                "the run never wrote {line}: {}",
                self.said()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Asks the run to end once it wrote `line` into its file `name`.
    fn ask_once_written(mut self, name: &str, line: &str) -> Leaving {
        self.await_written(name, line);
        self.since = Instant::now();
        terminate(&self.child);
        self
    }

    fn said(&self) -> String {
        std::fs::read_to_string(self.directory.join("error.txt")).unwrap_or_default()
    }

    /// Waits until `stop` was called or the child ended, and answers how long after the request that was.
    fn await_stop_or_end(&mut self) -> Duration {
        while !self.has_stopped()
            && matches!(self.child.try_wait(), Ok(None))
            && self.since.elapsed() < self.bound + ALLOWANCE
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.since.elapsed()
    }

    fn has_stopped(&self) -> bool {
        record(&self.directory).iter().any(|line| line == "stop")
    }

    /// How the child ended, how long that took and what it said.
    fn end(&mut self) -> (Option<ExitStatus>, Duration, String) {
        let mut ended = None;
        while ended.is_none() && self.since.elapsed() < self.bound + ALLOWANCE {
            ended = self.child.try_wait().expect("the child is waited for");
            std::thread::sleep(Duration::from_millis(5));
        }
        (ended, self.since.elapsed(), self.said())
    }

    /// The child ends with `code` at its bound, saying `held`.
    fn expect_the_end_at_the_bound(&mut self, code: i32, held: &str) {
        let (ended, after, said) = self.end();
        assert_eq!(
            ended.and_then(|ended| ended.code()),
            Some(code),
            "after {after:?}, {said:?}"
        );
        assert!(after >= self.bound, "it ended after {after:?}");
        let ended_for = format!(
            "weivel-host: the run did not end within {} milliseconds, so its process is ended: ",
            self.bound.as_millis()
        );
        assert!(said.contains(&ended_for) && said.contains(held), "{said:?}");
    }

    /// The child ends with its run's code once what its plugin left had its time, far before its bound.
    fn expect_the_end_of_what_was_left(&mut self) -> String {
        let (ended, after, said) = self.end();
        assert_eq!(
            ended.and_then(|ended| ended.code()),
            Some(RUN_EXIT),
            "after {after:?}, {said:?}"
        );
        assert!(self.has_stopped());
        assert!(after >= GRACE, "it ended after {after:?}");
        assert!(after < self.bound, "it ended after {after:?}");
        said
    }

    /// As [`Leaving::expect_the_end_of_what_was_left`], and it says that `held` was.
    fn expect_a_warning_of_what_was_left(&mut self, held: &str) {
        let said = self.expect_the_end_of_what_was_left();
        let warned = format!(
            "weivel-host: the run ended, but not within 2000 milliseconds what a plugin left, so its process is ended: \
             {held}"
        );
        assert!(said.contains(&warned), "{said:?}");
    }

    /// The child ends with its run's code before its bound, with nothing left that has to be waited for.
    fn expect_the_runs_own_end(&mut self) {
        let (ended, after, said) = self.end();
        assert_eq!(
            ended.and_then(|ended| ended.code()),
            Some(RUN_EXIT),
            "after {after:?}, {said:?}"
        );
        assert!(!said.contains("so its process is ended"), "{said:?}");
    }
}

const PLAIN: &str = r#"{"contracts": {"weivel.rust": 1}, "importName": "alpha", "language": "rust", "entry": "entry",
    "services": {}}"#;
const PROVIDES_THE_RELAY: &str = r#"{"contracts": {"weivel.rust": 1, "stub-host.relay": 1}, "importName": "alpha",
    "language": "rust", "entry": "entry", "services": {}, "capabilities": {"provides": ["stub-host.relay"]}}"#;
const REACHES_THE_RELAY: &str = r#"{"contracts": {"weivel.rust": 1, "stub-host.relay": 1}, "importName": "beta",
    "language": "rust", "entry": "entry", "services": {}, "capabilities": {"consumes": ["stub-host.relay"]}}"#;
const SERVES: &str = r#""mode": "serve""#;
const SERVES_UNTIL_ITS_FIRST_TICK: &str = r#""mode": "serve", "refuse": {"tick": 1}"#;
const RUNS_ITS_ACTION: &str =
    r#""mode": "action", "action": {"plugin": "alpha", "name": "wave", "arguments": null}"#;

#[test]
fn a_plugin_that_leaves_lets_the_program_end_with_stops_code() {
    Leaving::start("leaves", "quietly", SERVES, LONGER_BOUND)
        .ask()
        .expect_the_runs_own_end();
}

#[test]
fn a_plugin_that_needs_longer_leaves_within_a_longer_bound() {
    let mut run = Leaving::start("slowly", "slowly", SERVES, LONGER_BOUND).ask();
    run.expect_the_runs_own_end();
    assert!(run.has_stopped());
}

#[test]
fn an_activation_that_never_ends_is_ended_with_and_named() {
    let mut run = Leaving::start("activating", "activating", SERVES, BOUND)
        .ask_once_written("output.txt", "activate runs");
    run.expect_the_end_at_the_bound(
        FAILED_RUN_EXIT as i32,
        "alpha/manifest.json has not activated",
    );
    assert!(!run.has_stopped());
}

#[test]
fn an_action_that_never_ends_is_ended_with_and_named() {
    let mut run = Leaving::start("acting", "acting", RUNS_ITS_ACTION, BOUND)
        .ask_once_written("output.txt", "wave runs");
    run.expect_the_end_at_the_bound(FAILED_RUN_EXIT as i32, "the action wave of ");
    assert!(
        run.said().contains("alpha/manifest.json has not ended"),
        "{:?}",
        run.said()
    );
    assert!(!run.has_stopped());
}

#[test]
fn a_plugin_that_never_leaves_after_a_terminate_signal_is_ended_with() {
    let mut run = Leaving::start("held", "held", SERVES, BOUND).ask();
    run.expect_the_end_at_the_bound(FAILED_RUN_EXIT as i32, "alpha/manifest.json has not left");
    assert!(!run.has_stopped());
}

#[test]
fn a_plugin_that_never_leaves_a_run_its_host_library_ended_is_ended_with() {
    Leaving::start("held-unasked", "held", SERVES_UNTIL_ITS_FIRST_TICK, BOUND)
        .expect_the_end_at_the_bound(FAILED_RUN_EXIT as i32, "alpha/manifest.json has not left");
}

#[test]
fn what_a_plugin_left_in_the_c_librarys_output_is_written_out() {
    let mut run = Leaving::start("printing", "printing", SERVES, LONGER_BOUND).ask();
    run.expect_the_runs_own_end();
    let written = std::fs::read_to_string(run.directory.join("output.txt")).unwrap_or_default();
    assert!(written.contains('!'), "{written:?}");
}

/// @implNote only Windows unloads a plugin's library, so nothing of one that hangs while it unloads runs elsewhere.
#[cfg(not(windows))]
#[test]
fn a_plugins_library_that_would_never_unload_does_not_keep_the_run() {
    for leaves in ["lingering", "unloading"] {
        Leaving::start(&format!("{leaves}-kept"), leaves, SERVES, LONGER_BOUND)
            .ask()
            .expect_the_runs_own_end();
    }
}

/// Libraries whose unloading hangs or takes long.
///
/// @implNote macOS never unloads a library that has thread-locals, as every one of Rust's standard library has.
#[cfg(not(target_os = "macos"))]
mod unloading {
    use std::path::Path;

    use super::*;

    /// Writes the declaration of the test plugins' library as a library of a plan.
    fn declaration_in(directory: &Path) -> PathBuf {
        let declaration = directory.join("library.json");
        write(
            &declaration,
            r#"{"importName": "lasting", "version": "1.0.0", "release": "lasting_release", "services": [{"id": "lasting",
            "revision": 1, "functions": [{"name": "nothing", "symbol": "lasting_nothing", "kind": "bytes"}]}]}"#,
        );
        declaration
    }

    #[test]
    fn what_a_library_left_after_stop_answered_ends_with_the_runs_code() {
        let declarations = run_directory("unloading-library");
        let declaration = declaration_in(&declarations);
        let plan = format!(
            r#"{SERVES}, "plugins": [], "libraries": [{{"binary": "{}", "declaration": "{}"}}]"#,
            json_text(&support::shared_library("weivel_test_plugins")),
            json_text(&declaration)
        );
        let mut run = Leaving::start_a_plan("unloading", "unloading", &plan, BOUND).ask();
        run.expect_the_end_at_the_bound(
            RUN_EXIT,
            "the run ended, but something a plugin or a library left holds the process",
        );
        assert!(run.has_stopped());
        let _ = std::fs::remove_dir_all(&declarations);
    }

    /// @implNote only Windows unloads a plugin's library, here and below.
    #[cfg(windows)]
    #[test]
    fn a_plugins_library_that_never_unloads_has_no_longer_than_the_bound_leaves() {
        let mut run = Leaving::start("lingering", "lingering", SERVES, BOUND).ask();
        run.expect_the_end_at_the_bound(
            RUN_EXIT,
            "the library of the plugin alpha has not finished unloading",
        );
        assert!(run.has_stopped());
    }

    #[cfg(windows)]
    #[test]
    fn a_plugins_library_that_never_unloads_costs_a_long_bound_two_seconds() {
        Leaving::start("lingering-long", "lingering", SERVES, LONGER_BOUND)
            .ask()
            .expect_a_warning_of_what_was_left(
                "the library of the plugin alpha has not finished unloading",
            );
    }

    #[cfg(windows)]
    #[test]
    fn a_plugins_library_that_hangs_before_the_host_unloads_its_own_costs_a_long_bound_two_seconds()
    {
        Leaving::start("unloading-first", "unloading", SERVES, LONGER_BOUND)
            .ask()
            .expect_a_warning_of_what_was_left(
                "the library of the plugin alpha has not finished unloading",
            );
    }

    /// Copies of the test plugins' library, each a library of its own to the loader, removed with it.
    struct Copies {
        directory: PathBuf,
    }

    impl Copies {
        fn new(name: &str) -> Copies {
            Copies {
                directory: run_directory(name),
            }
        }

        fn copy(&self, name: &str) -> PathBuf {
            let plugins = support::shared_library("weivel_test_plugins");
            let file = plugins.file_name().expect("the library is a file");
            let copy = self
                .directory
                .join(format!("{name}_{}", file.to_string_lossy()));
            std::fs::copy(&plugins, &copy).expect("the library is copied");
            copy
        }

        /// What a serving plan holds to load a copy as its library.
        fn plan_with_a_library(&self) -> String {
            format!(
                r#"{SERVES}, "libraries": [{{"binary": "{}", "declaration": "{}"}}]"#,
                json_text(&self.copy("plan")),
                json_text(&declaration_in(&self.directory))
            )
        }

        /// A serving plan of the plugins alpha and beta, each of a copy of its own.
        #[cfg(windows)]
        fn plan_of_two_plugins(&self) -> String {
            let plugin = |name: &str| {
                let manifest = self.directory.join(format!("{name}.json"));
                write(&manifest, &PLAIN.replace("alpha", name));
                format!(
                    r#"{{"name": "{name}", "directory": "alpha", "manifest": "{}", "entry": "{}"}}"#,
                    json_text(&manifest),
                    json_text(&self.copy(name))
                )
            };
            format!(
                r#"{SERVES}, "plugins": [{}, {}]"#,
                plugin("alpha"),
                plugin("beta")
            )
        }
    }

    impl Drop for Copies {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    #[test]
    fn a_plugins_library_that_waits_for_a_slow_one_of_the_plan_cuts_nothing_off() {
        let copies = Copies::new("slow-plan-copies");
        let plan = copies.plan_with_a_library();
        let mut run = Leaving::start("slow-plan", "unload plan=4000", &plan, LONGER_BOUND).ask();
        run.expect_the_runs_own_end();
        run.await_written("output.txt", "plan unloaded");
    }

    #[cfg(windows)]
    #[test]
    fn a_plugins_library_that_waited_for_a_slow_one_of_the_plan_has_its_own_two_seconds() {
        let copies = Copies::new("honest-copies");
        let plan = copies.plan_with_a_library();
        let leaves = "unload plan=4000 alpha=1000";
        let mut run = Leaving::start("honest", leaves, &plan, LONGER_BOUND).ask();
        run.expect_the_runs_own_end();
        run.await_written("output.txt", "alpha unloaded");
    }

    #[test]
    fn a_plugins_library_that_waits_for_one_of_the_plan_that_never_unloads_is_not_blamed() {
        let copies = Copies::new("blamed-copies");
        let plan = copies.plan_with_a_library();
        let bound = Duration::from_secs(5);
        let mut run = Leaving::start("blamed", "unload plan=forever", &plan, bound).ask();
        run.expect_the_end_at_the_bound(
            RUN_EXIT,
            "the run ended, but something a plugin or a library left holds the process",
        );
    }

    #[cfg(windows)]
    #[test]
    fn one_of_two_plugins_whose_library_never_unloads_costs_a_long_bound_two_seconds() {
        const ROUNDS: u32 = 4;
        let rounds = |name: &str, leaves: &str, hangs: &str| {
            let copies = Copies::new(&format!("{name}-copies"));
            let plan = copies.plan_of_two_plugins();
            for _ in 0..ROUNDS {
                Leaving::start_a_plan(name, leaves, &plan, LONGER_BOUND)
                    .ask()
                    .expect_a_warning_of_what_was_left(&format!(
                        "the library of the plugin {hangs} has not finished unloading"
                    ));
            }
        };
        std::thread::scope(|scope| {
            scope.spawn(|| rounds("first-hangs", "unload alpha=forever", "alpha"));
            scope.spawn(|| rounds("second-hangs", "unload beta=forever", "beta"));
            scope.spawn(|| rounds("slow-and-hangs", "unload alpha=300 beta=forever", "beta"));
            scope.spawn(|| rounds("hangs-and-slow", "unload alpha=forever beta=300", "alpha"));
        });
    }
}

#[test]
fn a_plugin_thread_that_never_ends_costs_a_long_bound_two_seconds() {
    Leaving::start("working", "working", SERVES, LONGER_BOUND)
        .ask()
        .expect_a_warning_of_what_was_left(
            "a thread the plugin alpha started, or the drop of its entry, has not ended",
        );
}

#[test]
fn an_entry_whose_drop_never_ends_costs_a_long_bound_two_seconds() {
    Leaving::start("dropping", "dropping", SERVES, LONGER_BOUND)
        .ask()
        .expect_a_warning_of_what_was_left(
            "a thread the plugin alpha started, or the drop of its entry, has not ended",
        );
}

#[test]
fn threads_that_go_on_calling_the_host_cost_a_long_bound_two_seconds() {
    Leaving::start("polling", "polling", SERVES, LONGER_BOUND)
        .ask()
        .expect_a_warning_of_what_was_left("a");
}

#[test]
fn a_call_into_the_host_that_never_returns_ends_with_the_runs_code() {
    Leaving::start("writing", "writing", SERVES, LONGER_BOUND)
        .ask()
        .expect_the_end_of_what_was_left();
}

#[test]
fn a_library_that_stays_loaded_and_would_hang_the_programs_exit_holds_nothing_up() {
    Leaving::start("exiting", "exiting", SERVES, LONGER_BOUND)
        .ask()
        .expect_the_runs_own_end();
}

#[test]
fn a_run_that_stops_while_the_last_words_are_written_ends_with_its_code() {
    let (code, after) = (0..MOST_TRIES)
        .find_map(|_| {
            let mut run = Leaving::start("late", "late", SERVES, BOUND).ask();
            let stopped = run.await_stop_or_end();
            let (ended, after, _) = run.end();
            let code = ended.and_then(|ended| ended.code());
            assert!(
                code == Some(RUN_EXIT) || code == Some(FAILED_RUN_EXIT as i32),
                "a run that may have missed its second ended with {code:?} after {after:?}, its record {:?}",
                record(&run.directory)
            );
            (after > stopped + WELL_BEFORE).then_some((code, after))
        })
        .expect("a run stops in the second its last words have");
    assert_eq!(code, Some(RUN_EXIT), "after {after:?}");
    assert!(after >= BOUND, "it ended after {after:?}");
}

/// Where one program of a test reaches the other: a pipe's name on Windows, else a socket in a directory of its own.
struct Endpoint {
    directory: PathBuf,
    name: String,
}

impl Endpoint {
    fn new() -> Endpoint {
        let unique = format!("wr-serving-{}", std::process::id());
        let directory = if cfg!(windows) {
            PathBuf::from(r"\\.\pipe")
        } else {
            let directory = PathBuf::from("/tmp").join(&unique);
            let _ = std::fs::remove_dir_all(&directory);
            std::fs::create_dir_all(&directory).expect("the socket's directory is made");
            directory
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
                .expect("the socket's directory is the user's alone");
        }
        Endpoint {
            name: directory
                .join(unique)
                .to_string_lossy()
                .replace('\\', "\\\\"),
            directory,
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if cfg!(unix) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }
}

/// The wire is closed only once every call it serves was answered: a run whose provider never returns is still
/// waiting for that call at its bound, and has not begun to close.
#[test]
fn a_call_another_program_made_that_never_ends_is_ended_with_and_named() {
    let endpoint = Endpoint::new();
    let reached = format!(
        r#""endpoint": "{}", "secret": "a-secret-of-this-test-of-at-least-32-bytes""#,
        endpoint.name
    );
    let relay = format!(
        r#"{SERVES}, "libraries": [{{"binary": "{}", "declaration": "{}"}}]"#,
        json_text(&support::stub_host_library()),
        json_text(&support::stub_host_library().with_file_name("library-publishes-the-relay.json"))
    );
    let entry = json_text(&support::shared_library("weivel_test_plugins"));
    let plugin = |name: &str| {
        format!(
            r#""plugins": [{{"name": "{name}", "directory": "alpha", "manifest": "alpha/manifest.json",
            "entry": "{entry}", "scope": true}}]"#
        )
    };
    let mut exporting = Leaving::start_a_plan_of(
        PROVIDES_THE_RELAY,
        "serving",
        "serving",
        &format!(
            r#"{relay}, {}, "exports": [{{"capabilities": ["stub-host.relay"], {reached}}}]"#,
            plugin("alpha")
        ),
        BOUND,
    );
    exporting.await_written("record.txt", "tick 1 first");
    let _importing = Leaving::start_a_plan_of(
        REACHES_THE_RELAY,
        "calling",
        "calling",
        &format!(r#"{relay}, {}, "imports": [{{{reached}}}]"#, plugin("beta")),
        LONGER_BOUND,
    );
    exporting = exporting.ask_once_written("output.txt", "wait runs");
    exporting.expect_the_end_at_the_bound(
        FAILED_RUN_EXIT as i32,
        "the calls other programs made into this one have not ended",
    );
}

#[test]
fn a_second_request_while_the_plugins_leave_changes_nothing() {
    let mut run = Leaving::start("asked-twice", "held", SERVES, BOUND);
    run.await_written("record.txt", "tick 1 first");
    let turn = Turn::take();
    run.since = Instant::now();
    turn.terminate(&run.child);
    run.await_written("output.txt", "deactivate runs");
    turn.terminate(&run.child);
    drop(turn);
    run.expect_the_end_at_the_bound(FAILED_RUN_EXIT as i32, "alpha/manifest.json has not left");
}

#[test]
fn a_second_request_once_the_run_ended_ends_the_process_at_once() {
    let is_ended_by_the_second_request = |_| {
        let mut run = Leaving::start("asked-again", "dropping", SERVES, LONGER_BOUND);
        run.await_written("record.txt", "tick 1 first");
        let turn = Turn::take();
        run.since = Instant::now();
        turn.terminate(&run.child);
        run.await_written("output.txt", "drop runs");
        turn.terminate(&run.child);
        drop(turn);
        let (ended, after, said) = run.end();
        assert_eq!(
            ended.and_then(|ended| ended.code()),
            Some(RUN_EXIT),
            "after {after:?}, {said:?}"
        );
        said.contains("weivel-host: asked to end after its run, so its process is ended: ")
    };
    assert!((0..MOST_TRIES).any(is_ended_by_the_second_request));
}

#[test]
fn a_thread_a_plugin_left_holds_nothing_up() {
    Leaving::start("running", "running", SERVES, LONGER_BOUND)
        .ask()
        .expect_the_runs_own_end();
}

#[test]
fn the_command_line_refuses_a_bound_that_is_no_whole_number_of_milliseconds() {
    for refused in [
        "",
        "0",
        "-1",
        "+5",
        "1.5",
        "10s",
        "2147483648",
        "42949672970",
    ] {
        let ran = weivel_host_without_a_library()
            .args(["--end-within", refused])
            .arg(support::stub_host_library())
            .output()
            .expect("weivel-host runs");
        assert_eq!(ran.status.code(), Some(FAILED_RUN_EXIT as i32));
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(said.contains("--end-within takes"), "{refused:?}: {said}");
    }
}

#[test]
fn the_command_line_takes_no_option_for_a_host_library() {
    for (option, why) in [
        (
            "--end-within=1500",
            "--end-within takes its milliseconds as an argument of its own",
        ),
        ("--unknown", "usage: weivel-host"),
    ] {
        let ran = weivel_host_without_a_library()
            .arg(option)
            .arg(support::stub_host_library())
            .output()
            .expect("weivel-host runs");
        assert_eq!(ran.status.code(), Some(FAILED_RUN_EXIT as i32));
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(said.contains(why), "{option}: {said}");
    }
}
