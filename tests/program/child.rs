//! `weivel-host` run as a child of a test, over a plan of the test's own.

use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use crate::{run_directory, support, weivel_host_without_a_library, write};

/// Longer than a run takes to start or to end, on a machine under load too.
const BOUND: Duration = Duration::from_secs(30);

/// A run as a child, killed when the test is over with it.
pub(crate) struct Program {
    pub(crate) child: Child,
    pub(crate) directory: PathBuf,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Program {
    pub(crate) fn start(name: &str, plan: &str) -> Program {
        let directory = run_directory(name);
        write(&directory.join("stub-host.json"), plan);
        let errors = std::fs::File::create(directory.join("error.txt")).expect("the file is made");
        let child = weivel_host_without_a_library()
            .arg(support::stub_host_library())
            .arg(&directory)
            .stdout(Stdio::null())
            .stderr(errors)
            .spawn()
            .expect("weivel-host starts");
        Program { child, directory }
    }

    pub(crate) fn said(&self) -> String {
        std::fs::read_to_string(self.directory.join("error.txt")).unwrap_or_default()
    }

    pub(crate) fn await_that(
        &mut self,
        what: &str,
        mut happened: impl FnMut(&mut Program) -> bool,
    ) {
        let since = Instant::now();
        while !happened(self) {
            assert!(since.elapsed() < BOUND, "{what} never: {}", self.said());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
