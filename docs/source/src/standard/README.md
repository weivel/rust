The `standard` module: the standard's binary reached by path, its manifest loader, its library declaration reader, its JSON reader and its reader of a library's text, typed access to its services, and the layouts of the structs the crate declares of the standard's headers. It is one of the modules allowed `unsafe`, since it declares the standard's functions by hand. What it guarantees is [the standard doc](../../../standard.md)'s.

<!-- generated: source-children -->
- [binding.rs](../../../../src/standard/binding.rs) - the standard's manifest loader, library declaration reader and service ids, declared by hand
- [contracts.rs](../../../../src/standard/contracts.rs) - the standard's reader of a library's text and what it holds a library to, declared by hand, as the host's reader
- [declarations.rs](../../../../src/standard/declarations.rs) - the layouts of every struct of the standard's headers the crate declares by hand, for the layout test
- [declared.rs](../../../../src/standard/declared.rs) - a library's declaration laid out as the standard takes it
- [events.rs](../../../../src/standard/events.rs) - the standard's event bus, declared by hand, and each plugin's `weivel.events` it makes, bound through the standard's description
- [json.rs](../../../../src/standard/json.rs) - the standard's JSON reader, declared by hand, and the `Json` values it reads
- [mod.rs](../../../../src/standard/mod.rs) - the module's public surface
- [services.rs](../../../../src/standard/services.rs) - typed access to config, secrets, paths, log, events, scopes and the host provider, each over the definition its description bound
- [wire.rs](../../../../src/standard/wire.rs) - the standard's wire driver and engine table, declared by hand
<!-- end generated -->
