//! The end of the `weivel-host` process, whatever a plugin of it does: run as a child with a bound of its own, asked to
//! end by its platform's terminate signal or by its host library, with the test plugins' default entry.

use std::path::PathBuf;
use std::process::{Child, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use weivel_rust::program::FAILED_RUN_EXIT;

use crate::terminate::{on_a_console_of_its_own, terminate};
use crate::{json_text, record, run_directory, support, weivel_host_without_a_library, write};

const BOUND: Duration = Duration::from_millis(1500);
/// What a machine under load may add to a run's start or end.
const ALLOWANCE: Duration = Duration::from_secs(15);
const RUN_EXIT: i32 = 7;

/// A run as a child, killed when a test fails before it ended.
struct Leaving {
    child: Child,
    directory: PathBuf,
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
    /// Starts the run `name` of one plugin that leaves as `leaves` says, `ends_itself` at its first tick or serving.
    fn start(name: &str, leaves: &str, ends_itself: bool) -> Leaving {
        let plan = format!(
            r#"{}"plugins": [{{"name": "alpha", "directory": "alpha", "manifest": "alpha/manifest.json",
                "entry": "{}"}}]"#,
            if ends_itself {
                r#""refuse": {"tick": 1}, "#
            } else {
                ""
            },
            json_text(&support::shared_library("weivel_test_plugins"))
        );
        Leaving::start_a_plan(name, leaves, &plan)
    }

    /// Starts the run `name` of the `plan`, the test plugins' library told that it `leaves` so.
    fn start_a_plan(name: &str, leaves: &str, plan: &str) -> Leaving {
        let directory = run_directory(name);
        write(
            &directory.join("alpha/manifest.json"),
            r#"{"contracts": {"weivel.rust": 1}, "importName": "alpha", "language": "rust", "entry": "entry",
                "services": {}}"#,
        );
        write(
            &directory.join("stub-host.json"),
            &format!(r#"{{"mode": "serve", "exit": {RUN_EXIT}, {plan}}}"#),
        );
        let said = std::fs::File::create(directory.join("error.txt")).expect("the file is made");
        let mut command = weivel_host_without_a_library();
        let child = on_a_console_of_its_own(&mut command)
            .args(["--end-within", &BOUND.as_millis().to_string()])
            .arg(support::stub_host_library())
            .arg(&directory)
            .env("WEIVEL_TEST_PLUGIN_LEAVES", leaves)
            .stdout(Stdio::null())
            .stderr(said)
            .spawn()
            .expect("weivel-host starts");
        Leaving {
            child,
            directory,
            since: Instant::now(),
        }
    }

    /// Starts a serving run and asks it to end.
    fn start_and_ask(name: &str, leaves: &str) -> Leaving {
        Leaving::start(name, leaves, false).ask()
    }

    /// Asks a serving run to end once it ticked.
    fn ask(self) -> Leaving {
        let mut run = self;
        while !record(&run.directory)
            .iter()
            .any(|line| line == "tick 1 first")
        {
            assert!(
                run.since.elapsed() < ALLOWANCE,
                "the run never ticked: {}",
                run.said()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        run.since = Instant::now();
        terminate(&run.child);
        run
    }

    fn said(&self) -> String {
        std::fs::read_to_string(self.directory.join("error.txt")).unwrap_or_default()
    }

    fn has_stopped(&self) -> bool {
        record(&self.directory).iter().any(|line| line == "stop")
    }

    /// How the child ended, how long that took and what it said.
    fn end(&mut self) -> (Option<ExitStatus>, Duration, String) {
        let mut ended = None;
        while ended.is_none() && self.since.elapsed() < BOUND + ALLOWANCE {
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
        assert!(after >= BOUND, "it ended after {after:?}");
        assert!(
            said.contains(
                "weivel-host: the run did not end within 1500 milliseconds, so its process is ended: "
            ) && said.contains(held),
            "{said:?}"
        );
    }

    /// The child ends with its run's code before its bound.
    fn expect_the_runs_own_end(&mut self) {
        let (ended, after, said) = self.end();
        assert_eq!(
            ended.and_then(|ended| ended.code()),
            Some(RUN_EXIT),
            "after {after:?}, {said:?}"
        );
        assert!(!said.contains("did not end within"), "{said:?}");
    }
}

#[test]
fn a_plugin_that_leaves_lets_the_program_end_with_stops_code() {
    Leaving::start_and_ask("leaves", "quietly").expect_the_runs_own_end();
}

#[test]
fn a_plugin_that_never_leaves_after_a_terminate_signal_is_ended_with() {
    let mut run = Leaving::start_and_ask("held", "held");
    run.expect_the_end_at_the_bound(FAILED_RUN_EXIT as i32, "alpha/manifest.json has not left");
    assert!(!run.has_stopped());
}

#[test]
fn a_plugin_that_never_leaves_a_run_its_host_library_ended_is_ended_with() {
    Leaving::start("held-unasked", "held", true)
        .expect_the_end_at_the_bound(FAILED_RUN_EXIT as i32, "alpha/manifest.json has not left");
}

#[test]
fn what_a_library_left_after_stop_answered_ends_with_the_runs_code() {
    let declarations = run_directory("unloading-library");
    let declaration = declarations.join("library.json");
    write(
        &declaration,
        r#"{"importName": "lasting", "version": "1.0.0", "release": "lasting_release", "services": [{"id": "lasting",
            "revision": 1, "functions": [{"name": "nothing", "symbol": "lasting_nothing", "kind": "bytes"}]}]}"#,
    );
    let plan = format!(
        r#""plugins": [], "libraries": [{{"binary": "{}", "declaration": "{}"}}]"#,
        json_text(&support::shared_library("weivel_test_plugins")),
        json_text(&declaration)
    );
    let mut run = Leaving::start_a_plan("unloading", "unloading", &plan).ask();
    run.expect_the_end_at_the_bound(
        RUN_EXIT,
        "the run ended, but something a plugin or a library left holds the process",
    );
    assert!(run.has_stopped());
    let _ = std::fs::remove_dir_all(&declarations);
}

#[test]
fn a_thread_a_plugin_left_holds_nothing_up() {
    Leaving::start_and_ask("running", "running").expect_the_runs_own_end();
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
