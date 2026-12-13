//! The layer suite: one test per layer vector of the pinned kit, each named by the vector's id,
//! run through the host's public surface on the real core and the real standard.

#[path = "../support/mod.rs"]
mod support;

mod coverage;
mod crossing;
mod crossing_vectors;
mod vectors;
