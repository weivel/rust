# `standard`

The standard's defaults, reached through the standard's own binary, which its caller names by path, as the core's
`docs/contract/standard.md` asks of a language's `standard` module. Its files are listed in
[its source doc](source/src/standard/README.md). It holds the standard's manifest loader, its library declaration
reader, its service ids, its JSON reader, its reader of a library's text and its event bus, typed access to the seven services
the standard defines, and the list of the standard's structs the crate declares by hand.

`Standard::load` opens the standard's shared binary with the same loader the core's binary is opened with and resolves
every function the crate calls of it, each declared by hand. `Standard::load_manifest` validates a JSON manifest by the
standard's schema and rules and reads it only when it is valid, as `weivel_standard_load_manifest` does, into a
`LoadedManifest`: the core's `Manifest`, and beside it the `language` the manifest names, the weivel implementation that
loads the plugin, which the core's manifest has no place for; `Standard::read_library` reads a library's declaration,
its services, the contracts it publishes or makes at run time and the text it names, into the host's `LibraryDeclaration`. Either
answers a `StandardRefused` naming the standard's code, its detail and fix, and the field's path.
`Standard::service_ids` are the ids the standard's binary answers, `weivel.config` to `weivel.events`, never ids the
crate writes itself.

`StandardJson` reads one document through the standard's JSON reader into a `Json` value of the crate's own, whose
objects are keyed by member name, or with `parse_in_order` into a value tree whose records keep the order the
document writes them in, so the crate reads JSON without a parser of its own and with no dependency. A text the
reader refuses is answered as a `JsonRefusal` carrying where and why. Nothing of the host or the contexts reads JSON:
a document reaches them only as values the standard read.

`StandardContractsReader`, `Standard::contracts_reader`, is the host's `ContractsReader`: it reads the text a library
carries with `weivel_standard_read_contracts` into `StandardContracts`, which holds the library to it with
`weivel_standard_library_check` and `weivel_standard_library_check_tables`, and checks a definition's description beside
it, made at run time, with `weivel_standard_description_check`. A refusal is the caller's mistake naming the path it
refused at. `StandardContractsReader::read_contracts` reads any text of contracts, so a tool lists what one holds with
`StandardContracts::all`, valid until that value is dropped.

`StandardEvents`, `Standard::events`, is the event bus of `event_bus.h`, resolved from the standard's binary opened as a
library binary of the host's, and the description of `events.h` the standard ships, which `Standard::load` has the
standard check once; a bus is made only when it passed. `StandardEvents::bus(queue_capacity, wake)` makes an `EventBus`,
destroyed when dropped, calling `wake` from whichever thread published when a queue fills from empty. `EventBus::open`
makes one plugin's `PluginEvents` from its identity and the topics it publishes and subscribes to, its definition bound
through that description as a carried definition whose library is the standard's binary, so it crosses the plugin seam
as a library's definition does; `close` ends its subscriptions and refuses its calls, `forget` first ends the carried
scope, so every later call through the definition on either side of the seam is the caller's mistake and every
subscription got through it on this side is released while the bus still holds it, then frees it, and `deliver`
delivers on the calling thread what was queued when it began.

## Typed access to the standard's services

Each is a wrapper over the `BoundDefinition` the service's description bound, the one C definition every language
translates, so nothing of a service is declared twice. A call the provider declines answers the binding's
`DescribedCallError`, its `detail` and `fix` the provider's own, and an operation appended after a definition's
first shape that the provider does not offer is the caller's mistake, calling nothing.

| type | definition | what it offers |
|---|---|---|
| `Config` | `weivel_standard_config` | `all` settings, `get` and `set` of a `Setting` (text, number, boolean), `get_tree` of a whole setting as a value tree, and `settings_file`, the file `set` writes |
| `Secrets` | `weivel_standard_secrets` | `get`, `set` and `remove` of bytes |
| `Paths` | `weivel_standard_paths` | `cache`, `config` and `plugin`, each an absolute directory |
| `Log` | `weivel_standard_log` | `write` of an entry at a `LogLevel`, with fields as a record |
| `Events` | `weivel_standard_events` | `publish` of a value tree, or nothing, on a topic; `subscribe` of a closure hearing each `HeardEvent` (topic, publisher, payload, dropped count) on the host program's thread, answering a `Subscription` released by `release` or its drop |
| `Scopes` | `weivel_standard_scopes` | `open` of one plugin's `Scope`: its config, secrets, paths and log, and each further `ScopeService` beside them, an id and an `UnboundDefinition`, each the plugin's alone until `Scope::release` |
| `HostProvider` | `weivel_standard_host` | `start`, answering a `HostPlan`; `started`, told each `HostOutcome`; `tick`, answering a `HostNext`, its `NextTick` and each `HostJoin`; `joined`, told a `HostJoined`; `finished`, told an `ActionEnding`; `stop`, answering the exit code |

`Config`, `Secrets`, `Paths`, `Log` and `Events` are made from the object a plugin's context resolved, `Scopes` and
`HostProvider` from the definition a loaded library withheld for its caller. A plan's text that is NULL, and a member
past the size its provider answered, is `None`, and so is a value of kind NONE; `ActionEnding::Answered(None)` is
handed to `finished` as a value of kind NONE, never as NULL.

`declarations::standard_struct_layouts` lists the refusal, the validation, the library declaration and its elements,
and every struct of `description.h` and `value.h` the description binder declares, each field as this compiler lays
it out, and a test holds every one to what the standard's `layouts` program prints, the way the core's structs are
held to the core's.
