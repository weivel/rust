//! What carries calls between host programs: the standard's driver (`weivel/wire_driver.h`) runs every thread and its
//! engine (`weivel/wire_engine.h`) owns every byte, so this is glue around it, as the C language implementation's is.
//! It hands in the contracts the loaded libraries publish, registers the plan's exports and connects its imports,
//! provides each export's capabilities once their plugins are active, serves a Rust provider's calls HOST_NATIVE,
//! registers a mirror plugin for each provider another program lists, and deactivates a provider's plugin only once the
//! engine said nothing of it is held or in flight any more.

mod mirrors;
mod providers;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use super::options::ProgramLog;
use super::stop::StopRequest;
use crate::core::Handle;
use crate::host::{Host, LoadedLibrary, Methods, NativeContract};
use crate::standard::wire::{
    self, Driver, DriverCallbacks, DriverOptions, Engine, EngineFunctions, HostExport,
    WireFunctions,
};
use crate::standard::{HostPlan, Standard};

const LIST_POLL: Duration = Duration::from_millis(50);
const IDLE_WARNING: Duration = Duration::from_secs(5);
/// What a run notes as holding it while it closes its calls between programs.
const CLOSES: &str = "the calls between programs have not been closed";

/// One import of the plan, from its connect until the run ends.
struct Import {
    endpoint: String,
    /// The driver's connection; 0 when the connect was refused.
    connection: u64,
    listed: bool,
    ended: bool,
}

/// One provider the run serves to an export.
struct Provider {
    id: u64,
    plugin: Handle,
    /// The implementations it serves, in its capabilities' order.
    implementations: Vec<crate::context::Object>,
    import_name: String,
    withdrawn: bool,
    idle: bool,
}

/// A Rust provider served HOST_NATIVE: its methods and the contract they answer.
#[derive(Clone)]
struct Served {
    methods: Methods,
    contract: Arc<NativeContract>,
}

/// A mirror plugin standing for one provider of another program's list.
struct Mirror {
    connection: u64,
    plugin: Option<Handle>,
    settled: bool,
    forgotten: bool,
    released: bool,
}

#[derive(Default)]
struct State {
    imports: Vec<Import>,
    providers: Vec<Provider>,
    /// Each HOST_NATIVE provider's capabilities by token, in the order it listed them.
    served: BTreeMap<u64, Vec<Served>>,
    mirrors: BTreeMap<u64, Mirror>,
    next_token: u64,
    /// Each connection the run's end ended whose drop the driver has not yet said ran every cancel it queued.
    awaiting_cancels: BTreeSet<u64>,
    /// Each connection whose drop the driver said ran every cancel it queued before the run's end awaited it, kept
    /// until that connection's ENDED, which follows the report.
    cancels_ran_early: BTreeSet<u64>,
}

/// The driver and its engine, made once, which every thread the driver runs calls through.
#[derive(Clone)]
struct Wire {
    functions: Arc<WireFunctions>,
    driver: *mut Driver,
    engine: *mut Engine,
    api: *const EngineFunctions,
}

// SAFETY: the driver and its engine take calls from any thread (`wire_driver.h`, `wire_engine.h`), and the pointers
// live until `Crossing::end` destroys the driver, after which no callback runs.
unsafe impl Send for Wire {}
// SAFETY: as above.
unsafe impl Sync for Wire {}

impl Wire {
    fn api(&self) -> &EngineFunctions {
        // SAFETY: the table the standard answered lives as long as its binary, which `functions` keeps open.
        unsafe { &*self.api }
    }

    /// Has every connect answer that it was given up, for whoever requests the run's stop on another thread.
    fn stops_connecting(&self) {
        // SAFETY: the driver is destroyed only once the connects returned, after which nothing calls this.
        unsafe { (self.functions.stop_connecting)(self.driver) };
    }
}

/// What the driver's callbacks reach, through the context pointer they are handed.
struct Shared {
    host: Host,
    log: ProgramLog,
    wire: Mutex<Option<Wire>>,
    /// Each capability whose contract the engine took, the address of that contract's description and the library
    /// publishing it.
    contracts: Mutex<BTreeMap<String, (usize, LoadedLibrary)>>,
    state: Mutex<State>,
    changed: Condvar,
    /// Where the drain thread hands the mirror worker its jobs, until the run's end stops it.
    mirror_jobs: Mutex<Option<Sender<mirrors::MirrorJob>>>,
}

