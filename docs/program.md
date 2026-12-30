# `program`

The host program, as the core's `docs/contract/program.md` asks of a language's `program` module: it carries out the
standard's `weivel/host.h` and nothing more, every decision the provider's. It holds no interface of its own to draw;
a program with one embeds `start_host` and draws while the run goes on. Its files are listed in
[its source doc](source/src/program/README.md).

## Its surface

| item | what it is |
|---|---|
| `RunHostOptions::new(host_library, core_library, standard_library)` | a run of the provider library at `host_library`, its declaration the `library.json` beside it, over the core and the standard at those paths; `arguments` are handed to `start`, `stop` is the run's `StopRequest`, `log` receives what went wrong and every log record of the host, `sink` the failures of plugins' callbacks, and `entry_symbol` names the symbol each plugin's library exports its entry under, `weivel_rust_entry` when `None` |
| `start_host(options) -> RunningHost` | starts the run on a thread of its own and answers once `started` has been told every plugin's outcome, or once the run ended without getting that far |
| `RunningHost::service(plugin, id)` | the object the plugin whose manifest's `importName` is `plugin` itself registered under `id`, and still has; `None` for a registration of another plugin or of the host, and once the run has ended |
| `RunningHost::stop()`, `RunningHost::ended()` | the stop request, and the exit code the run ends with, each a `Pending<u32>` a caller waits for, awaits or hands a callback |
| `run_host(options) -> u32` | the run from start to end, answering its exit code |
| `main(command_line) -> !` | the `weivel-host` binary's command line, `weivel-host [--core <path>] [--standard <path>] [--end-within <milliseconds>] <host library> [arguments...]`, the core's and the standard's shared libraries found beside the binary unless named, each terminate signal of the platform a stop request, the process ended within a bound (below), `END_WITHIN` by default |

## One run

The program loads the standard and the core by path and makes a host whose reader of a library's text is the standard's. It
loads the library it was started with from the declaration the standard reads beside it, withholding `weivel.host`,
`weivel.scope` and `weivel.events`, binds `weivel.host` as a `HostProvider`, and calls `start`
with its arguments. A `start` that does not answer OK ends the run with exit code 1 and nothing else called.
Otherwise, whatever happens next, it calls `stop` last, once, and exits with the code `stop` answered, or 1 when
`stop` does not answer OK.

A plan whose mode is neither SERVE nor ACTION, or an ACTION plan naming `action_service` without `action_method`, the
other way round, or either one empty, is malformed and ends the run before any library is loaded. The plan's libraries
are loaded in order, each withholding the same three ids, and the first that will not load ends the run; a withheld id
is never registered, so it does not stop the program offering its own under it. The run's one event bus is then made
from the standard (`weivel/event_bus.h`), its queues holding the plan's `event_queue_capacity`, and one that cannot be
made ends the run. Scopes are asked of the first loaded library serving `weivel.scope`, the one the
program was started with first; with none, every plugin's scope opens empty.

Every plugin of the plan is then admitted, in its order and before the first is activated. Its manifest is read and
validated by the standard and registered with an entry on disk, the library its plan names, before anything else of
it, and one that cannot be read or is refused is told as REFUSED and gets no scope. Its scope is then opened, each
definition the scope answers offered to that plugin alone under the standard's id for it, and then, when the scope's
`size` holds them, each further service it lists under that service's own id, bound through the description beside it
once `weivel_standard_description_check` passed that description. A scope refused, or one that cannot be offered, is released again, every offer already made
withdrawn, and the plugin is told as REFUSED, not activated: a NULL list beside a count above zero is refused as the
scope is read, a further service under one of the standard's seven ids, or an id the manifest of another plugin of the
plan provides, or with no description or one the check refuses, is refused before anything is offered, and a NULL or
empty id, a NULL definition, an id given twice, or an id a loaded library declares, as one of the four may be, when
its offer is refused. A plugin that registers such an id without listing it fails its own activation, told as FAILED.
Then each admitted plugin is activated in the plan's order. Before its activation, a plugin whose manifest declares
any event, as the core's ledger row keeps it, is made its own `weivel.events` by the bus under the identity the core
registered and offered it alone; one that cannot be made or offered releases the scope again and the plugin is told as
REFUSED. Its activation is then waited out before the next one's begins: activated is ACTIVATED, refused is REFUSED,
and an activation that failed is FAILED, its detail the reason the core's ledger keeps; a plugin whose activation was
not ACTIVATED has its events withdrawn and closed at once, so its subscriptions hear nothing more. `started` is told
every outcome in the plan's order.

