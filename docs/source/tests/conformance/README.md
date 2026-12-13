The layer suite: one test per vector of the pinned kit the crate sits, named after its id, the coverage test that holds that list to the kit, and vectors of the crate's own for what the kit does not state. What the suite shows is [the conformance doc](../../../conformance.md)'s.

<!-- generated: source-children -->
- [coverage.rs](../../../../tests/conformance/coverage.rs) - the suite's list of vectors held to the pinned kit both ways
- [crossing.rs](../../../../tests/conformance/crossing.rs) - calls between programs past the kit's vectors, sat as vectors of the crate's own
- [crossing_vectors.rs](../../../../tests/conformance/crossing_vectors.rs) - the crate's own `host/wire` vectors and the declarations they load, as Rust text
- [main.rs](../../../../tests/conformance/main.rs) - the test target, declaring each test file
- [vectors.rs](../../../../tests/conformance/vectors.rs) - one test per vector, each comparing the witness with the vector's whole `then`
<!-- end generated -->
