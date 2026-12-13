The benchmark gates, one test target of their own run without the standard harness, so nothing else runs beside them, and the checks of the bounds no timing decides. How they run is [the benchmarks doc](../../../benchmarks.md)'s.

<!-- generated: source-children -->
- [bounds.rs](../../../../tests/benchmarks/bounds.rs) - the reading of the bounds and the arithmetic of the verdicts
- [engine.rs](../../../../tests/benchmarks/engine.rs) - the engine rows: the kit's cross-process program measuring its own rows, serving the probe to the host program and calling into its export, each row over the kit's, reported without a bound
- [main.rs](../../../../tests/benchmarks/main.rs) - the gates, their red proofs with a slowed path, and the measuring a run on a platform without a line does
<!-- end generated -->