/// The run's crossing, from the driver's making until the run ends.
pub(super) struct Crossing {
    shared: Arc<Shared>,
    /// The host's watch of each capability an export serves, until the run withdraws every provider itself.
    watches: Mutex<Vec<crate::context::Watching>>,
    /// The engine's id of each export of the plan, in the plan's order; 0 for one it refused.
    export_ids: Vec<u64>,
    plan: HostPlan,
    mirror_worker: Mutex<Option<JoinHandle<()>>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The text at `pointer`, empty for NULL.
fn text_at(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    // SAFETY: every text the driver hands a callback is NUL-terminated and lives for the call.
    unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned()
}

fn refusal_text(
    functions: &WireFunctions,
    refusal: &mut crate::standard::StandardRefusal,
) -> String {
    let detail = if refusal.detail.is_null() {
        "no detail".to_owned()
    } else {
        text_at(refusal.detail)
    };
    // SAFETY: the refusal is the crate's own, released once.
    unsafe { (functions.refusal_release)(refusal) };
    detail
}

impl Shared {
    /// What a crossing of `host` shares before its driver is made, logging nothing.
    #[cfg(test)]
    fn of_host(host: Host) -> Arc<Shared> {
        Arc::new(Shared {
            host,
            log: ProgramLog::silent(),
            wire: Mutex::new(None),
            contracts: Mutex::new(BTreeMap::new()),
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            mirror_jobs: Mutex::new(None),
        })
    }

    fn shared_of<'a>(context: *mut c_void) -> &'a Shared {
        // SAFETY: the context is the `Shared` the crossing keeps alive until the driver is destroyed.
        unsafe { &*context.cast::<Shared>() }
    }

    /// Runs `call` with the wire, while it is not destroyed.
    fn with_wire<T>(&self, call: impl FnOnce(&Wire) -> T) -> Option<T> {
        locked(&self.wire).as_ref().map(call)
    }

    fn changed(&self, change: impl FnOnce(&mut State)) {
        change(&mut locked(&self.state));
        self.changed.notify_all();
    }

    fn contract(&self, capability: &str) -> Option<usize> {
        locked(&self.contracts)
            .get(capability)
            .map(|(description, _)| *description)
    }

