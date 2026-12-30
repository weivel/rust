//! What `weivel-host` says of an import the exporting program refused, two of it run as children against each other.

use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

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

/// An endpoint of this test alone, a socket's in a directory only its user reaches, whose path is short enough for one.
struct Endpoint {
    sockets: Option<PathBuf>,
    name: String,
}

impl Endpoint {
    fn make() -> Endpoint {
        let unique = format!("weivel-rust-refusing-{}", std::process::id());
        if cfg!(windows) {
            return Endpoint {
                sockets: None,
                name: format!(r"\\.\pipe\{unique}"),
            };
        }
        let sockets = Path::new("/tmp").join(unique);
        let _ = std::fs::remove_dir_all(&sockets);
        std::fs::create_dir_all(&sockets).expect("the sockets' directory is made");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&sockets, std::fs::Permissions::from_mode(0o700))
                .expect("the sockets' directory is the user's alone");
        }
        Endpoint {
            name: sockets.join("a").to_string_lossy().into_owned(),
            sockets: Some(sockets),
        }
    }

    fn in_json(&self) -> String {
        self.name.replace('\\', "\\\\")
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        if let Some(sockets) = &self.sockets {
            let _ = std::fs::remove_dir_all(sockets);
        }
    }
}

#[test]
fn an_import_with_another_secret_is_said_to_be_refused() {
    let endpoint = Endpoint::make();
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
