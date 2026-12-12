//! Calls between programs past what the kit's `host/wire` vectors state, sat as vectors of the crate's own, each laid
//! out under `crossing/` and driven by the same driver as the kit's.

use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::path::{Path, PathBuf};

use crate::vectors::{driver, witnessed_vector};

fn crossing_directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance/crossing")
}

/// Writes the vector `name` of `crossing/` under a directory of its own, each declaration and the standard's
/// `described` and `wire_probe` libraries named by absolute path, and sits it.
fn sat(name: &str) {
    let path = |path: PathBuf| path.to_string_lossy().replace('\\', "/");
    let native = |name: &str| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("build/native")
            .join(format!("{DLL_PREFIX}{name}{DLL_SUFFIX}"))
    };
    let text = std::fs::read_to_string(crossing_directory().join(format!("{name}.json")))
        .expect("the vector is read")
        .replace(
            "DECLARATION",
            &path(crossing_directory().join("library-publishes-two-relays.json")),
        )
        .replace(
            "MIRRORS",
            &path(crossing_directory().join("library-publishes-the-mirror.json")),
        )
        .replace(
            "SUBSCRIPTIONS",
            &path(crossing_directory().join("library-publishes-subscriptions.json")),
        )
        .replace("DESCRIBED", &path(native("weivel_standard_described")))
        .replace("PROBE", &path(native("weivel_standard_wire_probe")));
    let directory = std::env::temp_dir().join(format!(
        "weivel-rust-crossing-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    let placed = directory.join("host").join("wire");
    std::fs::create_dir_all(&placed).expect("the vector's directory is made");
    std::fs::write(placed.join(format!("{name}.json")), text).expect("the vector is written");
    let vectors = driver().read(&directory).expect("the vector reads");
    let _ = std::fs::remove_dir_all(&directory);
    let [vector] = vectors.as_slice() else {
        panic!("one vector was laid out, and {} read", vectors.len());
    };
    witnessed_vector(vector);
}

#[test]
fn two_capabilities_of_one_export_are_each_served() {
    sat("two-capabilities-of-one-export-are-each-served");
}

#[test]
fn every_kind_crosses_to_a_rust_provider() {
    sat("every-kind-crosses-to-a-rust-provider");
}

#[test]
fn a_provider_whose_plugin_leaves_is_withdrawn() {
    sat("a-provider-whose-plugin-leaves-is-withdrawn");
}