    fn contract_library(&self, capability: &str) -> Option<LoadedLibrary> {
        locked(&self.contracts)
            .get(capability)
            .map(|(_, library)| library.clone())
    }
}

unsafe extern "C" fn on_ended(
    context: *mut c_void,
    connection: u64,
    _export_id: u64,
    why: u32,
    detail: *const c_char,
) {
    let shared = Shared::shared_of(context);
    let mut endpoint = None;
    shared.changed(|state| {
        if let Some(import) = state
            .imports
            .iter_mut()
            .find(|import| import.connection == connection)
        {
            import.ended = true;
            endpoint = Some(import.endpoint.clone());
        }
        state.cancels_ran_early.remove(&connection);
        state.awaiting_cancels.remove(&connection);
    });
    let said = Some(text_at(detail))
        .filter(|said| !said.is_empty())
        .unwrap_or_else(|| "no detail".to_owned());
    match end_line(endpoint.as_deref(), why, &said) {
        Some(EndLine::Error(line)) => shared.log.error(line),
        Some(EndLine::Warning(line)) => shared.log.warn(line),
        None => {}
    }
}

/// What the log says of a connection's end.
#[derive(Debug, PartialEq, Eq)]
enum EndLine {
    Error(String),
    Warning(String),
}

/// What is said of the end of the import from `endpoint`, or of a connection to an export for `None`: nothing when
/// one side ended it, by its choice or its death.
fn end_line(endpoint: Option<&str>, why: u32, said: &str) -> Option<EndLine> {
    if matches!(why, wire::WHY_HOST | wire::WHY_CLOSED) {
        return None;
    }
    let was_refused = matches!(why, wire::WHY_HANDSHAKE | wire::WHY_VERSION);
    Some(match endpoint {
        Some(endpoint) if was_refused => {
            EndLine::Error(format!("The import from {endpoint} was refused: {said}"))
        }
        Some(endpoint) => EndLine::Warning(format!("The import from {endpoint} ended: {said}")),
        None => EndLine::Warning(format!("A connection to an export ended: {said}")),
    })
}

/// Whether an engine of `version` is the one this program's declarations were written for; any other's callbacks and
/// records may differ from them unseen.
fn is_the_declared_engine(version: Option<u32>) -> bool {
    version == Some(wire::ENGINE_VERSION)
}

unsafe extern "C" fn on_listed(context: *mut c_void, connection: u64, _providers: u32) {
    Shared::shared_of(context).changed(|state| {
        if let Some(import) = state
            .imports
            .iter_mut()
            .find(|import| import.connection == connection)
        {
            import.listed = true;
        }
    });
}

unsafe extern "C" fn on_log(context: *mut c_void, level: u32, text: *const c_char) {
    let shared = Shared::shared_of(context);
    if level == wire::LEVEL_INFO {
        shared.log.info(text_at(text));
    } else {
        shared.log.warn(text_at(text));
    }
}

fn callbacks_of(shared: &Arc<Shared>) -> DriverCallbacks {
    DriverCallbacks {
        size: size_of::<DriverCallbacks>() as u32,
        context: Arc::as_ptr(shared).cast_mut().cast(),
        mirror: Some(mirrors::on_mirror),
        withdrawn: Some(mirrors::on_withdrawn),
        provider_idle: Some(providers::on_provider_idle),
        ended: Some(on_ended),
        log: Some(on_log),
        listed: Some(on_listed),
        connected: None,
        serve: Some(providers::on_serve),
        release: Some(providers::on_release),
        let_go: None,
        cancels_ran: Some(providers::on_cancels_ran),
    }
}

/// The connections the driver lists as accepted for `export_id`, asked again while the list outgrows the room given.
fn accepted_for(wire: &Wire, export_id: u64) -> Vec<u64> {
    let mut connections = vec![0; 16];
    loop {
        let mut count = 0;
        // SAFETY: the driver lives until destroy, and `connections` has room for its length.
        let outcome = unsafe {
            (wire.functions.accepted)(
                wire.driver,
                export_id,
                connections.as_mut_ptr(),
                connections.len(),
                &mut count,
            )
        };
        if outcome != wire::ENGINE_DONE {
            return Vec::new();
        }
        if count <= connections.len() {
            connections.truncate(count);
            return connections;
        }
        connections.resize(count, 0);
    }
}

fn plan_crosses(plan: &HostPlan) -> bool {
    !plan.exports.is_empty() || !plan.imports.is_empty()
}

impl Crossing {
    /// Makes the driver and hands it every contract `libraries` publish, registers and listens at each export of the
    /// plan, and connects to each import, before the plan's plugins are activated; `None` for a plan that crosses
    /// nothing. What fails is logged and left out.
    pub(super) fn open(
        host: &Host,
        standard: &Standard,
        log: &ProgramLog,
        plan: &HostPlan,
        libraries: &[LoadedLibrary],
        stop: &StopRequest,
    ) -> Option<Crossing> {
        if !plan_crosses(plan) {
            return None;
        }
        let shared = Arc::new(Shared {
            host: host.clone(),
            log: log.clone(),
            wire: Mutex::new(None),
            contracts: Mutex::new(BTreeMap::new()),
            state: Mutex::new(State {
                next_token: 1,
                ..State::default()
            }),
            changed: Condvar::new(),
            mirror_jobs: Mutex::new(None),
        });
        let mut crossing = Crossing {
            mirror_worker: Mutex::new(starts_mirror_worker(&shared)),
            shared,
            watches: Mutex::new(Vec::new()),
            export_ids: Vec::new(),
            plan: plan.clone(),
        };
        if locked(&crossing.mirror_worker).is_none() {
            crossing.shared.log.error(
                "Calls between programs cannot be carried: no thread could be started for the mirror plugins"
                    .to_owned(),
            );
            return Some(crossing);
        }
        if !crossing.makes_driver(standard.wire().functions.clone()) {
            return Some(crossing);
        }
        crossing.hands_in_contracts(libraries);
        crossing.opens_exports();
        stop.while_holding(
            "the imports from other programs have not been connected",
            || crossing.opens_imports_until(stop),
        );
        Some(crossing)
    }

