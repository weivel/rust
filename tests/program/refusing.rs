//! What `weivel-host` says of an import the exporting program refused, two of it run as children against each other.

use crate::child::Program;
use crate::endpoint::Endpoint;
use crate::record;

const EXPORTERS_SECRET: &str = "a-secret-of-at-least-thirty-two-bytes-A";
const ANOTHER_SECRET: &str = "a-secret-of-at-least-thirty-two-bytes-B";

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
