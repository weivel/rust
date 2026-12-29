The plugin seam: the size-prefixed C tables a host and a plugin built as a library of its own reach each other through, their host side and their plugin side. What it guarantees is [the host doc](../../../../host.md)'s.

<!-- generated: source-children -->
- [abi.rs](../../../../../src/host/seam/abi.rs) - the seam's size-prefixed C tables: the entry, the context, the completion, an event and an answer
- [host_side.rs](../../../../../src/host/seam/host_side.rs) - the host's side: a plugin's library loaded by its entry symbol, and the context table each activate is handed
- [mod.rs](../../../../../src/host/seam/mod.rs) - the seam's public surface and `export_entry!`, which exports a plugin's entry from its library
- [plugin_side.rs](../../../../../src/host/seam/plugin_side.rs) - the plugin's side: its entry behind the entry table, and the host's context table behind the same safe `Context`
- [retiring.rs](../../../../../src/host/seam/retiring.rs) - each entry the host let go of freed and its library closed on the seam's own thread, waited for by a program that ends, and what is left said with its plugin's name
- [tests.rs](../../../../../src/host/seam/tests.rs) - the tables held to their sizes both ways, texts and refusals crossing whole, events reaching the context they name, and what the host keeps let go of at the forget
- [threads.rs](../../../../../src/host/seam/threads.rs) - the threads a plugin starts, kept per entry so its `free` returns only once each has ended
- [trees.rs](../../../../../src/host/seam/trees.rs) - a value tree as the bytes a method's arguments and answer cross the seam in, and how a method's call ended
<!-- end generated -->