    fn makes_driver(&self, functions: Arc<WireFunctions>) -> bool {
        // SAFETY: the function takes nothing and may be called before any driver is made.
        let api = unsafe { (functions.api)() };
        // SAFETY: a table the standard answered lives as long as its binary.
        let version = (!api.is_null()).then(|| unsafe { (*api).version });
        if !is_the_declared_engine(version) {
            self.shared.log.error(format!(
                "Calls between programs cannot be carried: the standard's wire engine is of version {version:?}, \
                 not the {} this program is built against",
                wire::ENGINE_VERSION
            ));
            return false;
        }
        let callbacks = callbacks_of(&self.shared);
        let options = DriverOptions {
            size: size_of::<DriverOptions>() as u32,
            callbacks: &callbacks,
            limits: std::ptr::null(),
            bounds: std::ptr::null(),
            withdrawal_milliseconds: 0,
            thread_ceiling: 0,
        };
        let mut driver = std::ptr::null_mut();
        // SAFETY: the options and the callbacks they point at are copied by create.
        let outcome = unsafe { (functions.create)(&options, &mut driver) };
        if outcome != wire::ENGINE_DONE || driver.is_null() {
            self.shared.log.error(format!(
                "Calls between programs cannot be carried: the wire's driver could not be made: outcome {outcome}"
            ));
            return false;
        }
        // SAFETY: the driver was just made, and its engine lives until it is destroyed.
        let engine = unsafe { (functions.engine)(driver) };
        *locked(&self.shared.wire) = Some(Wire {
            functions,
            driver,
            engine,
            api,
        });
        true
    }

    /// Hands the engine the contract of each capability the loaded libraries publish one for, the first winning.
    fn hands_in_contracts(&self, libraries: &[LoadedLibrary]) {
        for library in libraries {
            for contract in &library.declaration().contracts {
                if self.shared.contract(&contract.capability).is_some() {
                    continue;
                }
                let handed = library
                    .with_contract_description(&contract.capability, |description| {
                        self.hands_in(&contract.capability, description, library)
                    });
                if handed.is_none() {
                    self.shared.log.warn(format!(
                        "{} cannot cross: the library publishing its contract is unloaded",
                        contract.capability
                    ));
                }
            }
        }
    }

    fn hands_in(&self, capability: &str, description: usize, library: &LoadedLibrary) {
        let Ok(id) = CString::new(capability) else {
            return;
        };
        let refused = self.shared.with_wire(|wire| {
            let mut refusal = wire::empty_refusal();
            // SAFETY: the description is a checked contract of a library loaded for the run, whose end destroys the
            // engine before the host unloads its libraries, so it outlives the engine as `wire_engine.h` asks.
            let outcome = unsafe {
                (wire.api().contract)(
                    wire.engine,
                    id.as_ptr(),
                    description as *const c_void,
                    &mut refusal,
                )
            };
            (outcome != wire::ENGINE_DONE).then(|| refusal_text(&wire.functions, &mut refusal))
        });
        match refused {
            Some(None) => {
                locked(&self.shared.contracts)
                    .insert(capability.to_owned(), (description, library.clone()));
            }
            Some(Some(detail)) => self.shared.log.warn(format!(
                "{capability} cannot cross: the wire refuses its contract: {detail}"
            )),
            None => {}
        }
    }

    fn opens_exports(&mut self) {
        let exports = self.plan.exports.clone();
        self.export_ids = exports
            .iter()
            .map(|planned| self.listens(planned))
            .collect();
    }

    fn listens(&self, planned: &crate::standard::PlannedExport) -> u64 {
        let endpoint_text = planned
            .endpoint
            .clone()
            .unwrap_or_else(|| "(no endpoint)".to_owned());
        let capabilities: Vec<CString> = planned
            .capabilities
            .iter()
            .filter_map(|capability| CString::new(capability.as_str()).ok())
            .collect();
        let pointers: Vec<*const c_char> = capabilities.iter().map(|text| text.as_ptr()).collect();
        let endpoint = planned
            .endpoint
            .as_deref()
            .and_then(|text| CString::new(text).ok());
        let export = HostExport {
            capabilities: pointers.as_ptr(),
            capability_count: pointers.len(),
            endpoint: endpoint
                .as_ref()
                .map_or(std::ptr::null(), |text| text.as_ptr()),
            secret: planned.secret.as_ptr(),
            secret_length: planned.secret.len(),
        };
        let listened = self.shared.with_wire(|wire| {
            let mut id = 0;
            // SAFETY: the export is read for the call.
            let registered = endpoint.is_some()
                && unsafe { (wire.api().export_capabilities)(wire.engine, &export, &mut id) }
                    == wire::ENGINE_DONE;
            if !registered {
                return Err(format!(
                    "The export at {endpoint_text} could not be registered"
                ));
            }
            let mut refusal = wire::empty_refusal();
            // SAFETY: the endpoint and the secret are read for the call.
            let outcome = unsafe {
                (wire.functions.listen)(
                    wire.driver,
                    id,
                    export.endpoint,
                    export.secret,
                    export.secret_length,
                    &mut refusal,
                )
            };
            if outcome == wire::ENGINE_DONE {
                Ok(id)
            } else {
                Err(format!(
                    "The export at {endpoint_text} could not listen: {}",
                    refusal_text(&wire.functions, &mut refusal)
                ))
            }
        });
        match listened {
            Some(Ok(id)) => {
                self.logs_unserved(planned, &endpoint_text);
                id
            }
            Some(Err(failure)) => {
                self.shared.log.error(failure);
                0
            }
            None => 0,
        }
    }

