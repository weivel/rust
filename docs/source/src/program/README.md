The `program` module: the host program, which carries out the standard's `weivel/host.h`: a run from `start` to `stop`, its plugins, their scopes, their events, the stop request and the `weivel-host` command line. It is allowed `unsafe` in two files, `signals.rs`, which hooks the platform's terminate signals, and `ending.rs`, which ends the process, both through functions declared by hand. What it guarantees is [the program doc](../../../program.md)'s.

<!-- generated: source-children -->
- [bin.rs](../../../../src/program/bin.rs) - the `weivel-host` binary, which runs the command line
- [command_line.rs](../../../../src/program/command_line.rs) - the command line: its words read into a run's options, the core and the standard beside the binary, the end's bound
- [compatibility.rs](../../../../src/program/compatibility.rs) - what a plugin is offered compared with what it was built with, and the optional services withheld from it
- [crossing/](crossing/) - calls between programs: the standard's driver made from the plan, its mirrors and its providers
- [ending.rs](../../../../src/program/ending.rs) - the command line's process ended once its run took too long to leave, with what held it named
- [events.rs](../../../../src/program/events.rs) - the run's event bus: each plugin's own `weivel.events` offered when it declares any, closed, forgotten, and the deliveries the program makes
- [mod.rs](../../../../src/program/mod.rs) - the module's public surface
- [options.rs](../../../../src/program/options.rs) - `RunHostOptions`, the exit code of a failed run, and how the program tells what went wrong
- [plugins.rs](../../../../src/program/plugins.rs) - the plan's plugins: each registered from its manifest, its scope opened, its events offered, activated alone, its action or method found, and every one released
- [run.rs](../../../../src/program/run.rs) - one run from `start` to `stop`: the plan carried out, serving or the action, and `start_host`, `RunningHost` and `run_host`
- [scopes.rs](../../../../src/program/scopes.rs) - each plugin's scope, asked of the first library serving `weivel.scope`, its four and its further services offered to that plugin alone or the plugin refused
- [signals.rs](../../../../src/program/signals.rs) - the platform's terminate signals, hooked through functions declared by hand, as a flag the thread that bounds the end reads
- [stop.rs](../../../../src/program/stop.rs) - `StopRequest`, the wake the event bus gives a serving run, how far the run is, and the clock the program reads
<!-- end generated -->
