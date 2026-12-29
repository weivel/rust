//! Calls between programs past what the kit's `host/wire` vectors state, sat as vectors of the crate's own, each laid
//! out from `crossing_vectors` under a directory of its own and driven by the same driver as the kit's.

use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::path::{Path, PathBuf};

use crate::crossing_vectors::{
    A_METHOD_PASSES_ON_AN_UNKNOWN_OUTCOME, A_PROVIDER_WHOSE_PLUGIN_LEAVES_IS_WITHDRAWN,
    EVERY_KIND_CROSSES_TO_A_RUST_PROVIDER, LIBRARY_PUBLISHES_THE_MIRROR,
    TWO_CAPABILITIES_OF_ONE_EXPORT_ARE_EACH_SERVED,
};
use crate::support;
use crate::vectors::{driver, witnessed_vector};

/// Each declaration a vector names by a placeholder, with the file it is written to.
fn declarations() -> [(&'static str, &'static str, String); 4] {
    let read = |path: PathBuf| {
        std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{} reads: {error}", path.display()))
    };
    let relays = "library-publishes-two-relays.json";
    [
        (
            "DECLARATION",
            relays,
            read(support::stub_host_library().with_file_name(relays)),
        ),
        (
            "MIRRORS",
            "library-publishes-the-mirror.json",
            LIBRARY_PUBLISHES_THE_MIRROR.to_owned(),
        ),
        (
            "SERVICES",
            "library-serves-the-mirror.json",
            read(support::repository_root().join("siblings/standard/test/described/library.json")),
        ),
        (
            "SUBSCRIPTIONS",
            "library-publishes-the-wires-contracts.json",
            read(support::repository_root().join("siblings/standard/test/wire/library.json")),
        ),
    ]
}

fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn native(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("build/native")
        .join(format!("{DLL_PREFIX}{name}{DLL_SUFFIX}"))
}

/// Writes the vector `name`, `text`, under a directory of its own, each declaration beside it and the standard's
/// `described` and `wire_probe` libraries named by absolute path, and sits it.
fn sat(name: &str, text: &str) {
    let directory = std::env::temp_dir().join(format!(
        "weivel-rust-crossing-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    let vectors_root = directory.join("vectors");
    let written = directory.join("declarations");
    let placed = vectors_root.join("host").join("wire");
    std::fs::create_dir_all(&placed).expect("the vector's directory is made");
    std::fs::create_dir_all(&written).expect("the declarations' directory is made");
    let mut text = text
        .replace("DESCRIBED", &slashed(&native("weivel_standard_described")))
        .replace("PROBE", &slashed(&native("weivel_standard_wire_probe")));
    for (placeholder, file, declaration) in declarations() {
        let path = written.join(file);
        std::fs::write(&path, declaration).expect("the declaration is written");
        text = text.replace(placeholder, &slashed(&path));
    }
    std::fs::write(placed.join(format!("{name}.json")), text).expect("the vector is written");
    let vectors = driver().read(&vectors_root).expect("the vector reads");
    let [vector] = vectors.as_slice() else {
        panic!("one vector was laid out, and {} read", vectors.len());
    };
    witnessed_vector(vector);
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn two_capabilities_of_one_export_are_each_served() {
    sat(
        "two-capabilities-of-one-export-are-each-served",
        TWO_CAPABILITIES_OF_ONE_EXPORT_ARE_EACH_SERVED,
    );
}

#[test]
fn every_kind_crosses_to_a_rust_provider() {
    sat(
        "every-kind-crosses-to-a-rust-provider",
        EVERY_KIND_CROSSES_TO_A_RUST_PROVIDER,
    );
}

#[test]
fn a_provider_whose_plugin_leaves_is_withdrawn() {
    sat(
        "a-provider-whose-plugin-leaves-is-withdrawn",
        A_PROVIDER_WHOSE_PLUGIN_LEAVES_IS_WITHDRAWN,
    );
}

#[test]
fn a_method_passes_on_an_unknown_outcome() {
    sat(
        "a-method-passes-on-an-unknown-outcome",
        A_METHOD_PASSES_ON_AN_UNKNOWN_OUTCOME,
    );
}