    fn logs_unserved(&self, planned: &crate::standard::PlannedExport, endpoint: &str) {
        for capability in &planned.capabilities {
            if self.shared.contract(capability).is_none() {
                self.shared.log.error(format!(
                    "The export at {endpoint} cannot serve {capability}: no contract of it crosses"
                ));
            }
        }
    }

    /// Connects each import on the run's own thread, so whoever requests `stop` is who has the driver give them up.
    fn opens_imports_until(&self, stop: &StopRequest) {
        if let Some(wire) = self.shared.with_wire(Wire::clone) {
            stop.while_giving_up(move || wire.stops_connecting(), || self.opens_imports());
        }
    }

    fn opens_imports(&self) {
        for planned in &self.plan.imports {
            let endpoint_text = planned
                .endpoint
                .clone()
                .unwrap_or_else(|| "(no endpoint)".to_owned());
            let endpoint = planned
                .endpoint
                .as_deref()
                .and_then(|text| CString::new(text).ok());
            let mut state = locked(&self.shared.state);
            let connected = endpoint.as_ref().and_then(|endpoint| {
                self.shared.with_wire(|wire| {
                    let mut connection = 0;
                    let mut refusal = wire::empty_refusal();
                    // SAFETY: the endpoint and the secret are read for the call.
                    let outcome = unsafe {
                        (wire.functions.connect)(
                            wire.driver,
                            endpoint.as_ptr(),
                            planned.secret.as_ptr(),
                            planned.secret.len(),
                            &mut connection,
                            &mut refusal,
                        )
                    };
                    let detail = refusal_text(&wire.functions, &mut refusal);
                    match outcome {
                        wire::ENGINE_DONE => Ok(connection),
                        wire::ENGINE_ENDED => Err(None),
                        _ => Err(Some(detail)),
                    }
                })
            });
            let connection = match connected {
                Some(Ok(connection)) => connection,
                Some(Err(None)) => {
                    self.shared.log.info(format!(
                        "The import from {endpoint_text} was given up, since the run was asked to stop"
                    ));
                    0
                }
                Some(Err(Some(detail))) => {
                    self.shared.log.error(format!(
                        "The import from {endpoint_text} could not connect: {detail}"
                    ));
                    0
                }
                None => 0,
            };
            state.imports.push(Import {
                endpoint: endpoint_text,
                connection,
                listed: false,
                ended: false,
            });
        }
    }

    /// Waits until each import's list was read whole and every mirror of it settled, or its connection ended, so the
    /// plan's plugins find the capabilities imported when they are activated. The engine's list deadline ends a
    /// connection that never lists, so the wait has no time of its own.
    pub(super) fn await_imports(&self, stop: &StopRequest) {
        stop.while_holding("the imports from other programs have not settled", || {
            self.awaits_imports(stop);
        });
    }