Before its events the core is asked whether the plugin can be given the `contracts` its manifest names
(`Host::supports`, in `compatibility.rs`): it is offered `weivel.rust` at `RUST_CONTRACT_REVISION`, every service a
loaded library offers plugins at the revision its declaration states, `weivel.events`, and what its own scope answers,
each definition at the revision its description states, so the one its provider was built with. A plugin the core
refuses is told as REFUSED with the core's detail and its scope released. An optional service offered at an earlier
revision is withheld from that plugin alone (`Host::withhold_from_plugin`), its get answering `Absent`, and a warning
says so. A scope answering a definition whose description states no revision is refused, as nothing could be judged by
it. It names every other plugin that is activated or still to come beside that, with what that one is offered itself,
and the core judges which of them will bring what they provide. That is everything the run has, so a needed service
nobody brings refuses the plugin, a later contract of its name is named, and the order of the plan decides nothing but
for a plugin whose activation fails. A capability of another plugin is not compared yet.

The program delivers what the bus holds on its own thread, each delivery hearing only what was queued when it began:
after each plugin's activation, before the next scope and before `started`; after an action ran, before `finished`;
before each tick; and, while it serves, whenever the bus wakes it, a tick that is due going first. The bus's wake, which
may come from any thread, only marks the run's stop request and wakes whoever waits on it.

A stop requested before `started` returned takes effect then, with no tick and no action. In SERVE mode the program
ticks at once, then at each time a tick answered, reading its clock again before each tick and waiting again while it
still reads before that time, until a stop is requested; a tick answering no next time is followed by a wait for the
stop request and the bus's wakes alone, and a `has_next` of neither 0 nor 1 ends the run, as does a
join, which this program does not carry out: it connects to the plan's imports alone. In ACTION mode it never
ticks: with `action_service` and `action_method` both set it calls the method of that name of the service object the
plugin itself registered, which is a `Methods`, and otherwise the action `action_name` among its entry's `actions`; a
plugin not activated, a service it does not provide, or a method or action it does not offer is told to `finished` as
a failure, and so is one that failed. A stop requested while the action runs takes effect once `finished` returned.

Before `stop` the program releases every plugin it registered, the last first, then that plugin's scope, then its
events, which the bus forgets once every call through them is refused and every subscription got through them on the
host's side of the seam released, each whatever became of the one before; then it destroys the bus. After `stop` it
destroys the host, which unloads every library. A text the program
tells the provider that holds a NUL is written with each NUL as `\0`, so a C text carries it whole.

## Calls between programs

A plan with `exports` or `imports` is carried through the standard's driver (`weivel/wire_driver.h`), which runs every
thread and whose engine (`weivel/wire_engine.h`) owns every byte that crosses, so the program writes no wire code; the
code is in [src/program/crossing/](source/src/program/crossing/README.md). Once the bus is made the program makes the
driver, refusing an engine of any version but the one it declares, hands the engine the contract of each capability a
loaded library publishes, the first library winning, registers and listens at each export, and connects to each import;
what fails is logged and left out. An import that ended, also by the five seconds of its handshake on a loaded computer, is
not connected again in that run: what it provided stays missing until the importing program is started again. The log
names a deadline that passed, and says nothing when the other program closed the connection or died. Before the first
plugin is activated it waits until each import's list was read and every mirror of it settled, or its connection ended,
or a stop was requested. A stop requested while the imports connect has the driver give up every connect
(`weivel_standard_wire_driver_stop_connecting`), so a busy endpoint, which is waited for up to five seconds, holds up no
stop; the log tells each as given up, not as failed.

