//! What `weivel-host` says of an import the exporting program refused, two of it run as children against each other.

use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use crate::endpoint::Endpoint;
use crate::{record, run_directory, support, weivel_host_without_a_library, write};

/// Longer than a run takes to start or to end, on a machine under load too.
const BOUND: Duration = Duration::from_secs(30);
const EXPORTERS_SECRET: &str = "a-secret-of-at-least-thirty-two-bytes-A";
const ANOTHER_SECRET: &str = "a-secret-of-at-least-thirty-two-bytes-B";

/// A run as a child, killed when the test is over with it.
struct Program {
    child: Child,
    directory: PathBuf,
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Program {
    fn start(name: &str, plan: &str) -> Program {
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

    fn said(&self) -> String {
        std::fs::read_to_string(self.directory.join("error.txt")).unwrap_or_default()
    }

    fn await_that(&mut self, what: &str, mut happened: impl FnMut(&mut Program) -> bool) {
        let since = Instant::now();
        while !happened(self) {
            assert!(since.elapsed() < BOUND, "{what} never: {}", self.said());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn an_import_with_another_secret_is_said_to_be_refused() {
    let endpoint = Endpoint::make("refusing");
    let mut exporter = Program::start(
        "refusing-exporter",
        &format!(
            r#"{{"mode": "serve", "plugins": [], "exports": [{{"capabilities": ["stub-host.relay"],
                "endpoint": "{}", "secret": "{EXPORTERS_SECRET}"}}]}}"#,
            endpoint.in_json()
        ),
    );
    exporter.await_that("the exporter ticked", |exporter| {
        record(&exporter.directory).contains(&"tick 1 first".to_owned())
    });
    let mut importer = Program::start(
        "refusing-importer",
        &format!(
            r#"{{"mode": "serve", "plugins": [], "refuse": {{"tick": 1}},
                "imports": [{{"endpoint": "{}", "secret": "{ANOTHER_SECRET}"}}]}}"#,
            endpoint.in_json()
        ),
    );
    importer.await_that("the importer ended", |importer| {
        matches!(importer.child.try_wait(), Ok(Some(_)))
    });
    let said = importer.said();
    let refused = format!("The import from {} was refused: ", endpoint.name);
    assert!(said.contains(&refused), "{said}");
}