    fn awaits_imports(&self, stop: &StopRequest) {
        let mut state = locked(&self.shared.state);
        while !imports_settled(&state) && !stop.is_requested() {
            state = self
                .shared
                .changed
                .wait_timeout(state, LIST_POLL)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
    }

    /// Ends every connection the driver lists as accepted for one of the run's exports and not yet heard end, one whose
    /// CONNECTED record is still to come among them, after marking each awaited for the report that its drop's cancels
    /// ran, a report that came first consumed instead.
    ///
    /// @implNote The listing and the marking happen under the state's lock, which `ended` also takes: a connection the
    /// driver lists has not reached `ended` yet, so a report it made before is still kept as early, and one it makes
    /// after finds it awaited.
    fn ends_accepted(&self) {
        let ending: Vec<u64> = {
            let mut state = locked(&self.shared.state);
            let listed = self.listed_accepted();
            for connection in &listed {
                if !state.cancels_ran_early.remove(connection) {
                    state.awaiting_cancels.insert(*connection);
                }
            }
            listed
        };
        self.shared.with_wire(|wire| {
            for connection in ending {
                // SAFETY: the driver lives until destroy.
                unsafe { (wire.functions.end)(wire.driver, connection) };
            }
        });
    }

    /// Every connection the driver accepted for one of the run's exports and has not heard end.
    fn listed_accepted(&self) -> Vec<u64> {
        self.shared
            .with_wire(|wire| {
                self.export_ids
                    .iter()
                    .flat_map(|export_id| accepted_for(wire, *export_id))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Ends every import once the plan's plugins were released, waits until each ended and every mirror was
    /// forgotten, releases every mirror plugin still held, and destroys the driver.
    pub(super) fn end(&self, stop: &StopRequest) {
        stop.while_holding(CLOSES, || self.ends());
    }

    fn ends(&self) {
        let ending: Vec<u64> = locked(&self.shared.state)
            .imports
            .iter()
            .filter(|import| import.connection != 0 && !import.ended)
            .map(|import| import.connection)
            .collect();
        self.shared.with_wire(|wire| {
            for connection in ending {
                // SAFETY: the driver lives until destroy.
                unsafe { (wire.functions.end)(wire.driver, connection) };
            }
        });
        let mut state = locked(&self.shared.state);
        while locked(&self.shared.wire).is_some() && !is_quiet(&state) {
            state = self
                .shared
                .changed
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        drop(state);
        mirrors::release_every(&self.shared);
        let destroying = locked(&self.shared.wire).take();
        if let Some(wire) = destroying {
            // SAFETY: nothing calls the driver past this, and destroy joins every thread that runs a callback; no lock
            // is held across it, since a callback of its last drain takes the wire's.
            unsafe { (wire.functions.destroy)(wire.driver) };
        }
        self.stops_mirror_worker();
    }

    /// Stops handing the mirror worker jobs and waits until it ran the last one.
    fn stops_mirror_worker(&self) {
        drop(locked(&self.shared.mirror_jobs).take());
        let worker = locked(&self.mirror_worker).take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
    }
}

/// Starts the thread every mirror plugin is registered, activated and released on; `None` when none starts.
fn starts_mirror_worker(shared: &Arc<Shared>) -> Option<JoinHandle<()>> {
    let (jobs, received) = channel();
    let working = shared.clone();
    let worker = std::thread::Builder::new()
        .name("weivel-crossing-mirrors".to_owned())
        .spawn(move || mirrors::works(&working, received))
        .ok()?;
    *locked(&shared.mirror_jobs) = Some(jobs);
    Some(worker)
}

fn mirrors_settled(state: &State, connection: u64) -> bool {
    state
        .mirrors
        .values()
        .all(|mirror| mirror.connection != connection || mirror.settled)
}

fn imports_settled(state: &State) -> bool {
    state.imports.iter().all(|import| {
        import.connection == 0
            || import.ended
            || (import.listed && mirrors_settled(state, import.connection))
    })
}

fn is_quiet(state: &State) -> bool {
    state
        .imports
        .iter()
        .all(|import| import.connection == 0 || import.ended)
        && state.mirrors.values().all(|mirror| mirror.forgotten)
}

#[cfg(test)]
mod tests {
    use std::mem::MaybeUninit;
    use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};

    use super::*;
    use crate::program::stop::StopRequest;

    /// The number the pinned standard's `wire_engine.h` gives `WEIVEL_STANDARD_WIRE_ENGINE_<name>`.
    fn header_number(name: &str) -> u32 {
        let header = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("siblings/standard/include/weivel/wire_engine.h");
        let text = std::fs::read_to_string(&header).expect("the standard's header reads");
        let named = format!("WEIVEL_STANDARD_WIRE_ENGINE_{name}");
        text.lines()
            .find_map(|line| {
                let line = line.trim().trim_start_matches("#define ");
                let given = line.strip_prefix(&named)?.trim_start_matches([' ', '=']);
                given.trim_end_matches([',', 'u']).parse().ok()
            })
            .unwrap_or_else(|| panic!("{named} has no number in {}", header.display()))
    }

    static DRIVERS_ASKED: AtomicUsize = AtomicUsize::new(0);
    static ENGINE_SERVED: AtomicPtr<EngineFunctions> = AtomicPtr::new(std::ptr::null_mut());

    unsafe extern "C" fn refuses_a_driver(_: *const DriverOptions, _: *mut *mut Driver) -> u32 {
        DRIVERS_ASKED.fetch_add(1, Ordering::SeqCst);
        wire::ENGINE_DONE + 1
    }

    unsafe extern "C" fn the_engine_served() -> *const EngineFunctions {
        ENGINE_SERVED.load(Ordering::SeqCst)
    }

    /// How many drivers a crossing asks of a standard whose engine is of `version`, or which serves none.
    fn drivers_asked_of(version: Option<u32>) -> usize {
        let served = version.map_or(std::ptr::null_mut(), |version| {
            let table = Box::leak(Box::new(MaybeUninit::<EngineFunctions>::zeroed())).as_mut_ptr();
            // SAFETY: the table is leaked and nothing else reaches it yet.
            unsafe { (&raw mut (*table).version).write(version) };
            table
        });
        ENGINE_SERVED.store(served, Ordering::SeqCst);
        DRIVERS_ASKED.store(0, Ordering::SeqCst);
        let bound = wire::StandardWire::load(native("lib:weivel_standard"))
            .unwrap_or_else(|_| panic!("the pinned standard loads"));
        let mut functions = Arc::into_inner(bound.functions).expect("nothing shares the binding");
        functions.api = the_engine_served;
        functions.create = refuses_a_driver;
        assert!(!crossing_of(State::default(), None).makes_driver(Arc::new(functions)));
        DRIVERS_ASKED.load(Ordering::SeqCst)
    }

    fn a_plan_of_nothing() -> HostPlan {
        HostPlan {
            mode: 0,
            libraries: Vec::new(),
            plugins: Vec::new(),
            action_plugin: None,
            action_name: None,
            action_arguments: None,
            action_service: None,
            action_method: None,
            event_queue_capacity: 0,
            exports: Vec::new(),
            imports: Vec::new(),
        }
    }

    #[test]
    fn no_driver_is_asked_of_an_engine_of_another_version() {
        let declared = header_number("VERSION");
        for (version, drivers) in [
            (None, 0),
            (Some(declared - 1), 0),
            (Some(declared + 1), 0),
            (Some(declared), 1),
        ] {
            assert_eq!(drivers_asked_of(version), drivers, "{version:?}");
        }
    }

    #[test]
    fn an_import_refused_by_its_handshake_or_its_version_is_told_as_refused() {
        for why in [header_number("WHY_HANDSHAKE"), header_number("WHY_VERSION")] {
            assert_eq!(
                end_line(Some("there"), why, "wire version 2"),
                Some(EndLine::Error(
                    "The import from there was refused: wire version 2".to_owned()
                ))
            );
        }
    }

    #[test]
    fn an_end_one_side_chose_is_told_of_nobody() {
        for why in [header_number("WHY_HOST"), header_number("WHY_CLOSED")] {
            assert_eq!(end_line(Some("there"), why, "closed"), None);
            assert_eq!(end_line(None, why, "closed"), None);
        }
    }

    #[test]
    fn an_end_for_any_other_reason_is_told_as_an_end() {
        let others = ["WHY_PROTOCOL", "WHY_DEADLINE", "WHY_BOUND", "WHY_MEMORY"];
        for why in others.map(header_number).into_iter().chain([99]) {
            assert_eq!(
                end_line(Some("there"), why, "news"),
                Some(EndLine::Warning(
                    "The import from there ended: news".to_owned()
                )),
                "{why}"
            );
        }
    }

    #[derive(Default)]
    struct Records(Mutex<Vec<(crate::core::LogLevel, String)>>);

    impl crate::context::HostLog for Records {
        fn write(&self, record: &crate::context::LogRecord) {
            locked(&self.0).push((record.level, record.text.clone()));
        }
    }

    #[test]
    fn an_unexpected_end_of_an_exports_connection_is_logged_as_a_warning() {
        let records = Arc::new(Records::default());
        let mut options = crate::program::RunHostOptions::new("", "", "");
        options.log = Some(records.clone());
        let mut shared = Shared::of_host(mirrors::tests::core_host());
        Arc::get_mut(&mut shared).expect("nobody else holds it").log = ProgramLog::of(&options);

        // SAFETY: the context is a `Shared` and the detail a text, both alive during the call.
        unsafe {
            on_ended(
                Arc::as_ptr(&shared).cast_mut().cast(),
                7,
                1,
                header_number("WHY_PROTOCOL"),
                c"a record of no kind".as_ptr(),
            );
        }

        assert_eq!(
            *locked(&records.0),
            [(
                crate::core::LogLevel::WARNING,
                "A connection to an export ended: a record of no kind".to_owned()
            )]
        );
    }

    /// A crossing of `state` whose driver is gone, its mirror worker the thread `worker`.
    fn crossing_of(state: State, worker: Option<JoinHandle<()>>) -> Arc<Crossing> {
        let shared = Shared::of_host(mirrors::tests::core_host());
        *locked(&shared.state) = state;
        Arc::new(Crossing {
            shared,
            watches: Mutex::new(Vec::new()),
            export_ids: Vec::new(),
            plan: a_plan_of_nothing(),
            mirror_worker: Mutex::new(worker),
        })
    }

    /// Waits until `stop` names `line`, for as long as a machine under load may take to start a thread.
    fn await_named(stop: &StopRequest, line: &str) {
        let since = std::time::Instant::now();
        while stop.holding().as_deref() != Some(line) {
            assert!(
                since.elapsed() < Duration::from_secs(30),
                "{line} was never named, but {:?}",
                stop.holding()
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Runs `waiting` on a thread, sees it named `line`, and ends it by `ends`, after which nothing is named.
    fn is_named(
        stop: &StopRequest,
        line: &str,
        waiting: impl FnOnce(&StopRequest) + Send + 'static,
        ends: impl FnOnce(),
    ) {
        let waited_on = stop.clone();
        let waiter = std::thread::spawn(move || waiting(&waited_on));
        await_named(stop, line);
        ends();
        waiter.join().expect("the wait ends");
        assert_eq!(stop.holding(), None);
    }

    /// Keeps what the run of `stop` waits on as it logs that an import could not connect.
    struct WaitAtAFailedConnect {
        stop: StopRequest,
        waited_on: Mutex<Option<String>>,
    }

    impl crate::context::HostLog for WaitAtAFailedConnect {
        fn write(&self, record: &crate::context::LogRecord) {
            if record.text.contains("could not connect") {
                *locked(&self.waited_on) = self.stop.holding();
            }
        }
    }

    fn native(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("build/native")
            .join(name.replace("lib:", std::env::consts::DLL_PREFIX))
            .with_extension(std::env::consts::DLL_EXTENSION)
    }

    #[test]
    fn the_connecting_of_the_imports_is_named() {
        let directory =
            std::env::temp_dir().join(format!("weivel-rust-connects-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("the run directory is made");
        std::fs::write(
            directory.join("stub-host.json"),
            r#"{"mode": "serve", "plugins": [], "refuse": {"tick": 1}, "imports": [{"endpoint": "nowhere/at/all",
                "secret": "a-secret-of-at-least-thirty-two-bytes"}]}"#,
        )
        .expect("the plan is written");
        let mut options = crate::program::RunHostOptions::new(
            native("stub-host/lib:stub-host"),
            native("lib:weivel_core"),
            native("lib:weivel_standard"),
        );
        let log = Arc::new(WaitAtAFailedConnect {
            stop: options.stop.clone(),
            waited_on: Mutex::new(None),
        });
        options.arguments = vec![directory.to_string_lossy().into_owned()];
        options.log = Some(log.clone());

        crate::program::run_host(options);

        let _ = std::fs::remove_dir_all(&directory);
        assert_eq!(
            locked(&log.waited_on).as_deref(),
            Some("the imports from other programs have not been connected")
        );
        assert_eq!(log.stop.holding(), None);
    }

    #[test]
    fn a_wait_for_an_import_that_never_lists_is_named() {
        let state = State {
            imports: vec![Import {
                endpoint: "nowhere".to_owned(),
                connection: 1,
                listed: false,
                ended: false,
            }],
            ..State::default()
        };
        let crossing = crossing_of(state, None);
        let stop = StopRequest::new();
        is_named(
            &stop,
            "the imports from other programs have not settled",
            move |stop| crossing.await_imports(stop),
            || stop.request(),
        );
    }

    #[test]
    fn a_wait_for_a_provider_still_called_is_named() {
        let state = State {
            providers: vec![Provider {
                id: 1,
                plugin: Handle(1),
                implementations: Vec::new(),
                import_name: "alpha".to_owned(),
                withdrawn: true,
                idle: false,
            }],
            ..State::default()
        };
        let crossing = crossing_of(state, None);
        let shared = crossing.shared.clone();
        is_named(
            &StopRequest::new(),
            "the calls other programs made into this one have not ended",
            move |stop| crossing.await_providers_idle(stop),
            || shared.changed(|state| state.providers[0].idle = true),
        );
    }

    #[test]
    fn a_crossing_that_does_not_close_is_named() {
        let (ends, ended) = channel::<()>();
        let worker = std::thread::spawn(move || {
            let _ = ended.recv();
        });
        let crossing = crossing_of(State::default(), Some(worker));
        is_named(
            &StopRequest::new(),
            "the calls between programs have not been closed",
            move |stop| crossing.end(stop),
            || drop(ends),
        );
    }
}