For each provider another program lists, the program registers one mirror plugin under the provider's import name and
identity providing each listed capability by the engine's stand-in, bound by the contract of the library that published
it as that library's described services are bound, so a Rust consumer holds a `BoundDefinition` that crosses the plugin
seam with its description, and starts its activation without waiting; its outcome is reported to the engine. A mirror
the export withdraws, or whose connection ended, has its plugin released and is forgotten.

Once every plugin was activated, each activated plugin providing an exported capability whose contract crossed is
provided to that export under its import name and identity: a `BoundDefinition`, a C provider, is served by the
engine, and any other implementation offering methods by name is served HOST_NATIVE. Each call reaches it on a pool
thread of the driver as the method of the operation's name, handed a record of the inputs by name, each read by the
contract's description: a number for every scalar and handle (a handle as the number its provider answered), a text or
null, a list for texts, bytes and arrays, a record for a struct, and a value tree as itself, a parameter counting
another left out. It answers a record of the answers by name, each written by the description into memory the program
keeps for it, OK; nothing or null, NONE; or it fails, REFUSED with the failure as the refusal's detail, or
OUTCOME_UNKNOWN when the failure says so, as `?` on a call it made to another program passes on. An answer the contract
cannot carry is answered OUTCOME_UNKNOWN too, since the method ran. Each of the two is logged with its reason. What it
answered is kept until the engine's release of that answer, or for an answer its operation names no release for, which
is the provider's, as long as the provider is served. A release of a handle the method answered calls the method of
the release's name with the handle under its parameter's name. A plugin providing several capabilities of one export
is served each by its own contract, the SERVE record naming the capability's index in the provider's list; it is
served one way for all of them, so one that provides one as a `BoundDefinition` and another by methods is not served.
A definition handed in reaches the method as a `Tree::Definition`, bound by the description the contract nests for it,
which the method calls as any bound definition and may keep for as long as the contract's rules let it; a method
answers one the same way, a definition it got or one made in Rust crossing as itself, and `Methods` laid out by that
nested description, each operation served as the provider's own are. An answered definition lives with the answer it
lies in, as any answer does. The host watches each capability an export serves from its own context
(`Host::host_context`), so a provider whose plugin leaves ACTIVE mid-run, quarantined or released, is withdrawn on the
core's word that its implementation left. Before `stop` the program stops those watches, withdraws every provider and
ends every connection the driver lists as accepted for its exports and not yet ended (one whose handshake is still to
finish among them), which ends each call waiting on one at once, its outcome unknown to its caller unless the call never left, and runs the cancel a description names (`@cancels`)
for each call served on it; it waits until the driver reports (`cancels_ran`) that each connection it ended ran every
cancel its drop queued, since a cancel reaches its provider only while its plugin is active, but never for the calls
they cancel, warning after 5 seconds and every 60 after that; then it releases the plan's plugins, whose deactivation
ends what each still serves, and only then waits until each provider is idle, since a call served in flight ends only
when its provider does. It then ends every import, waits until each ended and every mirror was forgotten, releases
every mirror plugin still held and destroys the driver.

## Stop requests and signals

A run's stop request is a `StopRequest`, shared by the run and whoever started it, and once requested it stays
requested; `RunningHost::stop` and the options' `stop` are the same request. The command line hooks SIGINT and SIGTERM
on POSIX systems with `signal`, and Ctrl+C and Ctrl+Break, SIGINT and SIGBREAK, on Windows with
`SetConsoleCtrlHandler`, each declared by hand, a handler only setting a flag, which the thread that bounds the end
reads and turns into the stop request; that file, `signals.rs`, and `ending.rs`, which ends the process, are the
module's only `unsafe`. The design named `sigaction`; `signal` is used
instead because `struct sigaction` is laid out differently on Linux and on macOS, so declaring it by hand would mean one
declaration per system, while `signal` takes only the number and the handler and leaves the handler installed on both.

