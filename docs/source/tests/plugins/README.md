The test plugins the suite loads across the plugin seam, one `cdylib` that `scripts/native` builds and gathers into `build/native`, each plugin exported under a symbol of its own.

<!-- generated: source-children -->
- [host_vector.rs](../../../../tests/plugins/host_vector.rs) - a `host` vector's plugin: its steps, actions, methods and implementations realised from the vector's words
- [lib.rs](../../../../tests/plugins/lib.rs) - the test plugins, each exported under a symbol of its own: one providing, one consuming, one panicking
- [mirror.rs](../../../../tests/plugins/mirror.rs) - the standard's `described` mirror and walker and the wire probe's subscriptions as contracts a plugin provides made of methods, and a consumer's step per kind they carry
- [payload_json.rs](../../../../tests/plugins/payload_json.rs) - a heard payload written as JSON exactly as ECMAScript's `JSON.stringify` writes it
- [relay.rs](../../../../tests/plugins/relay.rs) - `stub-host.relay` as every language's plugin answers it, its provider made of methods and its consumer's steps
- [wire_probe.rs](../../../../tests/plugins/wire_probe.rs) - the wire probe and `takes` as C definitions a plugin provides, the probe from `Methods`, and a C caller timing `scalars` through the probe's stand-in, for the engine rows
<!-- end generated -->