The command line exits with the run's code modulo 256, `process_exit_code`, since a process's exit status holds one
byte on every platform, as a TypeScript host program's does.

## The end is bounded

A plugin whose release never returns, or a library whose unloading never does, would keep a program that was asked to
end. So the command line's process ends within `--end-within` milliseconds, a whole number from 1 to 2147483647, 15000
(`END_WITHIN`) unless a program's caller says otherwise, the same option and the same default in every language's host
program (`src/program/ending.rs`).

- The time counts once, on a clock no change of the system's time moves and that stands still while the machine sleeps,
  from the stop request, whatever the run was doing then, or, when none came, from the moment the run left its plan: a
  tick refused, an action finished, a failure. It goes on past `stop`, until the process is gone.
- A request counts during an activation and during an action too, since one that hangs has to end as well. Whichever
  outlasts the bound is cut off, and `started`, `finished` and `stop` are then never called. A program whose actions or
  activations take long after a request passes a longer bound.
- A run that ends in time is not touched, and it ends as soon as it can: the bound is no wait.
- Once the run has ended, what its plugins left behind has two seconds, or what is left of the bound when that is less:
  a thread started through `plugin_thread`, the drop of an entry, a library that unloads, a call into the host still
  running. The program then says which plugin left what and ends the process with the run's code. A call is counted for
  no plugin in particular, so it is told of every plugin whose library is still loaded. A library of the plan that
  never unloads is part of the run and has the whole bound. Libraries are unloaded one at a time, so
  a plugin's that never unloads keeps the run's own waiting: its two seconds count from when its turn came, and one that
  waits for a library of the plan is neither cut off nor named.
- The program always ends its process where it stands, never by returning from `main`: a thread a plugin left would run
  beside the exit handlers of the libraries, and on Windows the system ends every other thread before it tells a loaded
  library, so one that hangs there could no longer be ended. So a library still loaded then, since it pinned itself,
  hears nothing of the end: neither its exit handlers nor its destructors run. On Linux that is every plugin's library,
  and on macOS every one written in Rust, which [stay loaded](host.md#a-plugins-library-stays-loaded-on-linux-and-macos).
  What the C library's streams hold is written out first.
- When the time is over, the program says on standard error what has not ended: the plugin being activated or released
  by its manifest, the action by its name, the imports that have not been connected or have not settled, the calls
  other programs made into this one, or the closing of the calls between programs. It writes out its standard output
  and what the C library's streams still hold, for at most a second more, and ends the process where it stands. It
  exits with the code `stop` answered, or with 1 when `stop` had not answered, as it was then never called or never
  returned.
- A terminate signal that arrives once the run ended, while something a plugin or a library left still holds the
  process, ends it at once in the same way. A further one that arrives before the run ended changes nothing.
- On Windows a library that hangs as it is loaded or unloaded holds the loader's lock, and a terminate signal is heard on
  a new thread that waits for that lock. Such a signal goes unheard; a bound that counts already still ends the process.
- Whoever writes a plugin has that long from the stop request, together with every other plugin of the run, to leave.
  What must not be lost is saved in `deactivate` first, before anything that can wait. A thread a plugin started in
  any other way than through `plugin_thread` is waited for by nobody and ends with the process. One that
  sits in a read of a C stream, as in `getchar()`, holds the end until the bound and a second more, as writing out the
  streams waits for it. A plugin is a library with a standard library of its own, so what it printed without a line end
  is in its own buffer, which nobody writes out for it, at the bound as at an ordinary end.
- A host library that ends its plugins itself, with a shorter time of its own, comes first and can still log and clean
  up. Whatever it leaves for `stop` to remove stays when the program's time is over before.
- Only the command line does this, since the process is its own. A program that starts a run with `start_host` keeps its
  process: it asks the run to stop, waits as long as it likes on a thread of its own, and ends its process itself.
